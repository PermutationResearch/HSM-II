#!/usr/bin/env bash
# Builds these Blood programs and puts them in ~/.local/bin.
#   bash tools/install.sh               build and install
#   bash tools/install.sh --old-names   also answer to `br` and `bv`
#   bash tools/install.sh --undo        put the real `br`, `bv` and Rust `code-index` back
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bin=${INSTALL_DIR:-$HOME/.local/bin}
export PATH="$HOME/.blood/bin:$PATH"

if [ "${1:-}" = --undo ]; then
  for name in br bv code-index; do
    if [ -e "$bin/$name-original" ]; then mv -f "$bin/$name-original" "$bin/$name"; echo "$name is the real one again"; fi
  done
  exit
fi

put() { # Replaces a running program safely: rename, never overwrite.
  cp "$1" "$bin/.$2.new" && chmod 755 "$bin/.$2.new" && mv -f "$bin/.$2.new" "$bin/$2" && echo "installed $bin/$2"
}
keep() { # The first original only: a second install must not keep ours.
  if [ -e "$bin/$1" ] && [ ! -e "$bin/$1-original" ]; then cp -p "$bin/$1" "$bin/$1-original"; fi
}
mkdir -p "$bin"
keep code-index
# `agent` is already the name of Cursor's program.
for pair in code-index:code-index flywheel:flywheel checkout:checkout agent:code-agent desk:desk microvm:microvm; do
  dir=${pair%%:*}
  [ -d "$here/$dir" ] || continue
  if [ -x "$here/$dir/build.sh" ]; then
    (cd "$here/$dir" && ./build.sh)
  else
    if [ -x "$here/$dir/build-native.sh" ]; then (cd "$here/$dir" && ./build-native.sh); fi
    (cd "$here/$dir" && blood build -o "$dir")
  fi
  put "$here/$dir/$dir" "${pair##*:}"
done

# So that the window also opens from the Finder and Spotlight.
app=${APP_DIR:-$HOME/Applications}/Desk.app/Contents
mkdir -p "$app/MacOS"
cat >"$app/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Desk</string>
  <key>CFBundleIdentifier</key><string>local.hsm.desk</string>
  <key>CFBundleExecutable</key><string>desk</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
cp "$bin/desk" "$app/MacOS/.new" && mv -f "$app/MacOS/.new" "$app/MacOS/desk"
echo "installed ${app%/Contents}"

if [ "${1:-}" = --old-names ]; then
  keep br
  keep bv
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  printf '#!/bin/sh\nexec "%s/flywheel" "$@"\n' "$bin" >"$tmp/br"
  cat >"$tmp/bv" <<BV
#!/bin/sh
# These reports were not carried over; the real bv only reads the ledger.
for word in "\$@"; do
  case "\${word#-}" in
    -robot-suggest|robot-suggest|-robot-label-flow|robot-label-flow|-robot-orphans|robot-orphans|-robot-forecast|robot-forecast|-robot-sprint-list|robot-sprint-list|-robot-metrics|robot-metrics|-robot-docs|robot-docs|-robot-schema|robot-schema|-robot-recipes|robot-recipes|-export-graph|export-graph)
      exec "$bin/bv-original" "\$@" ;;
  esac
done
exec "$bin/flywheel" "\$@"
BV
  put "$tmp/br" br
  put "$tmp/bv" bv
fi
