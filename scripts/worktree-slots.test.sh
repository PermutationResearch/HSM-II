#!/usr/bin/env bash
# Contract for scripts/worktree-slots.sh: slots are claimed exclusively, keep
# their warm targets across owners, seed cold targets without reusing local
# crates, never lose uncommitted work, and prune-report deletes nothing.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SLOTS="${ROOT}/scripts/worktree-slots.sh"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-worktree-slots-test.XXXXXX")"
TMP_DIR="$(cd "${TMP_DIR}" && pwd -P)"
pids=()
cleanup() {
  for pid in ${pids[@]+"${pids[@]}"}; do kill "${pid}" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "${TMP_DIR}"
}
trap cleanup EXIT

fail() {
  printf 'worktree-slots contract failed: %s\n' "$*" >&2
  bash "${SLOTS}" status >&2 || true
  exit 1
}

REPO="${TMP_DIR}/repo"
POOL="${TMP_DIR}/pool"
export HSM_SLOT_REPO="${REPO}" HSM_SLOT_POOL_DIR="${POOL}" HSM_SLOT_COUNT=2 \
  HSM_SLOT_DEFAULT_REF=main HSM_SLOT_LEASE_HOURS=24 HSM_SLOT_LABEL=test
unset CARGO_TARGET_DIR HSM_SLOT_CACHE_ROOT

git init -q -b main "${REPO}"
mkdir -p "${REPO}/crates/a/src"
printf '[workspace]\nmembers = ["crates/a"]\nresolver = "2"\n' >"${REPO}/Cargo.toml"
# The registry dependency is never downloaded, as on this host, where
# `cargo metadata` fails offline for crates other platforms need.
printf '[package]\nname = "a"\nversion = "0.1.0"\nedition = "2021"\n[dependencies]\nnever-downloaded-zz = "=0.0.1"\n' >"${REPO}/crates/a/Cargo.toml"
printf 'pub fn n() -> u32 { 1 }\n' >"${REPO}/crates/a/src/lib.rs"
printf '/target/\n' >"${REPO}/.gitignore"
cat >"${REPO}/Cargo.lock" <<'EOF'
version = 4

[[package]]
name = "a"
version = "0.1.0"
dependencies = [
 "never-downloaded-zz",
]

[[package]]
name = "never-downloaded-zz"
version = "0.0.1"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "0000000000000000000000000000000000000000000000000000000000000000"
EOF
git -C "${REPO}" add -A
git -C "${REPO}" -c user.email=t@t -c user.name=t commit -qm init
git -C "${REPO}" branch feat/x
MAIN="$(git -C "${REPO}" rev-parse main)"

claim() { bash "${SLOTS}" claim "$@" 2>>"${TMP_DIR}/stderr.log"; }
slots() { bash "${SLOTS}" "$@" 2>>"${TMP_DIR}/stderr.log"; }
fake_target() { # fake_target <dir>: a built cargo target with dep + local fingerprints
  mkdir -p "$1/debug/deps" "$1/debug/.fingerprint"
  : >"$1/CACHEDIR.TAG"
  : >"$1/debug/deps/libitoa-0123456789abcdef.rlib"
  mkdir -p "$1/debug/.fingerprint/a-0123456789abcdef" \
    "$1/debug/.fingerprint/a-extra-0123456789abcdef" \
    "$1/debug/.fingerprint/itoa-0123456789abcdef"
}

# 1. A claim creates slot-1 detached at the default ref and prints its path.
s1="$(claim)" || fail "first claim exited $?"
[[ "${s1}" == "${POOL}/slot-1" ]] || fail "first claim printed '${s1}', want ${POOL}/slot-1"
[[ "$(git -C "${s1}" rev-parse HEAD)" == "${MAIN}" ]] || fail "slot-1 is not at main"
git -C "${s1}" symbolic-ref -q HEAD >/dev/null && fail "slot-1 should be detached"

# 2. --branch puts the next free slot on that branch.
s2="$(claim --branch feat/x)" || fail "branch claim exited $?"
[[ "${s2}" == "${POOL}/slot-2" ]] || fail "branch claim printed '${s2}'"
[[ "$(git -C "${s2}" symbolic-ref --short HEAD)" == feat/x ]] || fail "slot-2 is not on feat/x"

# 3. With every slot claimed, a claim exits 75 and claims nothing.
set +e
claim >/dev/null
rc=$?
set -e
[[ "${rc}" == 75 ]] || fail "claim on a full pool exited ${rc}, want 75"

# 4. Release refuses a dirty slot and keeps the claim; a clean release frees the branch.
printf 'wip\n' >"${s2}/wip.txt"
slots release slot-2 && fail "release of a dirty slot succeeded"
[[ -f "${s2}/wip.txt" ]] || fail "release touched uncommitted work"
slots status | grep -q 'slot-2  claimed, dirty' || fail "slot-2 should still be claimed and dirty"
rm "${s2}/wip.txt"
slots release "${s2}" || fail "clean release failed"
git -C "${REPO}" worktree list --porcelain | grep -q 'refs/heads/feat/x' && fail "release kept feat/x checked out"

