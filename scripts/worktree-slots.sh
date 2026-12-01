#!/usr/bin/env bash
# Worktree slot pool: a fixed set of long-lived git worktrees whose cargo
# targets stay warm, so sessions stop paying for cold builds.
#
# A session claims a slot, gets it switched to its branch or commit, works and
# builds there, and releases it when done. The slot keeps its path and its
# target/ between owners, so cargo's fingerprints and incremental state carry
# over: a branch switch rewrites only the files that differ, and only crates
# with changed files rebuild.
#
# Dependencies are shared between slots by cloning. A cold slot's target/ is
# seeded with an APFS clone (cp -c, copy-on-write, nearly free on disk) of the
# most recently built slot target, or of --seed-from DIR. Cargo artifact names
# do not depend on the checkout path, so the cloned crates.io artifacts are
# reused as Fresh. Cargo judges local crates fresh by source mtime, though, and
# a slot's sources can be older than the clone's build while differing in
# content. So after cloning, the fingerprints of every local (path) package
# are deleted and those crates rebuild once; only registry and git
# dependencies are reused. Never point two checkouts at one target dir: the
# artifact names collide and the mtime check reuses stale ones.
#
#   worktree-slots.sh claim [REF]                 detach a slot at REF (default origin/main)
#   worktree-slots.sh claim --branch NAME         switch a slot to existing branch NAME
#   worktree-slots.sh claim --new-branch NAME [REF]  create NAME at REF in a slot
#       options: --label TEXT (owner shown in status), --seed-from TARGET_DIR
#       prints the slot path on stdout; exits 75 when every slot is busy
#   worktree-slots.sh release [SLOT|PATH]         free a clean slot (default: the one holding $PWD)
#   worktree-slots.sh renew [SLOT|PATH]           restart a claim's lease
#   worktree-slots.sh status                      list slots, owners, heads, target warmth
#   worktree-slots.sh prune-report [--out FILE] [--sizes]
#       report cargo target dirs on the cache volume that look stale; deletes nothing
#
# Knobs: HSM_SLOT_POOL_DIR (default /Volumes/HSMAuditBuildCache/slots),
# HSM_SLOT_COUNT (3), HSM_SLOT_LEASE_HOURS (24), HSM_SLOT_DEFAULT_REF
# (origin/main), HSM_SLOT_CACHE_ROOT (dir of the pool, for prune-report),
# HSM_SLOT_REPO (the repository; default this script's checkout), HSM_SLOT_LABEL.
#
# A claim whose lease expired is reclaimed only when its tree is clean and no
# process has its working directory inside the slot. Builds still go through
# the machine's build queue; the pool only decides where they build.
# Written for bash 3.2 (macOS /bin/bash).
set -euo pipefail

SCRIPT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO="${HSM_SLOT_REPO:-${SCRIPT_ROOT}}"
POOL="${HSM_SLOT_POOL_DIR:-/Volumes/HSMAuditBuildCache/slots}"
COUNT="${HSM_SLOT_COUNT:-3}"
LEASE_HOURS="${HSM_SLOT_LEASE_HOURS:-24}"
DEFAULT_REF="${HSM_SLOT_DEFAULT_REF:-origin/main}"
CLAIMS="${POOL}/.claims"
EX_BUSY=75

die() {
  printf 'worktree-slots: %s\n' "$*" >&2
  exit 1
}
say() { printf 'worktree-slots: %s\n' "$*" >&2; }

usage() {
  sed -n '/^#   worktree-slots.sh/,/^#       report/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2
  exit 64
}

[[ "${COUNT}" =~ ^[1-9][0-9]*$ ]] || die "HSM_SLOT_COUNT must be a positive integer"
[[ "${LEASE_HOURS}" =~ ^[0-9]+$ ]] || die "HSM_SLOT_LEASE_HOURS must be an integer"

slot_path() { printf '%s/slot-%s\n' "${POOL}" "$1"; }
claim_dir() { printf '%s/slot-%s\n' "${CLAIMS}" "$1"; }
is_worktree() { [[ -e "$1/.git" ]] && git -C "$1" rev-parse --is-inside-work-tree >/dev/null 2>&1; }
is_clean() { [[ -z "$(git -C "$1" status --porcelain --untracked-files=normal 2>/dev/null)" ]]; }
now() { date +%s; }

