#!/usr/bin/env bash
# Contract test for scripts/agent-bin/git, the guarded git in agent shells.
#   bash scripts/agent-git-guard.test.sh
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
GUARD="${ROOT}/scripts/agent-bin/git"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-agent-git-guard.XXXXXX")"
trap 'rm -rf "${TMP_DIR}"' EXIT

# A stand-in for the real git: prints its arguments, and answers alias
# lookups from aliases.txt (name=expansion).
mkdir -p "${TMP_DIR}/real"
cat >"${TMP_DIR}/real/git" <<'EOF'
#!/bin/sh
case "$*" in
  *"config --get alias."*)
    for last; do :; done
    line=$(grep "^${last#alias.}=" "$FAKE_ALIASES") || exit 1
    printf '%s\n' "${line#*=}"
    exit 0 ;;
esac
printf 'ran:'
printf ' %s' "$@"
printf '\n'
EOF
chmod +x "${TMP_DIR}/real/git"
cat >"${TMP_DIR}/aliases.txt" <<'EOF'
st=status --short
fp=push -f
nv=commit --no-verify
deep=fp
sh=!git push --force
EOF

failures=0
fail() {
  printf 'FAIL: %s\n' "$1" >&2
  failures=$((failures + 1))
}

run_guard() {
  env -u GIT_CONFIG_PARAMETERS -u GIT_CONFIG_COUNT \
    HSM_REAL_GIT="${TMP_DIR}/real/git" FAKE_ALIASES="${TMP_DIR}/aliases.txt" "$@"
}

allowed() {
  local out status
  out=$(run_guard "${GUARD}" "$@" 2>&1)
  status=$?
  [ "${status}" -eq 0 ] && [ "${out}" = "ran: $*" ] ||
    fail "git $* should run unchanged; exit ${status}, output: ${out}"
}

refused() {
  local out status
  out=$(run_guard "${GUARD}" "$@" 2>&1)
  status=$?
  [ "${status}" -eq 1 ] && [[ "${out}" == *'agent git guard: refused'* ]] && [[ "${out}" != *ran:* ]] ||
    fail "git $* should be refused; exit ${status}, output: ${out}"
}

# Arguments are VAR=value assignments for the guard's environment.
refused_with_env() {
  local out status
  out=$(run_guard "$@" "${GUARD}" commit -m x 2>&1)
  status=$?
  [ "${status}" -eq 1 ] && [[ "${out}" != *ran:* ]] ||
    fail "commit with $* should be refused; exit ${status}, output: ${out}"
}

# Ordinary work passes through untouched.
allowed status
allowed log --format=%h -3
allowed -C /tmp status
allowed push origin main
allowed push -u origin feat/x
allowed push --follow-tags origin main
allowed push -o ci.skip origin main
allowed push origin feat/x:feat/x
allowed push --dry-run origin main
allowed commit -m 'fix -n handling'
allowed commit -m -n
allowed commit -am 'message'
allowed commit --message --no-verify
allowed merge -n feat/x
allowed config user.name 'Agent'
allowed config --get-all alias.fp
allowed st
allowed add -- --no-verify

# Rewriting or deleting remote history.
refused push -f
refused push --force origin main
refused push --forc origin main
refused push --force-with-lease
refused push --force-with-lease=main:abc123 origin main
refused push -uf origin feat/x
refused push origin +main
refused push origin -- +main
refused push origin :old-branch
refused push --delete origin old-branch
refused push -d origin old-branch
refused push --mirror origin
refused push --prune origin
refused -C /tmp push -f
refused send-pack --force remote main

# Skipping hooks.
refused push --no-verify origin main
refused push --no-veri origin main
refused commit --no-verify -m x
refused commit -n -m x
refused commit -anm x
refused merge --no-verify feat/x
refused rebase --no-verify main

# Config that turns hooks off, makes a plain push force, or hides a command in an alias.
refused -c core.hooksPath=/dev/null commit -m x
refused -c CORE.HOOKSPATH=/dev/null commit -m x
refused -c 'alias.p=push -f' p
refused --config-env=core.hooksPath=EMPTY commit -m x
refused config core.hooksPath /dev/null
refused config --unset core.hooksPath
refused config set alias.fp 'push -f'
refused config remote.origin.push '+refs/heads/*'
refused config remote.origin.mirror true
refused config --edit
refused_with_env GIT_CONFIG_PARAMETERS="'core.hookspath'='/dev/null'"
refused_with_env GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath

# Aliases expand before the check.
refused fp origin main
refused nv -m x
refused deep origin main
refused sh

# Without HSM_REAL_GIT it finds the next git on PATH, skipping itself and
# any symlink to itself, instead of exec'ing itself in a loop.
mkdir -p "${TMP_DIR}/link"
ln -s "${GUARD}" "${TMP_DIR}/link/git"
out=$(env -u HSM_REAL_GIT PATH="${TMP_DIR}/link:${ROOT}/scripts/agent-bin:${TMP_DIR}/real:/usr/bin:/bin" \
  FAKE_ALIASES="${TMP_DIR}/aliases.txt" git status 2>&1)
[ "${out}" = 'ran: status' ] || fail "PATH lookup should reach the real git; output: ${out}"
out=$(env -u HSM_REAL_GIT PATH="${TMP_DIR}/link:${ROOT}/scripts/agent-bin:${TMP_DIR}/real:/usr/bin:/bin" \
  FAKE_ALIASES="${TMP_DIR}/aliases.txt" git push -f 2>&1)
[[ "${out}" == *'agent git guard: refused'* ]] || fail "PATH lookup must still check; output: ${out}"

if [ "${failures}" -ne 0 ]; then
  printf 'agent git guard: %s check(s) failed\n' "${failures}" >&2
  exit 1
fi
printf 'agent git guard contract passed\n'
