#!/usr/bin/env bash
# Make room for the build that just took the machine's build slot.
#
# Sourced by build-queue.sh. hsm_bq_make_room runs once per build, right after
# hsm_build_queue_acquire wins the slot, so only one session evicts at a time.
# Owner-approved policy (2026-10-16).
#
# When the build-cache volume has less than HSM_BUILD_QUEUE_MIN_FREE_GIB free,
# it evicts the stalest whole cargo target directory directly under
# HSM_BUILD_QUEUE_CACHE_ROOT. A directory is evictable only when all of these
# hold:
#   - it carries cargo's CACHEDIR.TAG (it is a regenerable build cache);
#   - its last build (newest mtime of debug|release deps/.fingerprint) is at
#     least HSM_BUILD_QUEUE_STALE_HOURS old;
#   - it is not the CARGO_TARGET_DIR of the build that holds the slot.
# Source trees, worktrees, databases, symlinks and untagged directories are
# never touched. Every eviction is appended to the eviction log.
#
# Eviction never deletes while the slot is held. On the slow cache volume a
# 12 GB rm once held the slot for ~35 minutes and stalled every queued build.
# Instead the directory is renamed into ${CACHE_ROOT}/.hsm-build-queue-trash
# (same volume, so the rename is instant) and a detached deleter removes it in
# the background. Free space returns as that delete progresses, so while a
# deletion is pending no further directory is evicted; the next build in line
# evicts again if the volume is still low. Each run also restarts the deleter
# for trash a crashed deleter left behind.
#
# Knobs: HSM_BUILD_QUEUE_MAKE_ROOM=0 disables it; HSM_BUILD_QUEUE_CACHE_ROOT
# (default /Volumes/HSMAuditBuildCache); HSM_BUILD_QUEUE_MIN_FREE_GIB (default
# 10); HSM_BUILD_QUEUE_STALE_HOURS (default 24); HSM_BUILD_QUEUE_EVICTION_LOG
# (default ~/.hsmii/build-queue/evictions.log).
# Written for bash 3.2 (macOS /bin/bash).

hsm_bq_free_kib() {
  df -k "$1" 2>/dev/null | awk 'NR==2 {print $4}'
}

# Epoch of the last build into target dir $1; prints nothing if it has none.
hsm_bq_last_build() {
  local dir="$1" sub mtime newest=0
  for sub in debug/deps debug/.fingerprint release/deps release/.fingerprint; do
    [[ -d "${dir}/${sub}" ]] || continue
    mtime="$(stat -f %m "${dir}/${sub}" 2>/dev/null)" || continue
    if [[ "${mtime}" =~ ^[0-9]+$ ]] && ((mtime > newest)); then
      newest="${mtime}"
    fi
  done
  if ((newest > 0)); then
    printf '%s\n' "${newest}"
  fi
}

# "<last-build-epoch> <dir>" for every evictable cache, unsorted.
hsm_bq_evictable() {
  local root="$1" keep="$2" stale_secs="$3" now dir last
  now="$(date +%s)"
  for dir in "${root}"/*/; do
    dir="${dir%/}"
    [[ -d "${dir}" && ! -L "${dir}" && -f "${dir}/CACHEDIR.TAG" ]] || continue
    if [[ -n "${keep}" && "$(cd "${dir}" 2>/dev/null && pwd -P)" == "${keep}" ]]; then
      continue
    fi
    last="$(hsm_bq_last_build "${dir}")"
    [[ -n "${last}" ]] || continue
    ((now - last >= stale_secs)) || continue
    printf '%s %s\n' "${last}" "${dir}"
  done
}

hsm_bq_trash_dir() {
  printf '%s/.hsm-build-queue-trash\n' "$1"
}

hsm_bq_eviction_log() {
  printf '%s\n' "${HSM_BUILD_QUEUE_EVICTION_LOG:-${HOME}/.hsmii/build-queue/evictions.log}"
}

# True while evicted directories wait in the trash to be deleted.
hsm_bq_evictions_pending() {
  local trash entry
  trash="$(hsm_bq_trash_dir "$1")"
  for entry in "${trash}"/*; do
    [[ -e "${entry}" ]] && return 0
  done
  return 1
}

# Start a detached deleter for the trash unless a live one already runs.
# The deleter takes ${trash}/.deleter (mkdir is atomic) and, before letting
# go, rechecks the trash so an eviction that lands as it finishes is not
# stranded.
hsm_bq_start_deleter() {
  local trash lock pid log
  trash="$(hsm_bq_trash_dir "$1")"
  lock="${trash}/.deleter"
  log="$(hsm_bq_eviction_log)"
  hsm_bq_evictions_pending "$1" || return 0
  if ! mkdir "${lock}" 2>/dev/null; then
    IFS= read -r pid <"${lock}/pid" 2>/dev/null || pid=""
    if [[ "${pid}" =~ ^[0-9]+$ ]] && kill -0 "${pid}" 2>/dev/null; then
      return 0
    fi
    rm -rf "${lock}" 2>/dev/null
    mkdir "${lock}" 2>/dev/null || return 0
  fi
  (
    trap '' HUP INT
    sh -c 'echo "${PPID}"' >"${lock}/pid"
    while :; do
      for entry in "${trash}"/*; do
        [[ -e "${entry}" ]] || continue
        started="$(date +%s)"
        rm -rf -- "${entry:?}" 2>/dev/null
        printf '%s deleted %s in %ss\n' "$(date '+%Y-%m-%dT%H:%M:%S')" "${entry##*/}" \
          "$(($(date +%s) - started))" >>"${log}" 2>/dev/null
      done
      rm -rf "${lock}" 2>/dev/null
      hsm_bq_evictions_pending "$1" || break
      mkdir "${lock}" 2>/dev/null || break
      sh -c 'echo "${PPID}"' >"${lock}/pid"
    done
  ) </dev/null >/dev/null 2>&1 &
  disown 2>/dev/null || true
}

