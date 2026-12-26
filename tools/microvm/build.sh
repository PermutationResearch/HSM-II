#!/usr/bin/env bash
# Builds ./microvm and signs it: macOS starts machines only for a program that
# carries the virtualization entitlement. The signature is a local one.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.blood/bin:$PATH"
./build-native.sh
# A failed build leaves the program of the last one, so that one goes first.
rm -f microvm
# BLOOD_DB puts the build cache elsewhere, for a disk that is short of room.
blood ${BLOOD_DB:+--db "$BLOOD_DB"} build -o microvm
codesign --force --sign - --entitlements entitlements.plist microvm