# Epoch of the newest build into target dir $1; prints nothing if none.
last_build() {
  local dir="$1" sub mtime newest=0
  for sub in debug/deps debug/.fingerprint release/deps release/.fingerprint; do
    [[ -d "${dir}/${sub}" ]] || continue
    mtime="$(stat -f %m "${dir}/${sub}" 2>/dev/null)" || continue
    if [[ "${mtime}" =~ ^[0-9]+$ ]] && ((mtime > newest)); then newest="${mtime}"; fi
  done
  if ((newest > 0)); then printf '%s\n' "${newest}"; fi
}

# True when some process has its working directory inside $1.
in_use() {
  local root cwds cwd
  root="$(cd "$1" 2>/dev/null && pwd -P)" || return 1
  cwds="$(lsof -d cwd -Fn 2>/dev/null || true)"
  while IFS= read -r cwd; do
    case "${cwd#n}/" in "${root}/"*) return 0 ;; esac
  done <<<"$(printf '%s\n' "${cwds}" | grep '^n')"
  return 1
}

# Resolve SLOT|PATH (or $PWD) to a slot number.
resolve_slot() {
  local arg="${1:-}" n path
  if [[ -z "${arg}" ]]; then arg="${PWD}"; fi
  if [[ "${arg}" =~ ^(slot-)?([0-9]+)$ ]]; then
    printf '%s\n' "${BASH_REMATCH[2]}"
    return 0
  fi
  path="$(cd "${arg}" 2>/dev/null && pwd -P)" || die "no such slot or path: ${arg}"
  for ((n = 1; n <= COUNT; n++)); do
    local sp
    sp="$(cd "$(slot_path "${n}")" 2>/dev/null && pwd -P)" || continue
    case "${path}/" in "${sp}/"*)
      printf '%s\n' "${n}"
      return 0
      ;;
    esac
  done
  die "${arg} is not inside a slot under ${POOL}"
}

# Release claims whose lease ran out, when nothing is lost by doing so.
sweep_expired() {
  local n cdir claimed sp lease=$((LEASE_HOURS * 3600))
  for ((n = 1; n <= COUNT; n++)); do
    cdir="$(claim_dir "${n}")"
    [[ -f "${cdir}/claimed_at" ]] || continue
    claimed="$(cat "${cdir}/claimed_at")"
    [[ "${claimed}" =~ ^[0-9]+$ ]] || continue
    (($(now) - claimed >= lease)) || continue
    sp="$(slot_path "${n}")"
    if is_worktree "${sp}" && ! is_clean "${sp}"; then continue; fi
    if [[ -d "${sp}" ]] && in_use "${sp}"; then continue; fi
    say "slot-${n}: lease of '$(cat "${cdir}/owner" 2>/dev/null)' expired; reclaiming"
    rm -rf "${cdir}"
  done
}

# Candidate slots, best first: same commit, then warmest target, then cold, then not yet created.
rank_slots() {
  local commit="$1" n sp head last
  for ((n = 1; n <= COUNT; n++)); do
    sp="$(slot_path "${n}")"
    if ! is_worktree "${sp}"; then
      printf '3 0 %s\n' "${n}"
      continue
    fi
    head="$(git -C "${sp}" rev-parse HEAD 2>/dev/null || true)"
    last="$(last_build "${sp}/target")"
    if [[ "${head}" == "${commit}" && -n "${last}" ]]; then
      printf '0 0 %s\n' "${n}"
    elif [[ -n "${last}" ]]; then
      printf '1 %s %s\n' "$((9999999999 - last))" "${n}"
    else
      printf '2 0 %s\n' "${n}"
    fi
  done | sort -n -k1,1 -k2,2 -k3,3 | awk '{print $3}'
}

# The most recently built slot target other than slot $1.
warmest_target() {
  local skip="$1" n t last best="" best_last=0
  for ((n = 1; n <= COUNT; n++)); do
    [[ "${n}" == "${skip}" ]] && continue
    t="$(slot_path "${n}")/target"
    last="$(last_build "${t}")"
    if [[ -n "${last}" ]] && ((last > best_last)); then
      best="${t}"
      best_last="${last}"
    fi
  done
  printf '%s\n' "${best}"
}

# Names of every local (path) package in the slot's workspace: the Cargo.lock
# entries without a source. `cargo metadata` is no substitute; it resolves every
# platform's dependencies and fails offline on crates never downloaded here.
local_packages() {
  [[ -f "$1/Cargo.lock" ]] || return 1
  awk '
    function flush() { if (name != "" && !sourced) print name; name = ""; sourced = 0 }
    /^\[\[package\]\]/ { flush() }
    /^name = "/ { name = $3; gsub(/"/, "", name) }
    /^source = / { sourced = 1 }
    END { flush() }' "$1/Cargo.lock" | sort -u
}

