#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build
if [[ -z "${KEEP_FIXTURE:-}" ]]; then
    cat Sources/Keep.swift Sources/Screen.swift Tests/Fixture.swift > build/Fixture.swift
fi
fixture() {
    if [[ -n "${KEEP_FIXTURE:-}" ]]; then
        "$KEEP_FIXTURE" "$@"
        return
    fi
    xcrun --sdk macosx swift -swift-version 6 -module-cache-path "$PWD/build/modules" build/Fixture.swift "$@"
}
if [[ -z "${KEEP_BIN:-}" ]]; then
    fixture
    exit 0
fi
export HSM_KEEP_DIR
HSM_KEEP_DIR=$(mktemp -d /tmp/ios-keep.XXXXXX)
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
"$KEEP_BIN" start ios -- /bin/sh -c 'printf "\033]7501;state=blocked\007"; read reply; echo decided-$reply; IFS= read -r line; printf "confirmed %s\n" "$line"; cat'
mkfifo "$HSM_KEEP_DIR/link"
"$KEEP_BIN" serve --pair --listen 127.0.0.1:0 --also 127.0.0.2 > "$HSM_KEEP_DIR/link" &
server=$!
fixture --live < "$HSM_KEEP_DIR/link"
