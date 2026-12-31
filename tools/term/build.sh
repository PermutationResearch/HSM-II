#!/usr/bin/env bash
# Build Blood Terminal for Linux or macOS, including the Company OS panel.
# Usage: tools/term/build.sh [--test] [--roam] [--install] | --prepare
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
source_repo=${BLOOD_SRC:-$HOME/hsm-stack/blood-src}
commit=f3fc22cb0beab5bef698feaf274a7d472deb61af
work=${HSM_TERM_WORK:-$here/build}
bin=${INSTALL_DIR:-$HOME/.local/bin}
case $work in /*) ;; *) work="$PWD/$work" ;; esac
case $bin in /*) ;; *) bin="$PWD/$bin" ;; esac
blood=$(command -v blood || echo "$HOME/.blood/bin/blood")
app="$work/Blood Terminal.app"
prepare=no
run_tests=no
roam=no
install=no
for a in "$@"; do
  case $a in
    --prepare) prepare=yes ;;
    --test) run_tests=yes ;;
    --install) install=yes ;;
    --roam) roam=yes ;;
    *) echo "usage: build.sh [--test] [--roam] [--install] | --prepare" >&2; exit 2 ;;
  esac
done

if [[ $install == yes && $(uname -s) == Darwin ]]; then
  existing="$HOME/Applications/Blood Terminal.app/Contents/MacOS/roam-node"
  if [[ -x $existing ]]; then
    roam=yes
    export BLOOD_ROAM_NODE="${BLOOD_ROAM_NODE:-$existing}"
  fi
fi

if [ "$prepare" = yes ] && [ "$#" -ne 1 ]; then
  echo "--prepare only assembles the pinned workspace" >&2
  exit 2
fi

if [ "$roam" = yes ] && [ "$(uname -s)" != Darwin ]; then
  echo "--roam bundles the macOS client. For standalone Look see tools/roam/README.md." >&2
  exit 2
fi

if ! git -C "$source_repo" cat-file -e "$commit:apps/bterm" 2>/dev/null; then
  echo "Blood's source at $commit is not in $source_repo. Clone github.com/anomalyco/blood there, or set BLOOD_SRC." >&2
  exit 1
fi

# An offline build must use the same tagged repository for the app sources
# and .Blood packages. Let Blood verify and record its own provenance.
if [ "${BLOOD_OFFLINE:-0}" = 1 ] && [ -z "${BLOOD_PKG_OFFICIAL_REPO:-}" ]; then
  if [ "$(git -C "$source_repo" rev-parse --verify 'refs/tags/v0.0.23^{commit}' 2>/dev/null || true)" != "$commit" ]; then
    echo "Offline build needs BLOOD_SRC pointing to a local repository with v0.0.23 at $commit." >&2
    exit 1
  fi
  BLOOD_PKG_OFFICIAL_REPO="file://$(cd "$source_repo" && pwd -P)"
  export BLOOD_PKG_OFFICIAL_REPO
fi

# The sources are made anew each time; what Blood has compiled before stays.
mkdir -p "$work"
for p in term desk keep look web widget vt; do rm -rf "${work:?}/$p"; mkdir "$work/$p"; done
git -C "$source_repo" archive "$commit" apps/bterm LICENSE | tar -x -C "$work/term"
mv "$work/term/apps/bterm"/* "$work/term/"
rm -r "$work/term/apps"
(cd "$work/term" && patch -s -F0 -p1 < "$here/desk.patch")
# `look` colors text with Blood's regular expressions, without that package's tests.
rm -rf "${work:?}/regex"
git -C "$source_repo" archive "$commit" pkg/regex | tar -x -C "$work"
mv "$work/pkg/regex" "$work/regex"
rmdir "$work/pkg"
rm "$work"/regex/*_tests.blood
printf 'Package {\n    name: "regex"\n    version: "0.1.0"\n    caps: []\n}\n' >"$work/regex/package.blood"
# The terminal widget is built from its source too, with our changes (folding),
# in place of the one that comes with Blood.
git -C "$source_repo" archive "$commit" pkg/ui/terminal | tar -x -C "$work"
mv "$work"/pkg/ui/terminal/*.blood "$work"/pkg/ui/terminal/*.c "$work/widget/"
rm -r "$work/pkg"
rm "$work"/widget/*_tests.blood "$work/widget/package.blood"
if [ -s "$here/widget.patch" ]; then (cd "$work/widget" && patch -s -F0 -p1 < "$here/widget.patch"); fi
cp "$here/widget.package" "$work/widget/package.blood"
# The terminal emulator too (vt.patch: an erased screen keeps no prompt marks).
# It stands in for the one that comes with Blood, under the same name.
git -C "$source_repo" archive "$commit" pkg/vt | tar -x -C "$work"
rm "$work"/pkg/vt/*_tests.blood "$work/pkg/vt/package.blood"
cp -R "$work/pkg/vt/." "$work/vt/"
rm -r "$work/pkg"
(cd "$work/vt" && patch -s -F0 -p1 < "$here/vt.patch")
cp "$here/vt.package" "$work/vt/package.blood"
cp "$here"/*_tests.blood "$here"/bt_*.blood "$work/term/"
# Blood keeps the names under `ui.` for its own, so the copy is `tview`.
for f in "$work"/widget/*.blood "$work"/term/*.blood; do sed 's/ui\.terminal/tview/g' "$f" >"$f.new" && mv "$f.new" "$f"; done
cp "$here"/web/web.{blood,m} "$here/web/drop.m" "$here/web/web_none.c" "$here/web/package.blood" "$work/web/"
for p in desk keep look; do
  cp "$here/../$p"/*.blood "$work/$p/"
  # In a workspace the version is said once, here.
  grep -v '^ *toolchain:' "$here/../$p/package.blood" > "$work/$p/package.blood"
done
cp "$here/workspace.blood" "$work/workspace.blood"
for p in term keep widget; do
  sed 's/Dep { name: "vt", source: .Blood,/Dep { name: "vt",/' "$work/$p/package.blood" >"$work/$p/package.new" && mv "$work/$p/package.new" "$work/$p/package.blood"
done

# Build the Linux GPU host from the same tag when wgpu-native is installed.
# The distributed host emits inline assembly that the 0.0.23 compiler rejects.
if [ "$(uname -s)" = Linux ] && [ -f /usr/local/include/webgpu/wgpu.h ]; then
  rm -rf "${work:?}/ui"
  git -C "$source_repo" archive "$commit" ':(glob)pkg/ui/*.blood' ':(glob)pkg/ui/*.h' \
    pkg/ui/{field,gpu,host,inspect,ios,kit,motion,routing,session,slab,text,window,linux} \
    ':(glob)pkg/ui/mac/*.h' | tar -x -C "$work"
  mv "$work/pkg/ui" "$work/ui"
  rmdir "$work/pkg"
  find "$work/ui" -name '*_tests.blood' -delete
  (cd "$work" && python3 "$here/linux-ui.py")
fi
cd "$work"
"$blood" pkg lock
if [ "$prepare" = yes ]; then exit 0; fi
if [ "$run_tests" = yes ]; then "$blood" test bterm; "$blood" test keep; "$blood" test look; fi
# A failed build leaves the program of the last one, so that one goes first.
rm -f "$work/bterm" "$work/keep/keep" "$work/look/look"
"$blood" build bterm.main -o "$work/bterm"
"$blood" build keep.main -o "$work/keep/keep"
"$blood" build look.main -o "$work/look/look"

if [ "$(uname -s)" = Linux ]; then
  # The terminal looks up both helpers next to its own executable.
  if [ "$install" = no ]; then bin="$work/app"; fi
  mkdir -p "$bin"
  for program in keep/keep look/look bterm; do
    name=${program##*/}
    # Rename a complete file so upgrades leave running shells alone.
    tmp=$(mktemp "$bin/.$name.XXXXXX")
    install -m 755 "$program" "$tmp"
    mv -fT "$tmp" "$bin/$name"
  done
  echo "Built Blood Terminal in $bin"
  exit 0
