#!/usr/bin/env bash
# Contract test for scripts/dev-shell.sh, using a fake nix that records its
# arguments and runs whatever follows --command, and a fake git that only
# echoes, so a broken --agent can never reach a real push.
#   bash scripts/dev-shell.test.sh
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-dev-shell.XXXXXX")"
trap 'rm -rf "${TMP_DIR}"' EXIT

mkdir -p "${TMP_DIR}/bin"
cat >"${TMP_DIR}/bin/nix" <<'EOF'
#!/bin/sh
printf '%s\n' "$*" >"$FAKE_NIX_LOG"
while [ "$#" -gt 0 ] && [ "$1" != --command ]; do shift; done
shift
exec "$@"
EOF
cat >"${TMP_DIR}/bin/git" <<'EOF'
#!/bin/sh
# No aliases are defined.
[ "$1 $2" = 'config --get' ] && exit 1
printf 'ran:'
printf ' %s' "$@"
printf '\n'
EOF
chmod +x "${TMP_DIR}/bin/nix" "${TMP_DIR}/bin/git"

failures=0
fail() {
  printf 'FAIL: %s\n' "$1" >&2
  failures=$((failures + 1))
}

with_nix() {
  env PATH="${TMP_DIR}/bin:${PATH}" FAKE_NIX_LOG="${TMP_DIR}/nix.log" "$@"
}

out=$(with_nix bash "${ROOT}/scripts/dev-shell.sh" printf ok)
[ "${out}" = ok ] || fail "the command should run inside nix develop; output: ${out}"
log=$(cat "${TMP_DIR}/nix.log")
[ "${log}" = "--extra-experimental-features nix-command flakes develop path:${ROOT}/nix --command printf ok" ] ||
  fail "nix should load path:<root>/nix, never the whole checkout; got: ${log}"

out=$(with_nix bash "${ROOT}/scripts/dev-shell.sh" sh -c 'command -v git')
[ "${out}" = "${TMP_DIR}/bin/git" ] || fail "the default shell must leave git alone; got: ${out}"

out=$(with_nix bash "${ROOT}/scripts/dev-shell.sh" --agent sh -c 'command -v git')
[ "${out}" = "${ROOT}/scripts/agent-bin/git" ] || fail "--agent should put the guarded git first; got: ${out}"

out=$(with_nix bash "${ROOT}/scripts/dev-shell.sh" --agent git push --force 2>&1)
[[ "${out}" == *'agent git guard: refused'* ]] && [[ "${out}" != *ran:* ]] ||
  fail "--agent git push --force should be refused; output: ${out}"

out=$(with_nix bash "${ROOT}/scripts/dev-shell.sh" --agent git status --short)
[ "${out}" = 'ran: status --short' ] || fail "--agent should pass ordinary git commands to the next git; output: ${out}"

mkdir -p "${TMP_DIR}/profile/bin"
cp "${TMP_DIR}/bin/nix" "${TMP_DIR}/profile/bin/nix"
out=$(env PATH=/usr/bin:/bin HSM_NIX_DEFAULT_PROFILE="${TMP_DIR}/profile" FAKE_NIX_LOG="${TMP_DIR}/nix.log" \
  bash "${ROOT}/scripts/dev-shell.sh" printf ok)
[ "${out}" = ok ] || fail "nix missing from PATH should be found in the default profile; output: ${out}"

out=$(env PATH=/usr/bin:/bin HSM_NIX_DEFAULT_PROFILE="${TMP_DIR}/no-profile" bash "${ROOT}/scripts/dev-shell.sh" true 2>&1)
status=$?
[ "${status}" -eq 1 ] && [[ "${out}" == *'nix is not installed'* ]] ||
  fail "without nix it should exit 1 and point at the runbook; exit ${status}, output: ${out}"

if [ "${failures}" -ne 0 ]; then
  printf 'dev-shell: %s check(s) failed\n' "${failures}" >&2
  exit 1
fi
printf 'dev-shell contract passed\n'
