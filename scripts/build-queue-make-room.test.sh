#!/usr/bin/env bash
# Contract for scripts/build-queue-make-room.sh: eviction never deletes while
# the build slot is held, keeps the eviction rules, never evicts twice while a
# delete is pending, and resumes trash a dead deleter left behind.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-make-room-test.XXXXXX")"
TMP_DIR="$(cd "${TMP_DIR}" && pwd -P)"
CACHE="${TMP_DIR}/cache"
TRASH="${CACHE}/.hsm-build-queue-trash"
LOG="${TMP_DIR}/evictions.log"
ERR="${TMP_DIR}/stderr.log"

pending() { # an evicted dir waits in the trash, or a deleter still runs
  local entry
  for entry in "${TRASH}"/*; do [[ -e "${entry}" ]] && return 0; done
  [[ -d "${TRASH}/.deleter" ]]
}
settled() { ! pending; }
wait_for() { # wait_for <description> <command...>
  local description="$1" _
  shift
  for _ in $(seq 1 200); do
    "$@" && return 0
    sleep 0.1
  done
  fail "timed out waiting for ${description}"
}
cleanup() {
  local _
  for _ in $(seq 1 100); do settled && break; sleep 0.1; done
  rm -rf "${TMP_DIR}"
}
trap cleanup EXIT

fail() {
  printf 'make-room contract failed: %s\n' "$*" >&2
  printf -- '--- stderr ---\n' >&2
  cat "${ERR}" >&2 2>/dev/null || true
  printf -- '--- log ---\n' >&2
  cat "${LOG}" >&2 2>/dev/null || true
  exit 1
}

# A slow rm for anything in the trash, standing in for the cache volume where
# deleting a 12 GB target held the build slot for ~35 minutes.
mkdir -p "${TMP_DIR}/bin"
cat >"${TMP_DIR}/bin/rm" <<'EOF'
#!/bin/sh
for arg in "$@"; do
  case "${arg}" in
    */.hsm-build-queue-trash/.deleter*) ;;
    */.hsm-build-queue-trash/?*) sleep "${SLOW_RM_SECS:-0}" ;;
  esac
done
exec /bin/rm "$@"
EOF
chmod +x "${TMP_DIR}/bin/rm"
export PATH="${TMP_DIR}/bin:${PATH}" SLOW_RM_SECS=3

# target <name> <idle-hours> [untagged]: a fake cargo target dir.
target() {
  local dir="${CACHE}/$1"
  mkdir -p "${dir}/debug/deps" "${dir}/debug/.fingerprint"
  [[ "${3:-}" == untagged ]] || : >"${dir}/CACHEDIR.TAG"
  local stamp
  stamp="$(date -v-"$2"H '+%Y%m%d%H%M.%S')"
  touch -t "${stamp}" "${dir}/debug/deps" "${dir}/debug/.fingerprint"
}

target keep-me 96
target old-a 72
target old-b 48
target fresh 1
target untagged-old 72 untagged
mkdir -p "${TMP_DIR}/elsewhere/debug/deps"
: >"${TMP_DIR}/elsewhere/CACHEDIR.TAG"
touch -t "$(date -v-72H '+%Y%m%d%H%M.%S')" "${TMP_DIR}/elsewhere/debug/deps"
ln -s "${TMP_DIR}/elsewhere" "${CACHE}/linked-old"

export HSM_BUILD_QUEUE_CACHE_ROOT="${CACHE}" HSM_BUILD_QUEUE_EVICTION_LOG="${LOG}" \
  HSM_BUILD_QUEUE_MIN_FREE_GIB=999999 HSM_BUILD_QUEUE_STALE_HOURS=24 \
  CARGO_TARGET_DIR="${CACHE}/keep-me"
unset HSM_BUILD_QUEUE_MAKE_ROOM
# shellcheck source=scripts/build-queue-make-room.sh
source "${ROOT}/scripts/build-queue-make-room.sh"

# 1. A low volume evicts the stalest eligible target without waiting for the delete.
began="$(date +%s)"
hsm_bq_make_room 2>>"${ERR}"
took=$(($(date +%s) - began))
((took <= 1)) || fail "make-room held the caller ${took}s while deleting (slot blocked)"
[[ ! -e "${CACHE}/old-a" ]] || fail "old-a, the stalest eligible target, was not evicted"
[[ -d "${CACHE}/keep-me" ]] || fail "evicted the slot holder's CARGO_TARGET_DIR"
pending || fail "evicted target never reached the trash"
grep -q "evicted ${CACHE}/old-a .*deleting in background" "${LOG}" || fail "eviction not logged"

# 2. While that delete is pending, nothing else is evicted.
hsm_bq_make_room 2>>"${ERR}"
[[ -d "${CACHE}/old-b" ]] || fail "evicted old-b while old-a was still being deleted"
grep -q 'still being deleted' "${ERR}" || fail "pending delete not reported"

# 3. The background deleter finishes and logs it.
wait_for "the deleter to empty the trash" settled
grep -q "deleted [0-9]*-old-a in" "${LOG}" || fail "deletion not logged"

# 4. Still low: the next run evicts the next stalest target.
hsm_bq_make_room 2>>"${ERR}"
[[ ! -e "${CACHE}/old-b" ]] || fail "old-b not evicted once the trash was empty"
wait_for "old-b's delete" settled

# 5. Ineligible dirs survive: fresh, untagged, symlinked, slot holder's.
hsm_bq_make_room 2>>"${ERR}"
for kept in fresh untagged-old linked-old keep-me; do
  [[ -e "${CACHE}/${kept}" ]] || fail "evicted ineligible ${kept}"
done
[[ -d "${TMP_DIR}/elsewhere/debug" ]] || fail "followed a symlink into another dir"
grep -q 'nothing is stale enough' "${ERR}" || fail "no-candidate case not reported"

# 6. With enough free space nothing is evicted.
target old-c 72
HSM_BUILD_QUEUE_MIN_FREE_GIB=0 hsm_bq_make_room 2>>"${ERR}"
[[ -d "${CACHE}/old-c" ]] || fail "evicted old-c although the volume had room"

# 7. Trash left by a deleter that died is resumed, even with room to spare.
mkdir -p "${TRASH}/123-orphan/debug" "${TRASH}/.deleter"
echo 999999 >"${TRASH}/.deleter/pid"
SLOW_RM_SECS=0 HSM_BUILD_QUEUE_MIN_FREE_GIB=0 hsm_bq_make_room 2>>"${ERR}"
wait_for "orphaned trash to be deleted" settled
[[ ! -e "${TRASH}/123-orphan" ]] || fail "orphaned trash was never deleted"

# 8. Winning the build slot runs make-room.
target old-d 200
(
  unset HSM_BUILD_QUEUE_TICKET HSM_BUILD_QUEUE
  export HSM_BUILD_QUEUE_DIR="${TMP_DIR}/queue" HSM_BUILD_QUEUE_POLL_SECS=0.1
  bash "${ROOT}/scripts/build-queue.sh" run -- true 2>>"${ERR}"
) || fail "build-queue.sh run failed"
[[ ! -e "${CACHE}/old-d" ]] || fail "acquiring the build slot did not run make-room"
wait_for "old-d's delete" settled

printf 'make-room contract: ok\n'
