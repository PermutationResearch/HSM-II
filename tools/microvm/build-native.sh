#!/usr/bin/env bash
# Builds the guest program for Linux and puts it in native/guest.inc.
# With SOURCE.c and OUTPUT it builds that instead (the tests do).
# Needs a Rust toolchain with the aarch64-unknown-linux-musl target, for its
# musl library and linker; no Rust is compiled.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$here/native/guest.inc
# On Linux the tests run over the stand-in, and want only their probe.
if [[ $# -eq 2 && $(uname) == Linux ]]; then exec cc -static -O2 -w "$1" -o "$2"; fi
# The web page and the code interpreter, as arrays of bytes in the program.
page=$here/native/page.inc
for part in "$here"/page/page.* "$here"/template/*.py "$here"/template/*.sh "$here"/template/*.Dockerfile "$here"/template/mcp-gateway "$here"/template/mcp-gateway/* "$here"/template/mcp-gateway/mcp_gateway/*.py "$0"; do
  if [[ ! $page -nt $part ]]; then
    # The sources of the template mcp-gateway, packed, as text.
    packed=$(mktemp -d)
    tar -czf - --exclude=__pycache__ -C "$here/template" mcp-gateway | base64 >"$packed/mcp_gateway_b64"
    { (cd "$packed" && xxd -i mcp_gateway_b64) && (cd "$here/page" && xxd -i page.html && xxd -i page.js && xxd -i page.css) && (cd "$here/template" && xxd -i code-interpreter.Dockerfile && xxd -i tls.py && xxd -i uefi.sh && xxd -i desktop.Dockerfile && xxd -i cuda.Dockerfile && xxd -i gpu-check.py); } >"$page.new"
    rm -r "$packed"
    mv "$page.new" "$page"
    break
  fi
done
if [[ $# -eq 0 && -f $out && $out -nt $here/native/guest.c && $out -nt $here/native/zstd.h && $out -nt $0 ]]; then exit 0; fi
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
