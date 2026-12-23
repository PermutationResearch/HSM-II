#!/usr/bin/env bash
# Public hook regression: `git push origin <branch>` checks the pushed commit,
# not whatever branch the pushing checkout has out. A shared checkout on a
# broken branch must still push a clean branch, and a clean checkout must not
# wave through a broken branch.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
HOOK="${HSM_PRE_PUSH_UNDER_TEST:-$ROOT/.githooks/pre-push}"
CHECK="${HSM_PUSH_CHECK_UNDER_TEST:-$ROOT/scripts/check-before-push.sh}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/hsm-pre-push.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

g() { git -c user.name=test -c user.email=test@example.invalid -c commit.gpgsign=false "$@"; }
fail() { printf 'pre-push test: %s\n' "$1" >&2; exit 1; }

# Stand-ins for the slow tools; the TypeScript stub fails a package that holds
# a BROKEN marker, which is the failure the real bug surfaced.
mkdir -p "$WORK/bin" "$WORK/tmp"
printf '#!/bin/sh\nexit 0\n' > "$WORK/bin/gitleaks"
printf '#!/bin/sh\nexit 0\n' > "$WORK/bin/python-with-yaml"
chmod 755 "$WORK/bin/gitleaks" "$WORK/bin/python-with-yaml"
export PATH="$WORK/bin:$PATH" TMPDIR="$WORK/tmp"
export HSM_PUSH_BASE=main HSM_META_HARNESS_PYTHON="$WORK/bin/python-with-yaml"

repo="$WORK/repo"
g init -q -b main "$repo"
mkdir -p "$repo/.githooks" "$repo/scripts/meta-harness" "$repo/services/demo/node_modules/typescript/bin"
cp "$HOOK" "$repo/.githooks/pre-push"
chmod 755 "$repo/.githooks/pre-push"
cp "$CHECK" "$repo/scripts/check-before-push.sh"
cp "$ROOT/scripts/check-format.mjs" "$repo/scripts/check-format.mjs"
cp "$ROOT/scripts/local-tool-path.sh" "$repo/scripts/local-tool-path.sh"
cp "$ROOT/scripts/service-tests.sh" "$repo/scripts/service-tests.sh"
cp "$ROOT/scripts/service-tests.mjs" "$repo/scripts/service-tests.mjs"
printf '#!/bin/sh\nexit 0\n' > "$repo/scripts/check-before-commit.sh"
: > "$repo/scripts/meta-harness/replay_golden_trajectories.py"
printf 'node_modules/\n' > "$repo/.gitignore"
printf '{}\n' > "$repo/services/demo/tsconfig.json"
printf '{"scripts":{"typecheck":"node node_modules/typescript/bin/tsc --noEmit"}}\n' > "$repo/services/demo/package.json"
printf 'export const ok = 1;\n' > "$repo/services/demo/index.ts"
cat > "$repo/services/demo/node_modules/typescript/bin/tsc" <<'JS'
if (require("fs").existsSync("BROKEN")) {
  console.error("demo: error TS2307: Cannot find module");
  process.exit(1);
}
JS
g -C "$repo" add -A && g -C "$repo" commit -q -m base

g -C "$repo" checkout -q -b clean main
printf 'echo clean\n' > "$repo/scripts/clean.sh"
g -C "$repo" add -A && g -C "$repo" commit -q -m clean
g -C "$repo" checkout -q -b broken main
touch "$repo/services/demo/BROKEN"
g -C "$repo" add -A && g -C "$repo" commit -q -m broken

g init -q --bare "$WORK/remote.git"
g -C "$repo" remote add origin "$WORK/remote.git"
g -C "$repo" config core.hooksPath .githooks
worktrees_before=$(g -C "$repo" worktree list | wc -l)

# The checkout has `broken` out; pushing `clean` checks clean's code and passes.
g -C "$repo" checkout -q broken
g -C "$repo" push -q origin clean 2> "$WORK/clean.err" \
  || fail "a clean branch was refused because of the checked-out branch: $(cat "$WORK/clean.err")"
grep -q "checking refs/heads/clean" "$WORK/clean.err" || fail "the pushed ref was not named: $(cat "$WORK/clean.err")"

