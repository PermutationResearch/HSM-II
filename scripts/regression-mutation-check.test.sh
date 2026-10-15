#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUNNER="${ROOT}/scripts/regression-mutation-check.sh"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/regression-mutation-check-test.XXXXXX")"
trap 'rm -rf "${TMP_DIR}"' EXIT

repo="${TMP_DIR}/repo"
mkdir -p "${repo}"
cd "${repo}"
git init -q
git config user.email test@example.invalid
git config user.name test
printf 'value=1\n' >guarded.txt
printf 'value=1\n' >unguarded.txt
git add . && git commit -q -m fixture

# Mutation directories live outside the fixture repo so creating them never dirties it.
mutations="${TMP_DIR}/mutations"
add_mutation() {
  local name="$1" file="$2" check="$3" expect="${4:-}"
  mkdir -p "${mutations}/${name}"
  printf 'value=2\n' >"${file}"
  git diff -- "${file}" >"${mutations}/${name}/defect.patch"
  git apply -R "${mutations}/${name}/defect.patch"
  printf '%s\n' "${check}" >"${mutations}/${name}/check"
  [[ -z "${expect}" ]] || printf '%s\n' "${expect}" >"${mutations}/${name}/expect"
}

guard='grep -q value=1 guarded.txt || { echo "guarded value changed"; exit 1; }'
add_mutation caught guarded.txt "${guard}" 'guarded value changed'
add_mutation survived unguarded.txt "${guard}"
add_mutation red-baseline guarded.txt 'exit 1'
add_mutation crashed guarded.txt 'grep -q value=1 guarded.txt || { echo "segfault"; exit 139; }' 'guarded value changed'

run() {
  local status=0
  REGRESSION_MUTATIONS_DIR="${mutations}" bash "${RUNNER}" "$@" >"${TMP_DIR}/out" 2>&1 || status=$?
  printf '%s' "${status}"
}

expect_run() {
  local want_status="$1" want_line="$2"
  shift 2
  local got
  got="$(run "$@")"
  if [[ "${got}" != "${want_status}" ]] || ! grep -q "${want_line}" "${TMP_DIR}/out"; then
    printf 'regression-mutation-check %s: expected exit %s and "%s", got exit %s:\n' "$*" "${want_status}" "${want_line}" "${got}" >&2
    cat "${TMP_DIR}/out" >&2
    exit 1
  fi
  if [[ -n "$(git status --porcelain)" ]]; then
    printf 'regression-mutation-check %s left the fixture tree dirty:\n' "$*" >&2
    git status --short >&2
    exit 1
  fi
}

expect_run 0 'CAUGHT    caught' caught
expect_run 1 'SURVIVED  survived' survived
expect_run 1 'BROKEN    red-baseline: check fails on the clean tree' red-baseline
expect_run 1 'BROKEN    crashed: check failed without the expected output' crashed
expect_run 1 '1 of 2 mutations not caught' caught survived
expect_run 0 'caught' --list

printf 'value=1\nedited\n' >guarded.txt
git commit -q -am 'guarded file moved on'
expect_run 1 'BROKEN    caught: defect.patch no longer applies' caught

printf 'uncommitted\n' >>guarded.txt
status="$(run caught)"
[[ "${status}" == "2" ]] && grep -q 'uncommitted changes' "${TMP_DIR}/out" || {
  printf 'a dirty target must be refused with exit 2, got %s:\n' "${status}" >&2
  cat "${TMP_DIR}/out" >&2
  exit 1
}
[[ "$(tail -1 guarded.txt)" == "uncommitted" ]] || {
  printf 'refusal must leave uncommitted work untouched\n' >&2
  exit 1
}

printf 'regression-mutation-check contract passed\n'
