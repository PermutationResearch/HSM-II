#!/bin/sh
# One hook entrypoint shared by every worktree of this repository.
#
# scripts/install-git-hook-dispatch.sh copies this file into the git common
# dir and points core.hooksPath at it. A relative core.hooksPath (.githooks)
# made each worktree run the hook from its own branch, so branches cut before
# the local check gate kept the old advisory hook: it cold-built Clippy into the
# worktree's target/, exited 0 whatever it found, and taught agents to commit
# with --no-verify. This entrypoint still runs each branch's own hook, but
# never that legacy pre-commit.

hook=$(basename "$0")
root=$(git rev-parse --show-toplevel 2>/dev/null) || exit 0
branch_hook="$root/.githooks/$hook"

if [ "$hook" = pre-commit ]; then
  # The gated pre-commit runs scripts/check-before-commit.sh; the legacy one
  # does not, and nothing it ran could block a commit.
  if [ -f "$branch_hook" ] && [ -f "$root/scripts/check-before-commit.sh" ] &&
    grep -q 'check-before-commit\.sh' "$branch_hook"; then
    exec sh "$branch_hook" "$@"
  fi
elif [ -f "$branch_hook" ]; then
  exec sh "$branch_hook" "$@"
fi

branch=$(git symbolic-ref --quiet --short HEAD 2>/dev/null || echo 'this commit')
if [ -f "$branch_hook" ]; then
  reason="predates the local check gate"
else
  reason="has no .githooks/$hook"
fi
printf '%s\n' \
  "[$hook] $branch $reason, so its $hook checks are skipped." \
  "[$hook] Merge origin/main into $branch to get them. Do not use --no-verify." >&2
exit 0
