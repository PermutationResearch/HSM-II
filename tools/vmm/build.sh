#!/usr/bin/env bash
# Builds ./vmm and signs it: macOS lets only a program with the hypervisor
# entitlement make machines. The signature is a local one.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.blood/bin:$PATH"
rm -f vmm
blood ${BLOOD_DB:+--db "$BLOOD_DB"} build -o vmm
codesign --force --sign - --entitlements entitlements.plist vmm
