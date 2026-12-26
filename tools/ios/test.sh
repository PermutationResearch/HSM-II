#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build
cat Sources/Keep.swift Sources/Screen.swift Tests/Fixture.swift > build/Fixture.swift
fixture() {
    xcrun --sdk macosx swift -swift-version 6 -module-cache-path "$PWD/build/modules" build/Fixture.swift "$@"
}
if [[ -z "${KEEP_BIN:-}" ]]; then
    fixture
    exit 0
fi
export HSM_KEEP_DIR
HSM_KEEP_DIR=$(mktemp -d /private/tmp/ios-keep.XXXXXX)
server=
cleanup() {
    if [[ -n "${server:-}" ]]; then
        kill "$server" 2>/dev/null || true
        wait "$server" 2>/dev/null || true
    fi
    "$KEEP_BIN" end ios >/dev/null 2>&1 || true
    rm -rf "$HSM_KEEP_DIR"
}
trap cleanup EXIT
mkdir "$HSM_KEEP_DIR/clips"
printf '%s\n' '{"version":2}' '[0,"o","Clip fixture"]' > "$HSM_KEEP_DIR/clips/demo.cast"
"$KEEP_BIN" start ios -- /bin/sh -c 'IFS= read -r line; printf "confirmed %s\n" "$line"; cat'
mkfifo "$HSM_KEEP_DIR/link"
"$KEEP_BIN" serve --listen 127.0.0.1:0 > "$HSM_KEEP_DIR/link" &
server=$!
fixture --live < "$HSM_KEEP_DIR/link"
