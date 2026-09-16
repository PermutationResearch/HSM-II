#!/bin/bash
set -euo pipefail
service_dir="$(cd "$(dirname "$0")" && pwd)"
test_dir="$(mktemp -d "${TMPDIR:-/tmp}/desktop-control-tests.XXXXXX")"
trap 'rm -rf "$test_dir"' EXIT
xcrun swiftc -parse-as-library -module-cache-path "${TMPDIR:-/tmp}/company-os-desktop-control-module-cache" \
  "$service_dir/Sources/Protocol.swift" "$service_dir/Tests/ProtocolTests.swift" -o "$test_dir/protocol-tests"
"$test_dir/protocol-tests"
helper="${1:-$service_dir/build/company-os-desktop-control}"
python3 "$service_dir/Tests/helper_tests.py" "$helper"
