#!/usr/bin/env bash
# Build the same QuickJS snapshot ABI on both sides of a restart.
set -euo pipefail
cd "$(dirname "$0")"
rev=6a051e88d97c0c9fdeb8c204b97d14d641ccf557
sha=21cf16cdf62abe1ef43fde7b68795d0cd6548d34308bff4af3b24628c57284ea
if [[ $(uname) == Darwin ]]; then export MACOSX_DEPLOYMENT_TARGET=15.0; fi
stamp=$({ uname -sm; cat build-native.sh native/host.c native/LICENSE; } | shasum -a 256)
if [[ -s native/libdurable.a && -f native/stamp && $(<native/stamp) == "$stamp" ]]; then exit 0; fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
archive=${DQUICKTS_ARCHIVE:-$work/source.tar.gz}
if [[ -z ${DQUICKTS_ARCHIVE:-} ]]; then
  curl --proto '=https' -fsSL "https://codeload.github.com/stencil-hq/dquickts/tar.gz/$rev" -o "$archive"
fi
printf '%s  %s\n' "$sha" "$archive" | shasum -a 256 -c -
tar -xzf "$archive" -C "$work"
src="$work/dquickts-$rev"
cmp "$src/LICENSE" native/LICENSE
make -C "$src" -j4 CONFIG_TEMPORAL_INTL= libquickjs.a
cc -std=c11 -Wall -Wextra -Werror -O2 -isystem "$src" -c native/host.c -o "$work/host.o"
ar rcs "$src/libquickjs.a" "$work/host.o"
mv "$src/libquickjs.a" native/libdurable.a
echo "$stamp" > native/stamp
