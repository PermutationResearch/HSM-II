#!/bin/sh
# Check each Rust file pre-commit passes in, and only that file.
#
# `rustfmt --check path.rs` follows `mod x;` declarations into child files, so
# staging `src/lib.rs` would fail on every unformatted module in the crate.
# Feeding the file through stdin stops the recursion. `--check` always exits 0
# on stdin, so compare the formatted output with the file instead.

crate_edition() {
  dir=$(dirname "$1")
  while [ "$dir" != "." ] && [ "$dir" != "/" ]; do
    if [ -f "$dir/Cargo.toml" ]; then
      edition=$(sed -n 's/^edition *= *"\([0-9]*\)".*/\1/p' "$dir/Cargo.toml" | head -n 1)
      printf '%s\n' "${edition:-2021}"
      return
    fi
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
