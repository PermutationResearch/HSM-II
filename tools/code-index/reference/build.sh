#!/usr/bin/env bash
# Builds reference/check with FTLC from the Tree-sitter crates pinned in
# Cargo.lock and a pinned SQLite amalgamation. FTLC links no prebuilt library,
# so every dependency is compiled from source on the same command line.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
lock=$here/../../../Cargo.lock
out=$here/check
cache=$here/.cache
stamp=$cache/stamp
packages=(tree-sitter tree-sitter-rust tree-sitter-python tree-sitter-javascript
  tree-sitter-typescript tree-sitter-go tree-sitter-java tree-sitter-c tree-sitter-cpp)
sqlite_url=https://www.sqlite.org/2025/sqlite-amalgamation-3500400.zip
sqlite_sha=1d3049dd0f830a025a53105fc79fd2ab9431aea99e137809d064d8ee8356b032

ftlc=${FTLC:-}
if [[ -z $ftlc ]]; then
  if command -v ftlc >/dev/null; then ftlc=$(command -v ftlc)
  elif [[ -x $HOME/.ftlc/bin/ftlc ]]; then ftlc=$HOME/.ftlc/bin/ftlc
  else
    echo "needs ftlc on PATH, or FTLC=/path/to/ftlc. Install: curl -fsSL https://ftlc.sh | bash" >&2
    echo "The published binary is x86-64 Linux. On another machine, build FTLC from source or run this check in an E2B sandbox." >&2
    exit 1
  fi
fi

sum() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | awk '{ print $1 }'
  else shasum -a 256 "$1" | awk '{ print $1 }'
  fi
}

locked() {
  awk -v want="name = \"$1\"" '
    $0 == want { found = 1; next }
    /^\[\[package\]\]/ { found = 0 }
    found && $1 == "version" { version = $3 }
    found && $1 == "checksum" { gsub(/"/, "", version); gsub(/"/, "", $3); print version, $3; exit }
  ' "$lock"
}

pins=$(for package in "${packages[@]}"; do echo "$package $(locked "$package")"; done)
want=$(printf '%s\n%s\n%s\n%s\n' "$pins" "$sqlite_sha" "$(sum "$here/check.c")" "$(sum "$here/build.sh")")
if [[ -x $out && -f $stamp && $(<"$stamp") == "$want" ]]; then exit 0; fi

mkdir -p "$cache"
src=$cache/src
rm -rf "$src"
mkdir -p "$src"
while read -r package version checksum; do
  [[ -n $checksum ]] || { echo "$package is not in Cargo.lock" >&2; exit 1; }
  file=$package-$version.crate
  cp "${CARGO_HOME:-$HOME/.cargo}"/registry/cache/*/"$file" "$cache/$file" 2>/dev/null ||
    curl -fsSL --proto '=https' -o "$cache/$file" "https://static.crates.io/crates/$package/$file"
  got=$(sum "$cache/$file")
  [[ $got == "$checksum" ]] || { echo "$file does not match Cargo.lock" >&2; exit 1; }
  mkdir "$src/$package"
  tar -xzf "$cache/$file" -C "$src/$package" --strip-components 1
done <<<"$pins"

if [[ ! -f $cache/sqlite.zip || $(sum "$cache/sqlite.zip") != "$sqlite_sha" ]]; then
  curl -fsSL --proto '=https' -o "$cache/sqlite.zip" "$sqlite_url"
fi
[[ $(sum "$cache/sqlite.zip") == "$sqlite_sha" ]] || { echo "SQLite amalgamation does not match the pinned checksum" >&2; exit 1; }
rm -rf "$cache/sqlite"
mkdir -p "$cache/sqlite"
unzip -qo "$cache/sqlite.zip" -d "$cache/sqlite"
sql=$cache/sqlite/sqlite-amalgamation-3500400

core=$src/tree-sitter
"$ftlc" -DSQLITE_ENABLE_FTS5 -DSQLITE_THREADSAFE=1 \
  -I "$core/include" -I "$core/src" -I "$sql" \
  -I "$src/tree-sitter-rust/src" \
  -I "$src/tree-sitter-python/src" \
  -I "$src/tree-sitter-javascript/src" \
  -I "$src/tree-sitter-typescript/typescript/src" \
  -I "$src/tree-sitter-typescript/tsx/src" \
  -I "$src/tree-sitter-go/src" \
  -I "$src/tree-sitter-java/src" \
  -I "$src/tree-sitter-c/src" \
  -I "$src/tree-sitter-cpp/src" \
  "$here/check.c" "$core/src/lib.c" "$sql/sqlite3.c" \
  "$src/tree-sitter-rust/src/parser.c" "$src/tree-sitter-rust/src/scanner.c" \
  "$src/tree-sitter-python/src/parser.c" "$src/tree-sitter-python/src/scanner.c" \
  "$src/tree-sitter-javascript/src/parser.c" "$src/tree-sitter-javascript/src/scanner.c" \
  "$src/tree-sitter-typescript/typescript/src/parser.c" "$src/tree-sitter-typescript/typescript/src/scanner.c" \
  "$src/tree-sitter-typescript/tsx/src/parser.c" "$src/tree-sitter-typescript/tsx/src/scanner.c" \
  "$src/tree-sitter-go/src/parser.c" \
  "$src/tree-sitter-java/src/parser.c" \
  "$src/tree-sitter-c/src/parser.c" \
  "$src/tree-sitter-cpp/src/parser.c" "$src/tree-sitter-cpp/src/scanner.c" \
  -o "$out"
printf '%s\n' "$want" >"$stamp"
