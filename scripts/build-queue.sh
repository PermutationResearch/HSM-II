#!/usr/bin/env bash
# Machine-wide FIFO queue for heavy builds.
#
# Compilation is this machine's bottleneck: when several agents each start a
# multi-GiB rustc/link at once, the host swaps and every build crawls or dies.
# Before a heavy build, a caller takes a ticket; the oldest live ticket gets the
# single build slot and the rest wait their turn, printing their place in line.
#
#   bash scripts/build-queue.sh status          # who is building, who is waiting
#   bash scripts/build-queue.sh run -- CMD...   # wait for the slot, then exec CMD
#   source scripts/build-queue.sh               # hsm_build_queue_acquire / _release
#
# State lives in HSM_BUILD_QUEUE_DIR (default /tmp/hsm-build-queue-<uid>, which
# every checkout, worktree and agent sandbox on the host can reach):
#   tickets/<epoch>-<pid>  pid, process start time, enqueue time, cwd, command
#   slot                   symlink naming the ticket that owns the machine
# A ticket is live while its pid runs with the recorded start time, so a crashed
# or SIGKILLed build frees the slot without cleanup; the head waiter reclaims
# it. Callers may `exec` the build after acquiring: the pid and start time carry
# over, so the slot is held exactly as long as the build process lives.
# HSM_BQ_OWNER_PID makes the ticket belong to another live process instead,
# as scripts/rustc-queue-wrapper.sh does for the cargo that invoked it. A
# caller whose ticket owner, or any of whose ancestors, holds the slot is
# already inside that build and proceeds without waiting.
#
# Knobs: HSM_BUILD_QUEUE=0 disables queueing; HSM_BUILD_QUEUE_TIMEOUT_SECS
# bounds the wait (0 = forever, exit 75 on expiry); HSM_BUILD_QUEUE_POLL_SECS
# sets the poll interval. Queue I/O failures warn and build unqueued rather than
# blocking work. Written for bash 3.2 (macOS /bin/bash).
#
# The build that wins the slot first runs hsm_bq_make_room from
# build-queue-make-room.sh beside this file (absent file = no eviction): it
# evicts stale cargo caches when the build-cache volume is low.

if [[ -r "$(dirname "${BASH_SOURCE[0]}")/build-queue-make-room.sh" ]]; then
  # shellcheck source=scripts/build-queue-make-room.sh
  source "$(dirname "${BASH_SOURCE[0]}")/build-queue-make-room.sh"
fi

hsm_bq_dir() {
  printf '%s\n' "${HSM_BUILD_QUEUE_DIR:-/tmp/hsm-build-queue-$(id -u)}"
}

hsm_bq_log() {
  printf 'build-queue: %s\n' "$*" >&2
}

# Start-time fingerprint for a pid, so a recycled pid never revives a ticket.
hsm_bq_proc_start() {
  ps -o lstart= -p "$1" 2>/dev/null | tr -cd '[:alnum:]:' || true
}

hsm_bq_ticket_alive() {
  local pid="" start="" current probe_error
  { IFS= read -r pid && IFS= read -r start; } <"$1" 2>/dev/null || return 1
  [[ "${pid}" =~ ^[0-9]+$ ]] || return 1
  if ! probe_error="$(LC_ALL=C kill -0 "${pid}" 2>&1)"; then
    # A sandbox's EPERM is not evidence that the owner died. Preserve the
    # ticket so a status probe cannot admit concurrent builds accidentally.
    case "${probe_error}" in
      *[Oo]peration\ not\ permitted* | *[Pp]ermission\ denied*) return 0 ;;
      *) return 1 ;;
    esac
  fi
  [[ -n "${start}" ]] || return 0
  current="$(hsm_bq_proc_start "${pid}")"
  [[ -z "${current}" || "${current}" == "${start}" ]]
}

# Live ticket names in queue order; dead tickets are pruned on the way.
hsm_bq_live_tickets() {
  local ticket
  for ticket in "$1"/tickets/[0-9]*; do
    [[ -e "${ticket}" ]] || continue
    if hsm_bq_ticket_alive "${ticket}"; then
      printf '%s\n' "${ticket##*/}"
    else
      rm -f "${ticket}"
    fi
  done
}

hsm_bq_duration() {
  local secs="$1"
  if ((secs >= 3600)); then
    printf '%dh%02dm' $((secs / 3600)) $((secs % 3600 / 60))
  elif ((secs >= 60)); then
    printf '%dm%02ds' $((secs / 60)) $((secs % 60))
  else
    printf '%ds' "${secs}"
  fi
}

