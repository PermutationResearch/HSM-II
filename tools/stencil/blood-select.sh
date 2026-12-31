#!/bin/sh
# Both targets are offline launchers. The new compiler refuses older
# checkout pins, so choose the existing seed before entering it.
set -eu
root="$HOME/.blood/toolchains"
pin=${BLOOD_TOOLCHAIN:-}
if [ -z "$pin" ]; then
    dir=$(pwd -P)
    manifest=
    while [ "$dir" != / ]; do
        if [ -f "$dir/workspace.blood" ]; then
            manifest="$dir/workspace.blood"
            break
        fi
        if [ -z "$manifest" ] && [ -f "$dir/package.blood" ]; then
            manifest="$dir/package.blood"
        fi
        dir=$(dirname "$dir")
    done
    if [ -n "$manifest" ] && /usr/bin/grep -Eq '(^|[{,])[[:space:]]*toolchain:[[:space:]]*"0\.0\.23"' "$manifest"; then
        pin=0.0.23
    fi
fi
case "$pin" in
    0.0.23) tool="$root/v0.0.23/blood" ;;
    *) tool="$root/v0.0.26/blood" ;;
esac
if ! /usr/bin/grep -Fq '/offline-build/offline ' "$tool"; then
    echo "Blood refused an unguarded launcher." >&2
    exit 126
fi
exec "$tool" "$@"
