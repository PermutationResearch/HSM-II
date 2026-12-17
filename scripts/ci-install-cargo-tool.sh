#!/usr/bin/env bash
# Install one pinned CI tool into its own cache root. Cache hits are verified,
# never repaired: a corrupt hit must remain a visible failure.
set -euo pipefail

if [[ "$#" -ne 4 ]]; then
  echo "usage: ci-install-cargo-tool.sh CRATE EXACT_VERSION INSTALL_ROOT CACHE_HIT" >&2
  exit 2
fi

crate="$1"
version="$2"
install_root="$3"
cache_hit="$4"

case "$crate" in
  wasm-bindgen-cli) binary="wasm-bindgen" ;;
  cargo-audit) binary="cargo-audit" ;;
  *) echo "unsupported CI tool: $crate" >&2; exit 2 ;;
esac
if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$ ]]; then
  echo "CI tool version must be exact: $version" >&2
  exit 2
fi
case "$install_root" in
  /*) ;;
  *) echo "CI tool install root must be absolute: $install_root" >&2; exit 2 ;;
esac
case "$cache_hit" in
  true) ;;
  false) cargo install "$crate" --version "$version" --locked --root "$install_root" ;;
  *) echo "CACHE_HIT must be true or false: $cache_hit" >&2; exit 2 ;;
esac

executable="$install_root/bin/$binary"
if [[ ! -x "$executable" ]]; then
  echo "required CI tool executable is missing: $executable" >&2
  exit 1
fi
reported="$("$executable" --version)"
if [[ "$reported" != "$binary $version" ]]; then
  echo "CI tool version mismatch: expected '$binary $version', got '$reported'" >&2
  exit 1
fi

if [[ -n "${GITHUB_PATH:-}" ]]; then
  printf '%s\n' "$install_root/bin" >> "$GITHUB_PATH"
fi
printf 'verified CI tool: %s\n' "$reported"
