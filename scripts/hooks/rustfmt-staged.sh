#!/bin/sh
# Check each Rust file pre-commit passes in, and only that file.
#
# `rustfmt --check path.rs` follows `mod x;` declarations into child files, so
# staging `src/lib.rs` would fail on every unformatted module in the crate.
# Feeding the file through stdin stops the recursion. `--check` always exits 0
# on stdin, so compare the formatted output with the file instead.

# Read the Cargo scalar forms needed here without requiring a TOML runtime.
# Scope keys to their table: workspace.package must not override package.
manifest_field() {
  awk -v field="$2" '
    function scalar(line, quote, value, end) {
      sub(/^[^=]*=[[:space:]]*/, "", line)
      quote = substr(line, 1, 1)
      if (quote == "\"" || quote == "\047") {
        value = substr(line, 2)
        end = index(value, quote)
        if (end) return substr(value, 1, end - 1)
      }
      return "invalid"
    }
    /^[[:space:]]*\[/ {
      table = $0
      sub(/^[[:space:]]*\[/, "", table)
      sub(/\].*$/, "", table)
      gsub(/[[:space:]]/, "", table)
      if (field == "is-workspace" && table ~ /^workspace($|\.)/) {
        print "true"; exit
      }
      next
    }
    {
      line = $0
      sub(/^[[:space:]]*/, "", line)
      if (field == "workspace-path" && table == "package" && line ~ /^workspace[[:space:]]*=/) {
        print scalar(line); exit
      }
      if (field == "workspace-edition" && table == "workspace.package" && line ~ /^edition[[:space:]]*=/) {
        print scalar(line); exit
      }
      if (field == "edition") {
        if ((table == "package" && line ~ /^edition\.workspace[[:space:]]*=[[:space:]]*true([[:space:]#]|$)/) ||
            (table == "package.edition" && line ~ /^workspace[[:space:]]*=[[:space:]]*true([[:space:]#]|$)/) ||
            (table == "package" && line ~ /^edition[[:space:]]*=[[:space:]]*\{[[:space:]]*workspace[[:space:]]*=[[:space:]]*true[[:space:]]*\}/)) {
          print "workspace"; exit
        }
        if (table == "package" && line ~ /^edition[[:space:]]*=/) {
          print scalar(line); exit
        }
      }
    }
  ' "$1"
}

crate_edition() {
  dir=$(CDPATH='' cd "$(dirname "$1")" && pwd) || return 1
  while :; do
    if [ -f "$dir/Cargo.toml" ]; then
      edition=$(manifest_field "$dir/Cargo.toml" edition)
      if [ "$edition" != workspace ]; then
        printf '%s\n' "${edition:-2021}"
        return
      fi
      workspace=$(manifest_field "$dir/Cargo.toml" workspace-path)
      if [ -n "$workspace" ]; then
        case "$workspace" in
          /*) dir=$workspace ;;
          *) dir=$dir/$workspace ;;
        esac
        dir=$(CDPATH='' cd "$dir" && pwd) || return 1
        edition=$(manifest_field "$dir/Cargo.toml" workspace-edition) || return 1
      else
        while :; do
          if [ -f "$dir/Cargo.toml" ] && [ "$(manifest_field "$dir/Cargo.toml" is-workspace)" = true ]; then
            edition=$(manifest_field "$dir/Cargo.toml" workspace-edition)
            break
          fi
          [ "$dir" != / ] || break
          dir=$(dirname "$dir")
        done
      fi
      if [ -z "$edition" ] || [ "$edition" = workspace ]; then
        printf 'rustfmt: cannot resolve inherited edition for %s\n' "$1" >&2
        return 1
      fi
      printf '%s\n' "$edition"
      return
    fi
    [ "$dir" != / ] || break
    dir=$(dirname "$dir")
  done
  printf '2021\n'
}

status=0
for file in "$@"; do
  if ! edition=$(crate_edition "$file"); then
    status=1
    continue
  fi
  # shellcheck disable=SC2094 # both sides only read the file
  if ! rustfmt --edition "$edition" --emit stdout <"$file" 2>/dev/null | cmp -s - "$file"; then
    printf 'rustfmt: %s is unformatted or does not parse. Fix this file only:\n' "$file" >&2
    printf '  rustfmt --edition %s --emit stdout < %s > %s.fmt && mv %s.fmt %s\n' \
      "$edition" "$file" "$file" "$file" "$file" >&2
    status=1
  fi
done
exit "$status"
