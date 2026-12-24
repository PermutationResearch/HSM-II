#!/usr/bin/env bash
# Builds ./microvm and signs it: macOS starts machines only for a program that
# carries the virtualization entitlement. The signature is a local one.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.blood/bin:$PATH"
./build-native.sh
# A failed build leaves the program of the last one, so that one goes first.
rm -f microvm
blood build -o microvm
codesign --force --sign - --entitlements entitlements.plist microvm