# Clone a warm target into slot $1 and invalidate its local packages.
seed_target() {
  local n="$1" from="$2" sp tmp names pattern profile fp base
  sp="$(slot_path "${n}")"
  [[ -d "${from}" ]] || {
    say "seed source ${from} does not exist; slot-${n} starts cold"
    return 0
  }
  if [[ "$(stat -f %d "${from}")" != "$(stat -f %d "${sp}")" ]]; then
    say "seed source ${from} is on another volume (no copy-on-write clone); slot-${n} starts cold"
    return 0
  fi
  names="$(local_packages "${sp}")" || names=""
  if [[ -z "${names}" ]]; then
    say "could not list slot-${n}'s local packages (no Cargo.lock); slot-${n} starts cold"
    return 0
  fi
  tmp="${sp}/target.seeding.$$"
  say "slot-${n}: cloning ${from} (copy-on-write)"
  if ! cp -c -R "${from}" "${tmp}" 2>/dev/null; then
    rm -rf "${tmp}"
    say "clone failed (cp -c needs APFS on one volume); slot-${n} starts cold"
    return 0
  fi
  pattern="^($(printf '%s\n' "${names}" | paste -sd '|' -))-[0-9a-f]{16}$"
  for profile in "${tmp}"/*/ "${tmp}"/*/*/; do
    fp="${profile}.fingerprint"
    [[ -d "${fp}" ]] || continue
    for base in "${fp}"/*; do
      base="${base##*/}"
      if [[ "${base}" =~ ${pattern} ]]; then rm -rf "${fp:?}/${base}"; fi
    done
  done
  mv "${tmp}" "${sp}/target"
  say "slot-${n}: seeded; dependencies reuse, $(printf '%s\n' "${names}" | wc -l | tr -d ' ') local packages rebuild once"
}

cmd_claim() {
  local mode=detach ref="" branch="" label="${HSM_SLOT_LABEL:-${USER:-user}@${HOSTNAME:-host} pid ${PPID}}" seed_from=""
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --branch) mode=branch branch="${2:?--branch needs a name}" && shift 2 ;;
      --new-branch) mode=new branch="${2:?--new-branch needs a name}" && shift 2 ;;
      --label) label="${2:?--label needs text}" && shift 2 ;;
      --seed-from) seed_from="${2:?--seed-from needs a dir}" && shift 2 ;;
      -h | --help) usage ;;
      -*) die "unknown option $1" ;;
      *) ref="$1" && shift ;;
    esac
  done
  [[ -n "${ref}" && "${mode}" == branch ]] && die "--branch takes no REF"
  ref="${ref:-${DEFAULT_REF}}"

  local commit
  if [[ "${mode}" == branch ]]; then
    git -C "${REPO}" show-ref --verify --quiet "refs/heads/${branch}" || die "no local branch ${branch}"
    commit="$(git -C "${REPO}" rev-parse "refs/heads/${branch}^{commit}")"
  else
    commit="$(git -C "${REPO}" rev-parse --verify --quiet "${ref}^{commit}")" || die "unknown ref ${ref}"
  fi
  if [[ "${mode}" == new ]] && git -C "${REPO}" show-ref --verify --quiet "refs/heads/${branch}"; then
    die "branch ${branch} already exists; use --branch ${branch}"
  fi

  mkdir -p "${CLAIMS}"
  sweep_expired

  local n sp cdir
  for n in $(rank_slots "${commit}"); do
    cdir="$(claim_dir "${n}")"
    mkdir "${cdir}" 2>/dev/null || continue
    sp="$(slot_path "${n}")"
    if ! is_worktree "${sp}"; then
      if [[ -e "${sp}" ]]; then
        rm -rf "${cdir}"
        say "slot-${n}: ${sp} exists but is not a worktree; skipping it"
        continue
      fi
      if ! git -C "${REPO}" worktree add --quiet --detach "${sp}" "${commit}" >&2; then
        rm -rf "${cdir}"
        die "could not create worktree ${sp}"
      fi
    elif ! is_clean "${sp}"; then
      rm -rf "${cdir}"
      say "slot-${n}: unclaimed but has uncommitted changes; skipping it (see: git -C ${sp} status)"
      continue
    fi

    local ok=true
    case "${mode}" in
      detach) git -C "${sp}" switch --quiet --detach "${commit}" >&2 || ok=false ;;
      branch) git -C "${sp}" switch --quiet "${branch}" >&2 || ok=false ;;
      new) git -C "${sp}" switch --quiet -c "${branch}" "${commit}" >&2 || ok=false ;;
    esac
    if [[ "${ok}" != true ]]; then
      rm -rf "${cdir}"
      die "slot-${n}: could not switch to ${branch:-${ref}} (a branch can be checked out in only one worktree)"
    fi

    if [[ ! -d "${sp}/target" ]]; then
      seed_from="${seed_from:-$(warmest_target "${n}")}"
      if [[ -n "${seed_from}" ]]; then seed_target "${n}" "${seed_from}"; fi
    fi

    printf '%s\n' "${label}" >"${cdir}/owner"
    printf '%s\n' "${branch:-${ref}}" >"${cdir}/ref"
    now >"${cdir}/claimed_at"
    say "slot-${n} claimed for '${label}' at ${branch:-${ref}}; unset CARGO_TARGET_DIR/HSM_CARGO_TARGET_DIR so builds use ${sp}/target"
    printf '%s\n' "${sp}"
    return 0
  done
  say "all ${COUNT} slots are busy:"
  cmd_status >&2
  exit "${EX_BUSY}"
}