# One-line description of a ticket: pid, age, cwd, command.
hsm_bq_describe() {
  local pid="" start="" enqueued="" cwd="" cmd=""
  {
    IFS= read -r pid
    IFS= read -r start
    IFS= read -r enqueued
    IFS= read -r cwd
    IFS= read -r cmd
  } <"$1" 2>/dev/null || true
  [[ "${enqueued}" =~ ^[0-9]+$ ]] || enqueued="$(date +%s)"
  printf 'pid %s, %s, %s: %s' "${pid}" "$(hsm_bq_duration $(($(date +%s) - enqueued)))" "${cwd}" "${cmd}"
}

# True when pid $1 is this shell or one of its ancestors.
hsm_bq_is_self_or_ancestor() {
  local target="$1" pid="$$" hops=0
  [[ "${target}" =~ ^[0-9]+$ ]] || return 1
  while [[ "${pid}" =~ ^[0-9]+$ ]] && ((pid > 1 && hops < 64)); do
    [[ "${pid}" == "${target}" ]] && return 0
    pid="$(ps -o ppid= -p "${pid}" 2>/dev/null | tr -d ' ')"
    hops=$((hops + 1))
  done
  return 1
}

# True when the live slot holder is this caller's ticket owner or an ancestor:
# the caller is part of the build that holds the machine.
hsm_bq_slot_is_ours() {
  local dir="$1" owner="$2" holder="" holder_pid=""
  holder="$(readlink "${dir}/slot" 2>/dev/null || true)"
  [[ -n "${holder}" && -e "${dir}/tickets/${holder}" ]] || return 1
  hsm_bq_ticket_alive "${dir}/tickets/${holder}" || return 1
  IFS= read -r holder_pid <"${dir}/tickets/${holder}" 2>/dev/null || return 1
  [[ "${holder_pid}" == "${owner}" ]] || hsm_bq_is_self_or_ancestor "${holder_pid}"
}

hsm_bq_prepare_dir() {
  local dir="$1"
  mkdir -p -m 700 "${dir}/tickets" 2>/dev/null || return 1
  # A queue dir another user planted in /tmp must not steer our builds.
  [[ -O "${dir}" && -w "${dir}/tickets" ]]
}

# Wait for the build slot. Arguments describe the command for `status`.
hsm_build_queue_acquire() {
  [[ "${HSM_BUILD_QUEUE:-1}" != 0 ]] || return 0
  local dir owner="${HSM_BQ_OWNER_PID:-$$}"
  dir="$(hsm_bq_dir)"
  [[ "${owner}" =~ ^[0-9]+$ ]] || {
    hsm_bq_log "HSM_BQ_OWNER_PID must be a pid; got '${owner}'"
    exit 64
  }

  # A build launched by the current holder already owns the machine.
  if [[ -n "${HSM_BUILD_QUEUE_TICKET:-}" &&
    "$(readlink "${dir}/slot" 2>/dev/null)" == "${HSM_BUILD_QUEUE_TICKET}" ]]; then
    return 0
  fi

  local timeout="${HSM_BUILD_QUEUE_TIMEOUT_SECS:-0}" poll="${HSM_BUILD_QUEUE_POLL_SECS:-2}"
  [[ "${timeout}" =~ ^[0-9]+$ ]] || {
    hsm_bq_log "HSM_BUILD_QUEUE_TIMEOUT_SECS must be an integer; got '${timeout}'"
    exit 64
  }
  [[ "${poll}" =~ ^[0-9]+(\.[0-9]+)?$ ]] || {
    hsm_bq_log "HSM_BUILD_QUEUE_POLL_SECS must be a number; got '${poll}'"
    exit 64
  }

  if ! hsm_bq_prepare_dir "${dir}"; then
    hsm_bq_log "cannot use queue dir ${dir}; building without the queue"
    return 0
  fi
  if hsm_bq_slot_is_ours "${dir}" "${owner}"; then
    return 0
  fi

  local name tmp
  name="$(printf '%012d-%010d' "$(date +%s)" "$$")"
  tmp="${dir}/tickets/.${name}.tmp"
  if ! printf '%s\n' "${owner}" "$(hsm_bq_proc_start "${owner}")" "$(date +%s)" "${PWD}" "$*" >"${tmp}" 2>/dev/null ||
    ! mv -f "${tmp}" "${dir}/tickets/${name}" 2>/dev/null; then
    rm -f "${tmp}" 2>/dev/null
    hsm_bq_log "cannot write a ticket in ${dir}; building without the queue"
    return 0
  fi
  HSM_BQ_ACTIVE_DIR="${dir}"
  HSM_BQ_ACTIVE_NAME="${name}"
  trap 'hsm_build_queue_release' EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  trap 'exit 129' HUP

  local began now live holder ticket ahead stale note last_note="" last_print=0
  began="$(date +%s)"
  while :; do
    # Another ticket of the same build (a sibling rustc of this cargo, or a
    # nested build's parent) took the slot: drop this ticket and proceed.
    if hsm_bq_slot_is_ours "${dir}" "${owner}"; then
      rm -f "${dir}/tickets/${name}"
      HSM_BQ_ACTIVE_NAME=""
      trap - INT TERM HUP
      return 0
    fi
    live="$(hsm_bq_live_tickets "${dir}")"
    holder="$(readlink "${dir}/slot" 2>/dev/null || true)"
    stale=0
    if [[ -n "${holder}" ]] && ! grep -qxF -- "${holder}" <<<"${live}"; then
      stale=1
    fi

    ahead=0
    for ticket in ${live}; do
      [[ "${ticket}" == "${holder}" ]] && continue
      [[ "${ticket}" == "${name}" ]] && break
      ahead=$((ahead + 1))
    done

    # Only the head of the line reclaims a dead holder's slot, so two waiters
    # never race to delete each other's fresh claim.
    if ((ahead == 0)); then
      if ((stale)); then
        rm -f "${dir}/slot"
        holder=""
      fi
      if [[ -z "${holder}" ]] && ln -s "${name}" "${dir}/slot" 2>/dev/null; then
        export HSM_BUILD_QUEUE_TICKET="${name}"
        trap - INT TERM HUP
        # Only the slot holder evicts, so sessions never evict concurrently.
        if declare -F hsm_bq_make_room >/dev/null; then
          hsm_bq_make_room || true
        fi
        now="$(date +%s)"
        if [[ -n "${last_note}" ]]; then
          hsm_bq_log "slot acquired after $(hsm_bq_duration $((now - began)))"
        fi
        return 0
      fi
    fi

    now="$(date +%s)"
    if ((timeout > 0 && now - began >= timeout)); then
      hsm_bq_log "gave up after $(hsm_bq_duration $((now - began))) in line (HSM_BUILD_QUEUE_TIMEOUT_SECS=${timeout})"
      exit 75
    fi

    note="#$((ahead + 1)) in line"
    if [[ -n "${holder}" && "${stale}" == 0 ]]; then
      note="${note}; building: $(hsm_bq_describe "${dir}/tickets/${holder}")"
    fi
    if [[ "${note%%;*}" != "${last_note%%;*}" ]] || ((now - last_print >= 60)); then
      hsm_bq_log "machine busy, waiting ${note}"
      last_print="${now}"
    fi
    last_note="${note}"
    sleep "${poll}"
  done
}

