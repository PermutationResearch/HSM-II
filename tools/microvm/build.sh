#!/usr/bin/env bash
# Production builds use QEMU on x86-64 Linux and VZ on Apple Silicon.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.blood/bin:$PATH"
case "$(uname -s):$(uname -m)" in
  Linux:x86_64|Darwin:arm64) ;;
  *) echo 'build.sh requires x86-64 Linux or Apple Silicon' >&2; exit 1 ;;
esac
bash build-native.sh
# A failed build leaves the program of the last one, so that one goes first.
rm -f microvm
# BLOOD_DB puts the build cache elsewhere, for a disk that is short of room.
blood ${BLOOD_DB:+--db "$BLOOD_DB"} build microvm.main -o microvm
if [[ $(uname) == Darwin ]]; then
  codesign --force --sign - --entitlements entitlements.plist microvm
fi