cmd_release() {
  local n sp cdir
  n="$(resolve_slot "${1:-}")"
  sp="$(slot_path "${n}")"
  cdir="$(claim_dir "${n}")"
  [[ -d "${cdir}" ]] || die "slot-${n} is not claimed"
  if is_worktree "${sp}"; then
    is_clean "${sp}" || die "slot-${n} has uncommitted changes; commit or stash them first (nothing released)"
    git -C "${sp}" switch --quiet --detach >&2 || die "slot-${n}: could not detach HEAD"
  fi
  rm -rf "${cdir}"
  say "slot-${n} released; its target stays warm"
}

cmd_renew() {
  local n cdir
  n="$(resolve_slot "${1:-}")"
  cdir="$(claim_dir "${n}")"
  [[ -d "${cdir}" ]] || die "slot-${n} is not claimed"
  now >"${cdir}/claimed_at"
  say "slot-${n} lease renewed for ${LEASE_HOURS}h"
}

age() {
  local s="$1"
  if ((s < 3600)); then
    printf '%sm' "$((s / 60))"
  elif ((s < 172800)); then
    printf '%sh' "$((s / 3600))"
  else printf '%sd' "$((s / 86400))"; fi
}

cmd_status() {
  local n sp cdir state owner head target last claimed t
  t="$(now)"
  printf 'pool %s (%s slots, lease %sh)' "${POOL}" "${COUNT}" "${LEASE_HOURS}"
  if [[ -d "${POOL}" ]]; then printf ', %s free' "$(df -h "${POOL}" | awk 'NR==2 {print $4}')"; fi
  printf '\n'
  for ((n = 1; n <= COUNT; n++)); do
    sp="$(slot_path "${n}")"
    cdir="$(claim_dir "${n}")"
    owner="-"
    head="-"
    target="none"
    if ! is_worktree "${sp}"; then
      state="not created"
    else
      head="$(git -C "${sp}" symbolic-ref --quiet --short HEAD 2>/dev/null || git -C "${sp}" rev-parse --short HEAD)"
      last="$(last_build "${sp}/target")"
      if [[ -n "${last}" ]]; then target="built $(age $((t - last))) ago"; fi
      if [[ -d "${cdir}" ]]; then
        claimed="$(cat "${cdir}/claimed_at" 2>/dev/null || echo "${t}")"
        owner="$(cat "${cdir}/owner" 2>/dev/null || echo '?') for $(age $((t - claimed)))"
        state="claimed"
        if ((t - claimed >= LEASE_HOURS * 3600)); then state="expired"; fi
      else
        state="free"
      fi
      if ! is_clean "${sp}"; then state="${state}, dirty"; fi
    fi
    printf '  slot-%s  %-16s head %-36s target %-18s owner %s\n' "${n}" "${state}" "${head}" "${target}" "${owner}"
  done
}

# Prune report --------------------------------------------------------------

# "path<TAB>worktree-branch-or-empty" for every registered worktree.
worktree_index() {
  git -C "${REPO}" worktree list --porcelain | awk '
    /^worktree / { if (p != "") print p "\t" b; p = substr($0, 10); b = "" }
    /^branch /   { b = substr($0, 8); sub("refs/heads/", "", b) }
    /^detached/  { b = "(detached)" }
    END { if (p != "") print p "\t" b }'
}

looks_like_target() { [[ -f "$1/CACHEDIR.TAG" || -d "$1/debug/.fingerprint" || -d "$1/release/.fingerprint" ]]; }