# The checkout has `clean` out; pushing `broken` checks broken's code and fails.
g -C "$repo" checkout -q clean
if g -C "$repo" push -q origin broken 2> "$WORK/broken.err"; then
  fail 'a broken branch passed because the checked-out branch was clean'
fi
grep -q 'demo: error TS2307' "$WORK/broken.err" || fail "the pushed branch's typecheck did not run: $(cat "$WORK/broken.err")"
g -C "$WORK/remote.git" rev-parse --verify --quiet refs/heads/broken >/dev/null && fail 'the broken branch reached the remote'

# The temporary worktrees are gone afterwards.
[ "$(g -C "$repo" worktree list | wc -l)" = "$worktrees_before" ] || fail "a temporary worktree was left: $(g -C "$repo" worktree list)"
# Runtime tools may populate TMPDIR with their own caches. The push checker
# must remove every directory in its own namespace, in addition to its worktree.
if compgen -G "$WORK/tmp/hsm-push-check.*" >/dev/null; then
  fail "temporary push-check files were left: $(ls -A "$WORK/tmp")"
fi

# Deleting a remote branch has no commit to check.
g -C "$repo" checkout -q broken
g -C "$repo" push -q origin :clean 2> "$WORK/delete.err" || fail "a branch deletion was refused: $(cat "$WORK/delete.err")"
grep -q 'checking' "$WORK/delete.err" && fail "a deletion ran checks: $(cat "$WORK/delete.err")"

# Git exports an absolute GIT_DIR to hooks run from a linked worktree. A pushed
# service whose test suite runs `git init` in a scratch directory must not
# reinitialize this repository: on 2026-10-17 that wrote core.bare = true into
# the shared config and broke every checkout.
g -C "$repo" checkout -q -b probe main
mkdir -p "$repo/services/gitprobe"
printf '{\n  "scripts": {\n    "test": "sh probe.sh"\n  }\n}\n' > "$repo/services/gitprobe/package.json"
printf 'scratch=$(mktemp -d)\n(cd "$scratch" && git init -q)\nrm -rf "$scratch"\n' > "$repo/services/gitprobe/probe.sh"
g -C "$repo" add -A && g -C "$repo" commit -q -m probe
g -C "$repo" checkout -q broken
g -C "$repo" worktree add -q "$WORK/wt" probe
g -C "$WORK/wt" push -q origin probe 2> "$WORK/probe.err" || fail "the probe branch was refused: $(cat "$WORK/probe.err")"
bare=$(g -C "$repo" config --get core.bare)
g -C "$repo" worktree remove --force "$WORK/wt"
[ "$bare" = false ] || fail "a pushed branch's test suite rewrote the repository config: core.bare=$bare"

# A pushed branch whose checks need a nested package's installed dependencies
# (as web/research/core/json-runtime's tests do) gets this checkout's, like the
# console and services. On 2026-11-22 a research branch pushed from another
# worktree failed: "The research package dependencies are not installed".
g -C "$repo" checkout -q -b nested main
mkdir -p "$repo/web/app/core/runtime"
printf '{}\n' > "$repo/web/app/core/runtime/package.json"
awk '{ print } /^cd "\$root" \|\| exit 1$/ { print "[ -e web/app/core/runtime/node_modules/installed ] || { echo \"nested: dependencies not installed\" >&2; exit 1; }" }' \
  "$repo/scripts/check-before-push.sh" > "$WORK/check.nested"
grep -q 'nested: dependencies not installed' "$WORK/check.nested" || fail 'the nested guard was not added to the branch check'
cp "$WORK/check.nested" "$repo/scripts/check-before-push.sh"
g -C "$repo" add -A && g -C "$repo" commit -q -m nested
mkdir -p "$repo/web/app/core/runtime/node_modules"
: > "$repo/web/app/core/runtime/node_modules/installed"
g -C "$repo" checkout -q clean
g -C "$repo" push -q origin nested 2> "$WORK/nested.err" \
  || fail "a nested package's installed dependencies were not lent to the pushed branch: $(cat "$WORK/nested.err")"
ls "$WORK/tmp" | grep -q '^hsm-push-check' && fail "the push check left its temporary worktree: $(ls "$WORK/tmp")"

printf '%s\n' 'pre-push pushed-ref regression passed'
