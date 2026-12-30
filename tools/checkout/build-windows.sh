#!/usr/bin/env bash
# The pinned compiler may lack a Windows target. Never ship a host executable
# under a Windows name, or replace a previous build after a failed cross-link.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cd "$here"
export BLOOD_TOOLCHAIN="${BLOOD_TOOLCHAIN:-0.0.23}"
# Explicit WSL bundle. A direct cross-build must still fail if unsupported.
if [[ ${1:-} == --wsl ]]; then
  if [[ $# != 2 || $(uname -sm) != "Linux x86_64" ]]; then
    echo "usage on Linux x86-64: build-windows.sh --wsl NEW_DIRECTORY" >&2
    exit 2
  fi
  dest=$2
  if [[ -e $dest || -L $dest ]]; then echo "destination already exists: $dest" >&2; exit 1; fi
  stage=$(mktemp -d "${dest}.build.XXXXXXXX")
  trap 'rm -f "$stage/checkout-linux" "$stage/checkout.exe"; rmdir "$stage"' EXIT
  blood build checkout.main -o "$stage/checkout-linux"
  file -b "$stage/checkout-linux" | grep -Eq 'ELF 64-bit.*x86-64'
  CGO_ENABLED=0 GOOS=windows GOARCH=amd64 go build -trimpath -o "$stage/checkout.exe" windows/launcher.go
  file -b "$stage/checkout.exe" | grep -Eq 'PE32\+.*x86-64'
  mv -T "$stage" "$dest"
  trap - EXIT
  echo "wrote $dest/checkout.exe and $dest/checkout-linux (WSL required)"
  exit 0
fi
out=${1:-checkout.exe}
if ! command -v blood >/dev/null; then
  echo "blood is not on PATH" >&2
  exit 1
fi
tmp=$(mktemp -d)
trap 'rm -f "$tmp/checkout.exe"; rmdir "$tmp"' EXIT
echo "building $out with $(blood --version) for x86_64-pc-windows-msvc"
if blood build checkout.main -o "$tmp/checkout.exe" --target x86_64-pc-windows-msvc &&
  file -b "$tmp/checkout.exe" | grep -Eq 'PE32\+.*x86-64'; then
  mv "$tmp/checkout.exe" "$out"
  echo "wrote $out"
  exit 0
fi
echo "this Blood toolchain cannot emit a Windows executable here" >&2
exit 1
