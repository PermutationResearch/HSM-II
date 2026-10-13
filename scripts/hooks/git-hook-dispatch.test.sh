#!/usr/bin/env bash
# Public hook regression: with the shared dispatcher installed, a worktree on a
# branch that predates the check gate skips its legacy pre-commit instead of
# running it, while a gated branch's pre-commit still blocks.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
INSTALLER="${HSM_HOOK_INSTALLER_UNDER_TEST:-$ROOT/scripts/install-git-hook-dispatch.sh}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/hsm-hook-dispatch.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

g() { git -c user.name=test -c user.email=test@example.invalid -c commit.gpgsign=false "$@"; }
fail() { printf 'git-hook-dispatch test: %s\n' "$1" >&2; exit 1; }

repo="$WORK/repo"
g init -q -b main "$repo"
mkdir -p "$repo/.githooks" "$repo/scripts"
# The gated hook records that it ran and blocks while BLOCK exists.
cat > "$repo/.githooks/pre-commit" <<'SH'
#!/bin/sh
root=$(git rev-parse --show-toplevel)
sh "$root/scripts/check-before-commit.sh" || exit 1
SH
cat > "$repo/scripts/check-before-commit.sh" <<'SH'
#!/bin/sh
root=$(git rev-parse --show-toplevel)
touch "$root/../gated-ran"
[ ! -f "$root/BLOCK" ]
SH
chmod 755 "$repo/.githooks/pre-commit"
g -C "$repo" add -A && g -C "$repo" commit -q -m gated

# A branch cut before the gate: its pre-commit is the advisory Clippy hook.
g -C "$repo" checkout -q -b legacy
rm "$repo/scripts/check-before-commit.sh"
cat > "$repo/.githooks/pre-commit" <<'SH'
#!/bin/sh
touch "$(git rev-parse --show-toplevel)/../legacy-ran"  # stands in for rust-complexity-signal.mjs
exit 0
SH
chmod 755 "$repo/.githooks/pre-commit"
g -C "$repo" add -A && g -C "$repo" commit -q -m legacy
g -C "$repo" checkout -q main
g -C "$repo" worktree add -q "$WORK/legacy-wt" legacy

g -C "$repo" config core.hooksPath .githooks
(cd "$repo" && sh "$INSTALLER" >/dev/null)
(cd "$repo" && sh "$INSTALLER" --check >/dev/null) || fail 'installer --check rejects a fresh install'

# Legacy worktree: the commit succeeds, the legacy hook does not run, and git
# tells the committer how to get the gate instead of suggesting --no-verify.
echo change > "$WORK/legacy-wt/file"
g -C "$WORK/legacy-wt" add file
g -C "$WORK/legacy-wt" commit -q -m 'legacy change' 2> "$WORK/legacy.err" || fail 'legacy branch commit was refused'
[ ! -e "$WORK/legacy-ran" ] || fail 'the legacy advisory pre-commit still ran'
grep -q 'legacy predates the local check gate' "$WORK/legacy.err" || fail "missing legacy reason: $(cat "$WORK/legacy.err")"
grep -q 'Merge origin/main into legacy' "$WORK/legacy.err" || fail "missing upgrade message: $(cat "$WORK/legacy.err")"

# A hook the branch does not have is skipped with that reason, not the legacy one.
(cd "$WORK/legacy-wt" && sh "$(git rev-parse --git-common-dir)/hsm-hooks/pre-push" origin x </dev/null) 2> "$WORK/push.err" \
  || fail 'a missing branch hook must not block'
grep -q 'legacy has no .githooks/pre-push' "$WORK/push.err" || fail "wrong missing-hook reason: $(cat "$WORK/push.err")"

# Gated main checkout: the branch's own pre-commit still runs and still blocks.
touch "$repo/BLOCK"
echo change > "$repo/file"
g -C "$repo" add file
if g -C "$repo" commit -q -m 'blocked change' 2>/dev/null; then fail 'the gated pre-commit no longer blocks'; fi
[ -e "$WORK/gated-ran" ] || fail 'the gated pre-commit did not run'

# --uninstall restores the per-branch hooks path.
(cd "$repo" && sh "$INSTALLER" --uninstall >/dev/null)
[ "$(g -C "$repo" config --get core.hooksPath)" = .githooks ] || fail '--uninstall did not restore .githooks'
printf '%s\n' 'git hook dispatch regression passed'