fi

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$work/bterm" "$app/Contents/MacOS/bterm"
cp "$work/keep/keep" "$app/Contents/MacOS/keep"
cp "$work/look/look" "$app/Contents/MacOS/look"
cp "$here/Info.plist" "$app/Contents/Info.plist"
cp "$work/term/LICENSE" "$app/Contents/Resources/LICENSE"
if [ "$roam" = yes ]; then
  bash "$here/../roam/bundle-app.sh" "$app"
fi
codesign --force --sign - --identifier dev.hsm.keep "$app/Contents/MacOS/keep"
codesign --force --sign - --identifier dev.hsm.look "$app/Contents/MacOS/look"
codesign --force --sign - --identifier dev.hsm.blood-terminal "$app"
codesign --verify --deep --strict "$app"
echo "Built $app"

if [ "$install" = yes ]; then
  mkdir -p "$HOME/Applications"
  target="$HOME/Applications/Blood Terminal.app"
  backups="$HOME/Library/Application Support/Blood Terminal/Backups"
  mkdir -p "$backups"
  slot=$(mktemp -d "$backups/update.XXXXXXXX")
  ditto "$app" "$slot/Blood Terminal.app"
  codesign --verify --deep --strict "$slot/Blood Terminal.app"
  if [[ -e $target ]]; then mv "$target" "$slot/Blood Terminal.previous"; fi
  if ! mv "$slot/Blood Terminal.app" "$target"; then
    if [[ -d "$slot/Blood Terminal.previous" ]]; then mv "$slot/Blood Terminal.previous" "$target"; fi
    exit 1
  fi
  # macOS checks a new program before its first run, at times for more than ten
  # seconds. Better now than when the window asks keep what still runs.
  "$HOME/Applications/Blood Terminal.app/Contents/MacOS/keep" list >/dev/null
  "$HOME/Applications/Blood Terminal.app/Contents/MacOS/bterm" --help >/dev/null
  if [[ "$roam" = yes && -f "$HOME/.local/bin/blood-agent" ]] &&
     grep -qF '/omp-blood-privacy/launch blood-agent' "$HOME/.local/bin/blood-agent"; then
    bash "$here/../roam/install-command.sh" "$slot"
  fi
  echo "Installed in $HOME/Applications"
fi
