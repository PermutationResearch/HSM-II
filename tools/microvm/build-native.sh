#!/usr/bin/env bash
# Builds the guest program for Linux and puts it in native/guest.inc.
# With SOURCE.c and OUTPUT it builds that instead (the tests do).
# Needs a Rust toolchain with the aarch64-unknown-linux-musl target, for its
# musl library and linker; no Rust is compiled.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$here/native/guest.inc
# The web page and the code interpreter, as arrays of bytes in the program.
page=$here/native/page.inc
for part in "$here"/page/page.* "$here"/template/*.py "$0"; do
  if [[ ! $page -nt $part ]]; then
    { (cd "$here/page" && xxd -i page.html && xxd -i page.js && xxd -i page.css) && (cd "$here/template" && xxd -i interpreter.py && xxd -i tls.py); } >"$page.new"
    mv "$page.new" "$page"
    break
  fi
done
if [[ $# -eq 0 && -f $out && $out -nt $here/native/guest.c && $out -nt $0 ]]; then exit 0; fi
for libs in "${RUSTUP_HOME:-$HOME/.rustup}"/toolchains/*/lib/rustlib; do
  musl=$libs/aarch64-unknown-linux-musl/lib/self-contained
  linker=$libs/aarch64-apple-darwin/bin/gcc-ld/ld.lld
  [[ -f $musl/libc.a && -x $linker ]] && break
  musl=
done
[[ -n ${musl:-} ]] || { echo 'needs: rustup target add aarch64-unknown-linux-musl' >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
linux() { # SOURCE PROGRAM: a static Linux program
  clang --target=aarch64-linux-musl -O2 -Wall -Wno-incompatible-library-redeclaration -ffreestanding -fno-stack-protector -c "$1" -o "$work/one.o"
  # The linker looks for its LLVM library beside the toolchain.
  DYLD_FALLBACK_LIBRARY_PATH=$libs/.. "$linker" -static --gc-sections -s -o "$2" "$musl/crt1.o" "$musl/crti.o" "$work/one.o" "$musl/libc.a" "$musl/crtn.o"
}
if [[ $# -eq 2 ]]; then linux "$1" "$2"; exit; fi
linux "$here/native/guest.c" "$work/guest"
(cd "$work" && xxd -i guest) >"$work/guest.inc"
mv "$work/guest.inc" "$out"