hsm_bq_make_room() {
  [[ "${HSM_BUILD_QUEUE_MAKE_ROOM:-1}" != 0 ]] || return 0
  local root="${HSM_BUILD_QUEUE_CACHE_ROOT:-/Volumes/HSMAuditBuildCache}"
  local min_gib="${HSM_BUILD_QUEUE_MIN_FREE_GIB:-10}"
  local stale_hours="${HSM_BUILD_QUEUE_STALE_HOURS:-24}"
  [[ -d "${root}" ]] || return 0
  if ! [[ "${min_gib}" =~ ^[0-9]+$ && "${stale_hours}" =~ ^[0-9]+$ ]]; then
    printf 'build-queue: make-room: MIN_FREE_GIB and STALE_HOURS must be integers; skipping\n' >&2
    return 0
  fi
  # Resume a deleter that died with trash still waiting.
  hsm_bq_start_deleter "${root}"

  local need=$((min_gib * 1048576)) free
  free="$(hsm_bq_free_kib "${root}")"
  [[ "${free}" =~ ^[0-9]+$ ]] || return 0
  ((free >= need)) && return 0
  if hsm_bq_evictions_pending "${root}"; then
    printf 'build-queue: make-room: %s GiB free (< %s); an earlier eviction is still being deleted\n' \
      "$((free / 1048576))" "${min_gib}" >&2
    return 0
  fi

  local keep="" log last dir age trash dest
  if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
    keep="$(cd "${CARGO_TARGET_DIR}" 2>/dev/null && pwd -P)"
  fi
  read -r last dir < <(hsm_bq_evictable "${root}" "${keep}" $((stale_hours * 3600)) | sort -n | head -1) || true
  if [[ -z "${dir:-}" ]]; then
    printf 'build-queue: make-room: %s GiB free (< %s); nothing is stale enough to evict\n' \
      "$((free / 1048576))" "${min_gib}" >&2
    return 0
  fi
  trash="$(hsm_bq_trash_dir "${root}")"
  dest="${trash}/$(date +%s)-${dir##*/}"
  if ! { mkdir -p "${trash}" 2>/dev/null && mv -- "${dir}" "${dest}" 2>/dev/null; }; then
    printf 'build-queue: make-room: could not move %s aside; skipping\n' "${dir##*/}" >&2
    return 0
  fi
  age=$((($(date +%s) - last) / 3600))
  log="$(hsm_bq_eviction_log)"
  mkdir -p "$(dirname "${log}")" 2>/dev/null
  printf '%s evicted %s (idle %sh, free before %s MiB) for build in %s; deleting in background\n' \
    "$(date '+%Y-%m-%dT%H:%M:%S')" "${dir}" "${age}" "$((free / 1024))" "${PWD}" >>"${log}" 2>/dev/null
  printf 'build-queue: make-room: %s GiB free (< %s); evicted %s (idle %sh), deleting in background\n' \
    "$((free / 1048576))" "${min_gib}" "${dir##*/}" "${age}" >&2
  hsm_bq_start_deleter "${root}"
  return 0
}
