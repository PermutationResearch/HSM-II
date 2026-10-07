#!/bin/sh
# Run a command, or open a shell, with the toolchain pinned in nix/flake.nix.
#
#   bash scripts/dev-shell.sh                                     # interactive shell
#   bash scripts/dev-shell.sh bash scripts/cargo-reliable.sh check --lib   # one command
#   bash scripts/dev-shell.sh --agent COMMAND...                  # plus the guarded git
#
# --agent puts scripts/agent-bin first on PATH, so `git` refuses force-pushes,
# remote deletions and hook skips (see scripts/agent-bin/git). It is for
# coding-agent sessions only: the Company OS runtime disables hooks and skips
# verification on purpose and fails under the guard.
#
# The flake is loaded as path:<root>/nix, so Nix copies only nix/ into the
# store. Loading it from the repository root would copy every tracked file
# (about 200 MB) again after each change. Runbook: docs/NIX_DEV_SHELL.md

agent=0
if [ "${1:-}" = --agent ]; then
  agent=1
  shift
fi

# Shells started before Nix was installed, or that skip /etc/zshrc, lack it
# on PATH; the multi-user install always puts it in the default profile.
nix_profile=${HSM_NIX_DEFAULT_PROFILE:-/nix/var/nix/profiles/default}
if ! command -v nix >/dev/null 2>&1 && [ -x "$nix_profile/bin/nix" ]; then
  PATH="$nix_profile/bin:$PATH"
  export PATH
fi

if ! command -v nix >/dev/null 2>&1; then
  printf '%s\n' 'dev-shell: nix is not installed.' \
    '  Install it and do the first run: docs/NIX_DEV_SHELL.md' >&2
  exit 1
fi

root=$(cd "$(dirname "$0")/.." && pwd -P) || exit 1

[ "$#" -gt 0 ] || set -- bash
if [ "$agent" = 1 ]; then
  # shellcheck disable=SC2016 # expanded by the inner shell, inside the dev shell
  set -- sh -c 'PATH="$0:$PATH"; exec "$@"' "$root/scripts/agent-bin" "$@"
fi

exec nix --extra-experimental-features 'nix-command flakes' \
  develop "path:$root/nix" --command "$@"
