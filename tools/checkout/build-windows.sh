#!/usr/bin/env bash
# Build checkout.exe for Windows x86-64 with the pinned Blood toolchain.
# Blood 0.0.19 publishes no Windows compiler archive; this script still records
# the target and fails honestly when the installed compiler cannot emit PE.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cd "$here"
export BLOOD_TOOLCHAIN="${BLOOD_TOOLCHAIN:-0.0.19}"
out=${1:-checkout.exe}
if ! command -v blood >/dev/null; then
  echo "blood is not on PATH" >&2
  exit 1
fi
echo "building $out with $(blood --version) for x86_64-pc-windows-gnu"
if blood build -o "$out" --target x86_64-pc-windows-gnu; then
  test -f "$out"
  echo "wrote $out"
  exit 0
fi
echo "this Blood toolchain cannot emit a Windows executable here" >&2
exit 1
