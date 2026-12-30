#!/usr/bin/env bash
# Builds native/libcodeindex.a: Tree-sitter, nine grammars and bridge.c.
# Versions and checksums come from the repository's Cargo.lock, so this index
# and the Rust one split files identically. Sources come from the local Cargo
# cache, or from crates.io when they are not there. Does nothing when up to date.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
lock=$here/../../Cargo.lock
archive=$here/native/libcodeindex.a
stamp=$here/native/libcodeindex.stamp
packages=(tree-sitter tree-sitter-rust tree-sitter-python tree-sitter-javascript
  tree-sitter-typescript tree-sitter-go tree-sitter-java tree-sitter-c tree-sitter-cpp)

# Prints "version checksum" of a locked package.
locked() {
  awk -v want="name = \"$1\"" '
    $0 == want { found = 1; next }
    /^\[\[package\]\]/ { found = 0 }
    found && $1 == "version" { version = $3 }
    found && $1 == "checksum" { gsub(/"/, "", version); gsub(/"/, "", $3); print version, $3; exit }
  ' "$lock"
}

pins=$(for package in "${packages[@]}"; do echo "$package $(locked "$package")"; done)
want=$({ printf '%s\n' "$pins"; cat "$here/native/bridge.c" "$0"; } | shasum -a 256)
if [[ -f $archive && -f $stamp && $(<"$stamp") == "$want" ]]; then exit 0; fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
while read -r package version checksum; do
  [[ -n $checksum ]] || { echo "$package is not in Cargo.lock" >&2; exit 1; }
  file=$package-$version.crate
  cp "${CARGO_HOME:-$HOME/.cargo}"/registry/cache/*/"$file" "$work/$file" 2>/dev/null ||
    curl -fsSL --proto '=https' -o "$work/$file" "https://static.crates.io/crates/$package/$file"
  echo "$checksum  $work/$file" | shasum -a 256 -c - >/dev/null ||
    { echo "$file does not match Cargo.lock" >&2; exit 1; }
  mkdir "$work/$package"
  tar -xzf "$work/$file" -C "$work/$package" --strip-components 1
done <<<"$pins"

core=$work/tree-sitter
# $0 and $1 belong to the inner shell.
# shellcheck disable=SC2016
case $(uname) in
  Darwin) flags='-mmacosx-version-min=15.0 -D_DARWIN_C_SOURCE' ;;
  *) flags='-fPIC -D_GNU_SOURCE' ;;
esac
compile="exec clang $flags"' -std=c11 -O2 -fvisibility=hidden -w -c \
  -I "$0/include" -I "$0/src" -I "$(dirname "$1")" "$1" -o "$2"'
{
  echo "$core/src/lib.c" "$work/core.o"
  echo "$here/native/bridge.c" "$work/bridge.o"
  for source in "$work"/tree-sitter-*/src/*.c "$work"/tree-sitter-typescript/*/src/*.c; do
    object=${source#"$work/"}
    echo "$source" "$work/${object//\//_}.o"
  done
} | xargs -P 4 -L 1 sh -c "$compile" "$core"
rm -f "$archive"
ar -rcs "$archive" "$work"/*.o 2>/dev/null
echo "$want" >"$stamp"
