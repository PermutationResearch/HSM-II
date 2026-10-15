#!/bin/sh
# Install the shared hook dispatcher for this clone and all of its worktrees.
#
#   bash scripts/install-git-hook-dispatch.sh            # install or refresh
#   bash scripts/install-git-hook-dispatch.sh --check    # exit 1 unless current
#   bash scripts/install-git-hook-dispatch.sh --uninstall  # back to .githooks
#
# The dispatcher lives in the git common dir, outside every branch, so all
# worktrees run the same entrypoint. See scripts/hooks/git-hook-dispatch.sh.
set -eu

source_root=$(cd "$(dirname "$0")/.." && pwd)
source="$source_root/scripts/hooks/git-hook-dispatch.sh"
common=$(cd "$(git rev-parse --git-common-dir)" && pwd)
dest="$common/hsm-hooks"

# Every hook this checkout's .githooks provides gets an entrypoint.
hooks=$(cd "$source_root/.githooks" && ls | tr '\n' ' ')

case "${1:-install}" in
  install | --install)
    mkdir -p "$dest"
    for hook in $hooks; do
      cp "$source" "$dest/$hook"
      chmod 755 "$dest/$hook"
    done
    git config core.hooksPath "$dest"
    printf 'core.hooksPath -> %s (%s)\n' "$dest" "${hooks% }"
    ;;
  --check)
    status=0
    [ "$(git config --get core.hooksPath || true)" = "$dest" ] || {
      printf 'core.hooksPath is not %s\n' "$dest" >&2
      status=1
    }
    for hook in $hooks; do
      cmp -s "$source" "$dest/$hook" || {
        printf '%s is missing or out of date\n' "$dest/$hook" >&2
        status=1
      }
    done
    [ "$status" -eq 0 ] && printf 'hook dispatcher is installed and current\n'
    exit "$status"
    ;;
  --uninstall)
    git config core.hooksPath .githooks
    rm -rf "$dest"
    printf 'core.hooksPath -> .githooks\n'
    ;;
  *)
    printf 'usage: %s [--check | --uninstall]\n' "$0" >&2
    exit 2
    ;;
esac