# Free the slot early (before a long-running step that is not a build).
hsm_build_queue_release() {
  [[ -n "${HSM_BQ_ACTIVE_NAME:-}" ]] || return 0
  if [[ "$(readlink "${HSM_BQ_ACTIVE_DIR}/slot" 2>/dev/null)" == "${HSM_BQ_ACTIVE_NAME}" ]]; then
    rm -f "${HSM_BQ_ACTIVE_DIR}/slot"
  fi
  rm -f "${HSM_BQ_ACTIVE_DIR}/tickets/${HSM_BQ_ACTIVE_NAME}"
  HSM_BQ_ACTIVE_NAME=""
  unset HSM_BUILD_QUEUE_TICKET
}

hsm_build_queue_status() {
  local dir live holder ticket position=0
  dir="$(hsm_bq_dir)"
  printf 'build queue: %s\n' "${dir}"
  if [[ ! -d "${dir}/tickets" ]]; then
    printf '  idle\n'
    return 0
  fi
  live="$(hsm_bq_live_tickets "${dir}")"
  holder="$(readlink "${dir}/slot" 2>/dev/null || true)"
  if [[ -n "${holder}" ]] && grep -qxF -- "${holder}" <<<"${live}"; then
    printf '  building  %s\n' "$(hsm_bq_describe "${dir}/tickets/${holder}")"
  else
    holder=""
  fi
  for ticket in ${live}; do
    [[ "${ticket}" == "${holder}" ]] && continue
    position=$((position + 1))
    printf '  #%-8s %s\n' "${position}" "$(hsm_bq_describe "${dir}/tickets/${ticket}")"
  done
  if [[ -z "${holder}" && "${position}" == 0 ]]; then
    printf '  idle\n'
  fi
}

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  set -euo pipefail
  case "${1:-}" in
    status)
      hsm_build_queue_status
      ;;
    run)
      shift
      [[ "${1:-}" == "--" ]] && shift
      [[ $# -gt 0 ]] || {
        echo "usage: build-queue.sh run [--] COMMAND [ARGS...]" >&2
        exit 64
      }
      hsm_build_queue_acquire "$@"
      exec "$@"
      ;;
    *)
      echo "usage: build-queue.sh status | run [--] COMMAND [ARGS...]" >&2
      exit 64
      ;;
  esac
fi
