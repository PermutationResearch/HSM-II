#!/bin/bash
# Package already built Blood programs in a new, locally signed chat bundle.
set -euo pipefail
if [ "$#" != 5 ]; then
    echo "usage: build-chat.sh BASE.app BTERM KEEP LOOK DEST.app" >&2
    exit 2
fi
here=$(cd "$(dirname "$0")" && pwd)
input=$1
dest=$5
test -f "$input/Contents/Info.plist"
test ! -e "$dest" && test ! -L "$dest" || exit 1
bin="$dest/Contents/MacOS"
resources="$dest/Contents/Resources"
plist="$dest/Contents/Info.plist"
mkdir "$dest"
mkdir -p "$bin" "$resources/bterm-fonts"
cp "$input/Contents/Info.plist" "$plist"
id=$(plutil -extract CFBundleIdentifier raw "$plist")
plutil -replace CFBundleExecutable -string BloodChat "$plist"
plutil -replace CFBundleName -string 'Blood Chat' "$plist"
plutil -replace CFBundleDisplayName -string 'Blood Chat' "$plist"
cp "$input/Contents/Resources/LICENSE" "$resources/"
cp "$here/../TERN-MOTION-LICENSE.txt" "$resources/"
cp "$here"/../fonts/Geist-*.ttf "$here/../fonts/LICENSE.txt" "$resources/bterm-fonts/"
cp "$here/../../agent/managed-mac/blood-omp.yml" "$resources/"
install -m 755 "$2" "$bin/bterm"
install -m 755 "$3" "$bin/keep"
install -m 755 "$4" "$bin/look"
clang -std=c17 -O2 -Wall -Wextra -Werror "$here/chat_main.c" -o "$bin/BloodChat"
clang -std=c17 -O2 -Wall -Wextra -Werror "$here/../native/tab_limits.c" -o "$bin/bterm-limits"
live=${BLOOD_LIVE_BIN:-"$here/../native/live/bin"}
licenses=$live
if [[ -z ${BLOOD_LIVE_BIN:-} && ! -x "$live/blood-lua" ]]; then
    live="$input/Contents/MacOS"
    licenses="$input/Contents/Resources/live"
fi
if [[ ! -x "$live/blood-lua" ]]; then
    echo "Build the live helpers first. See tools/term/native/live/README.md." >&2
    exit 1
fi
mkdir -p "$resources/live"
cp "$here/../native/live/"{bridge.py,panels.py,window_data.py,canvas.py,window.luau,schedule.py,check.luau,reminder.swift} "$resources/live/"
cp "$licenses/"{Luau-LICENSE.txt,Lua-LICENSE.txt} "$resources/live/"
for helper in luau blood-render blood-lua; do
    install -m 755 "$live/$helper" "$bin/$helper"
done
clang -fobjc-arc -Wno-deprecated-declarations -framework AppKit "$here/../native/live/dialog.m" -o "$bin/blood-dialog"
for helper in blood-dialog bterm keep look bterm-limits luau blood-render blood-lua; do
    codesign --force --sign - --identifier "dev.hsm.$helper" "$bin/$helper"
done
codesign --force --sign - --identifier "$id" "$dest"
codesign --verify --deep --strict "$dest"