# 5. A released slot keeps its target, and the warm slot is preferred over a cold one.
fake_target "${s1}/target"
slots release slot-1 || fail "release slot-1 failed"
again="$(claim)" || fail "reclaim exited $?"
[[ "${again}" == "${s1}" ]] || fail "reclaim picked ${again}, want the warm ${s1}"
[[ -f "${s1}/target/debug/deps/libitoa-0123456789abcdef.rlib" ]] || fail "release dropped slot-1's warm target"

# 6. A cold slot is seeded by clone: dependency artifacts stay, local package fingerprints go.
s2="$(claim --label seeded)" || fail "seeding claim exited $?"
[[ "${s2}" == "${POOL}/slot-2" ]] || fail "seeding claim picked ${s2}"
fp="${s2}/target/debug/.fingerprint"
[[ -f "${s2}/target/debug/deps/libitoa-0123456789abcdef.rlib" ]] || fail "seed lost the dependency artifact"
[[ -d "${fp}/itoa-0123456789abcdef" ]] || fail "seed dropped a dependency fingerprint"
[[ -d "${fp}/a-extra-0123456789abcdef" ]] || fail "seed dropped a-extra, which only shares a prefix with local package a"
[[ ! -e "${fp}/a-0123456789abcdef" ]] || fail "seed kept local package a's fingerprint (stale-artifact hazard)"
[[ -d "${s1}/target/debug/.fingerprint/a-0123456789abcdef" ]] || fail "seeding modified the source target"

# 7. An expired lease is reclaimed only when the slot is clean and nobody is inside it.
printf 'wip\n' >"${s2}/wip.txt"
(cd "${s1}" && exec sleep 60) &
pids+=($!)
sleep 0.5
set +e
HSM_SLOT_LEASE_HOURS=0 claim >/dev/null
rc=$?
set -e
[[ "${rc}" == 75 ]] || fail "expired claims were reclaimed while slot-1 was in use or slot-2 dirty (exit ${rc})"
kill "${pids[0]}" 2>/dev/null || true
wait "${pids[0]}" 2>/dev/null || true
taken="$(HSM_SLOT_LEASE_HOURS=0 claim --label taker)" || fail "expired clean slot was not reclaimed"
[[ "${taken}" == "${s1}" ]] || fail "reclaim took ${taken}, want the clean ${s1}"
[[ -f "${s2}/wip.txt" ]] || fail "reclaim touched slot-2's uncommitted work"
HSM_SLOT_LEASE_HOURS=0 slots status | grep -q 'slot-2  expired, dirty' || fail "reclaim dropped slot-2's dirty claim"
rm "${s2}/wip.txt"
slots release slot-1 && slots release slot-2 || fail "cleanup releases failed"

# 8. Parallel claims never share a slot.
for i in 1 2 3 4; do
  (
    set +e
    out="$(bash "${SLOTS}" claim --label "p${i}" 2>/dev/null)"
    printf '%s %s\n' "$?" "${out}" >"${TMP_DIR}/par-${i}"
  ) &
done
wait
ok="$(cat "${TMP_DIR}"/par-* | awk '$1 == 0 {print $2}' | sort)"
busy="$(cat "${TMP_DIR}"/par-* | awk '$1 == 75' | wc -l | tr -d ' ')"
[[ "$(printf '%s\n' "${ok}" | wc -l | tr -d ' ')" == 2 ]] || fail "want 2 parallel winners, got: ${ok}"
[[ "$(printf '%s\n' "${ok}" | sort -u | wc -l | tr -d ' ')" == 2 ]] || fail "two parallel claims got the same slot: ${ok}"
[[ "${busy}" == 2 ]] || fail "want 2 parallel claims to exit 75, got ${busy}"
slots release slot-1 && slots release slot-2 || fail "releases after parallel claims failed"

# 9. prune-report classifies target dirs and deletes nothing.
CACHE="${TMP_DIR}/cache"
fake_target "${CACHE}/old-target"
touch -t 202001010000 "${CACHE}/old-target/debug/deps" "${CACHE}/old-target/debug/.fingerprint"
fake_target "${CACHE}/fresh-target"
mkdir -p "${CACHE}/not-a-target"
report="$(HSM_SLOT_CACHE_ROOT="${CACHE}" slots prune-report)" || fail "prune-report failed"
printf '%s\n' "${report}" | grep -q "old-target\` .* \*\*review\*\*" || fail "old untracked target not marked review: ${report}"
printf '%s\n' "${report}" | grep -q "fresh-target\` .* \*\*keep\*\*" || fail "fresh target not marked keep: ${report}"
printf '%s\n' "${report}" | grep -q not-a-target && fail "a plain dir was reported as a target"
[[ -d "${CACHE}/old-target/debug/deps" ]] || fail "prune-report deleted something"

# 10. --sizes survives a target du cannot fully read (or one evicted mid-report).
mkdir -p "${CACHE}/old-target/locked"
chmod 000 "${CACHE}/old-target/locked"
report="$(HSM_SLOT_CACHE_ROOT="${CACHE}" slots prune-report --sizes)" || fail "prune-report --sizes stopped on an unreadable target"
chmod 755 "${CACHE}/old-target/locked"
printf '%s\n' "${report}" | grep -q "fresh-target" || fail "prune-report --sizes dropped later rows"

printf 'worktree-slots contract: ok\n'
