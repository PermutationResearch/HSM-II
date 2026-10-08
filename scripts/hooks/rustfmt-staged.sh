#!/bin/sh
# Check each Rust file pre-commit passes in, and only that file.
#
# `rustfmt --check path.rs` follows `mod x;` declarations into child files, so
# staging `src/lib.rs` would fail on every unformatted module in the crate.
# Feeding the file through stdin stops the recursion. `--check` always exits 0
# on stdin, so compare the formatted output with the file instead.

# Read only the requested TOML table, never an edition inside a dependency.
manifest_edition() {
  awk -v wanted="$2" '
    /^[[:space:]]*\[/ { section=$0; gsub(/[[:space:]]/, "", section) }
    section == "[" wanted "]" && /^[[:space:]]*edition[[:space:]]*=/ {
      value=$0; sub(/^[^=]*=[[:space:]]*/, "", value)
      if (value ~ /^"[0-9]+"/) { sub(/^"/, "", value); sub(/".*/, "", value); print value; exit }
    }
    wanted == "package" && section == "[package]" && /^[[:space:]]*edition\.workspace[[:space:]]*=[[:space:]]*true/ { print "workspace"; exit }
  ' "$1"
}

crate_edition() {
  dir=$(cd "$(dirname "$1")" && pwd)
  while :; do
    if [ -f "$dir/Cargo.toml" ]; then
      edition=$(manifest_edition "$dir/Cargo.toml" package)
      if [ "$edition" = workspace ]; then
        workspace_dir=$dir
        while :; do
          if [ -f "$workspace_dir/Cargo.toml" ]; then
            inherited=$(manifest_edition "$workspace_dir/Cargo.toml" workspace.package)
            if [ -n "$inherited" ]; then printf '%s\n' "$inherited"; return; fi
          fi
          [ "$workspace_dir" = / ] && break
          workspace_dir=$(dirname "$workspace_dir")
        done
      else
        printf '%s\n' "${edition:-2021}"
        return
      fi
      # Missing workspace metadata fails conservatively using the prior default.
      printf '2021\n'
      return
    fi
    [ "$dir" = / ] && break
    dir=$(dirname "$dir")
  done
  printf '2021\n'
}

status=0
for file in "$@"; do
  edition=$(crate_edition "$file")
  # shellcheck disable=SC2094 # both sides only read the file
  if ! rustfmt --edition "$edition" --emit stdout <"$file" 2>/dev/null | cmp -s - "$file"; then
    printf 'rustfmt: %s is unformatted or does not parse. Fix this file only:\n' "$file" >&2
    printf '  rustfmt --edition %s --emit stdout < %s > %s.fmt && mv %s.fmt %s\n' \
      "$edition" "$file" "$file" "$file" "$file" >&2
    status=1
  fi
done
exit "$status"
