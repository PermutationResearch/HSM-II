#!/bin/bash
set -euo pipefail
service_dir="$(cd "$(dirname "$0")" && pwd)"
output="${1:-$service_dir/build/company-os-desktop-control}"
mkdir -p "$(dirname "$output")"
xcrun swiftc -parse-as-library -O -target "$(uname -m)-apple-macosx14.0" \
  -module-cache-path "${TMPDIR:-/tmp}/company-os-desktop-control-module-cache" \
  "$service_dir/Sources/Protocol.swift" "$service_dir/Sources/Native.swift" "$service_dir/Sources/Main.swift" \
  -framework AppKit -framework ApplicationServices -framework ScreenCaptureKit -o "$output"
printf '%s\n' "$output"