cmd_prune_report() {
  local out="" sizes=false root="${HSM_SLOT_CACHE_ROOT:-$(dirname "${POOL}")}"
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --out) out="${2:?--out needs a file}" && shift 2 ;;
      --sizes) sizes=true && shift ;;
      *) die "unknown option $1" ;;
    esac
  done
  [[ -d "${root}" ]] || die "cache root ${root} does not exist"
  local index base_ref t
  index="$(worktree_index)"
  base_ref="$(git -C "${REPO}" rev-parse --verify --quiet "${DEFAULT_REF}^{commit}" || true)"
  t="$(now)"

  local candidates=() d
  for d in "${root}"/*/ "${root}"/*/target/ "${root}"/worktrees/*/target/ "${POOL}"/*/target/; do
    d="${d%/}"
    [[ -d "${d}" && ! -L "${d}" ]] || continue
    looks_like_target "${d}" || continue
    candidates+=("${d}")
  done

  {
    printf '# Cargo target dirs under %s\n\n' "${root}"
    # shellcheck disable=SC2016 # Markdown backticks, not a command substitution
    printf 'Generated %s by `scripts/worktree-slots.sh prune-report`. Nothing was deleted.\n\n' "$(date '+%Y-%m-%d %H:%M %Z')"
    printf 'Volume: %s free of %s.\n\n' "$(df -h "${root}" | awk 'NR==2 {print $4}')" "$(df -h "${root}" | awk 'NR==2 {print $2}')"
    printf 'Verdicts: **prune** = no registered worktree owns it or its branch is merged into %s, and idle for 2+ days; ' "${DEFAULT_REF}"
    printf '**review** = no owner on record or idle 3+ days, check before deleting; **keep** = slot target, or built in the last 2 days.\n'
    printf 'make-room evicts only top-level dirs that carry CACHEDIR.TAG, so an "untagged" dir is never reclaimed automatically.\n\n'
    printf '| Target | Size | Last build | Tagged | Owner | Verdict |\n|---|---|---|---|---|---|\n'
    for d in ${candidates[@]+"${candidates[@]}"}; do
      local last idle owner verdict size tagged wt branch
      # make-room may evict a target while the report runs; report what is left.
      [[ -d "${d}" ]] || continue
      last="$(last_build "${d}")"
      if [[ -n "${last}" ]]; then idle=$((t - last)); else idle=999999999; fi
      tagged=no
      [[ -f "${d}/CACHEDIR.TAG" ]] && tagged=yes
      size="-"
      if [[ "${sizes}" == true ]]; then size="$( (du -sh "${d}" 2>/dev/null || true) | awk '{print $1}')"; fi
      [[ -n "${size}" ]] || size="?"
      owner="none on record"
      verdict=review
      case "${d}" in
        "${POOL}"/*)
          owner="slot pool"
          verdict=keep
          ;;
        */target)
          wt="${d%/target}"
          branch="$(printf '%s\n' "${index}" | awk -F'\t' -v p="${wt}" '$1 == p {print $2; exit}')"
          if [[ -z "${branch}" ]]; then
            owner="no registered worktree at ${wt##*/}"
            verdict=prune
          elif [[ "${branch}" == "(detached)" ]]; then
            owner="worktree ${wt##*/} (detached)"
          else
            owner="worktree ${wt##*/} on ${branch}"
            if [[ -n "${base_ref}" ]] && git -C "${REPO}" merge-base --is-ancestor "refs/heads/${branch}" "${base_ref}" 2>/dev/null; then
              owner="${owner}, merged"
              verdict=prune
            fi
          fi
          ;;
      esac
      if [[ "${verdict}" != keep ]] && ((idle < 172800)); then verdict=keep; fi
      if [[ "${verdict}" == review && "${owner}" != "none on record" ]] && ((idle < 259200)); then verdict=keep; fi
      local lb="never"
      if [[ -n "${last}" ]]; then lb="$(age "${idle}") ago"; fi
      # shellcheck disable=SC2016 # Markdown backticks, not a command substitution
      printf '| `%s` | %s | %s | %s | %s | **%s** |\n' "${d}" "${size}" "${lb}" "${tagged}" "${owner}" "${verdict}"
    done
  } >"${out:-/dev/stdout}"
  if [[ -n "${out}" ]]; then say "wrote ${out}"; fi
}

case "${1:-}" in
  claim) shift && cmd_claim "$@" ;;
  release) shift && cmd_release "$@" ;;
  renew) shift && cmd_renew "$@" ;;
  status) cmd_status ;;
  prune-report) shift && cmd_prune_report "$@" ;;
  *) usage ;;
esac
