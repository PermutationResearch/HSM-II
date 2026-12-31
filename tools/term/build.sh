#!/usr/bin/env bash
# Build Blood Terminal for Linux or macOS, including the Company OS panel.
# Usage: tools/term/build.sh [--test] [--install] | --prepare
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
source_repo=${BLOOD_SRC:-$HOME/hsm-stack/blood-src}
commit=5e39bf1df33b6f948a10ad29dc8060682bf0233d
# These patches are a fork of the 0.0.23 app, terminal widget and emulator.
# Keep the fork base independent of the compiler and its library sources.
fork_commit=f3fc22cb0beab5bef698feaf274a7d472deb61af
fork_repo=${BLOOD_TERM_FORK_SRC:-$source_repo}
work=${HSM_TERM_WORK:-$here/build}
bin=${INSTALL_DIR:-$HOME/.local/bin}
case $work in /*) ;; *) work="$PWD/$work" ;; esac
case $bin in /*) ;; *) bin="$PWD/$bin" ;; esac
blood=$(command -v blood || echo "$HOME/.blood/bin/blood")
app="$work/Blood Terminal.app"
prepare=no
run_tests=no
install=no
for a in "$@"; do
  case $a in
    --prepare) prepare=yes ;;
    --test) run_tests=yes ;;
    --install) install=yes ;;
    *) echo "usage: build.sh [--test] [--install] | --prepare" >&2; exit 2 ;;
  esac
done

if [ "$prepare" = yes ] && [ "$#" -ne 1 ]; then
  echo "--prepare only assembles the pinned workspace" >&2
  exit 2
fi

if ! git -C "$source_repo" cat-file -e "$commit:pkg/regex" 2>/dev/null; then
  echo "Blood's source at $commit is not in $source_repo. Clone github.com/anomalyco/blood there, or set BLOOD_SRC." >&2
  exit 1
fi

if ! git -C "$fork_repo" cat-file -e "$fork_commit:apps/bterm" 2>/dev/null; then
  echo "Blood Terminal patches need $fork_commit. Fetch v0.0.23 in $fork_repo or set BLOOD_TERM_FORK_SRC to a clone with that commit." >&2
  exit 1
fi

# The sources are made anew each time; what Blood has compiled before stays.
mkdir -p "$work"
for p in term desk keep look web widget vt; do rm -rf "${work:?}/$p"; mkdir "$work/$p"; done
git -C "$fork_repo" archive "$fork_commit" apps/bterm LICENSE | tar -x -C "$work/term"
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
git -C "$fork_repo" archive "$fork_commit" pkg/ui/terminal | tar -x -C "$work"
mv "$work"/pkg/ui/terminal/*.blood "$work"/pkg/ui/terminal/*.c "$work/widget/"
rm -r "$work/pkg"
rm "$work"/widget/*_tests.blood "$work/widget/package.blood"
if [ -s "$here/widget.patch" ]; then (cd "$work/widget" && patch -s -F0 -p1 < "$here/widget.patch"); fi
cp "$here/widget.package" "$work/widget/package.blood"
# The terminal emulator too (vt.patch: an erased screen keeps no prompt marks).
# It stands in for the one that comes with Blood, under the same name.
git -C "$fork_repo" archive "$fork_commit" pkg/vt | tar -x -C "$work"
rm "$work"/pkg/vt/*_tests.blood "$work/pkg/vt/package.blood"
cp -R "$work/pkg/vt/." "$work/vt/"
rm -r "$work/pkg"
(cd "$work/vt" && patch -s -F0 -p1 < "$here/vt.patch")
cp "$here/vt.package" "$work/vt/package.blood"
cp "$here"/*_tests.blood "$here"/bt_*.blood "$work/term/"
# Blood reserves ui.*. Our widget is tview. In 0.0.26 motion is a separate package.
for f in "$work"/widget/*.blood "$work"/term/*.blood; do sed -e 's/ui\.terminal/tview/g' -e 's/ui\.motion\./motion./g' "$f" >"$f.new" && mv "$f.new" "$f"; done
cp "$here"/web/web.{blood,m} "$here/web/drop.m" "$here/web/limits_menu.h" "$here/web/pane_menu.h" "$here/web/pane_icons.h" "$here/web/limits_bridge.h" "$here/web/web_none.c" "$here/web/package.blood" "$work/web/"
for p in desk keep look; do
  cp "$here/../$p"/*.blood "$work/$p/"
  # In a workspace the version is said once, here.
  grep -v '^ *toolchain:' "$here/../$p/package.blood" > "$work/$p/package.blood"
done
# Only the bundled keeper uses our TSP-enabled vt. Standalone keep uses upstream vt.
cp "$here/session/omp_session.blood" "$work/vt/"
(cd "$work/keep" && patch -s -F0 -p1 < "$here/session/keep.patch")
cp "$here/workspace.blood" "$work/workspace.blood"
for p in term keep widget; do
  sed 's/Dep { name: "vt", source: .Blood,/Dep { name: "vt",/' "$work/$p/package.blood" >"$work/$p/package.new" && mv "$work/$p/package.new" "$work/$p/package.blood"
done

# Build the Linux GPU host from the same tag when wgpu-native is installed.
# The distributed host emits inline assembly that the 0.0.26 compiler rejects.
if [ "$(uname -s)" = Linux ] && [ -f /usr/local/include/webgpu/wgpu.h ]; then
  rm -rf "${work:?}/ui"
  git -C "$source_repo" archive "$commit" ':(glob)pkg/ui/*.blood' ':(glob)pkg/ui/*.h' \
    pkg/ui/{field,gpu,host,inspect,ios,kit,motion,rev,routing,session,slab,text,window,linux} \
    ':(glob)pkg/ui/mac/*.h' | tar -x -C "$work"
  mv "$work/pkg/ui" "$work/ui"
  rmdir "$work/pkg"
  find "$work/ui" -name '*_tests.blood' -delete
  (cd "$work" && python3 "$here/linux-ui.py")
fi
cd "$work"
"$blood" pkg lock
if [ "$prepare" = yes ]; then exit 0; fi
install_omp_fonts() {
  mkdir -p "$1/bterm-fonts"
  cp "$here/TERN-MOTION-LICENSE.txt" "$1/"
  cp "$here"/fonts/Geist-*.ttf "$here/fonts/LICENSE.txt" "$1/bterm-fonts/"
}
install_omp_fonts "$work"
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
  install_omp_fonts "$bin"
  echo "Built Blood Terminal in $bin"
  exit 0
fi

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
clang -std=c17 -O2 -Wall -Wextra -Werror "$here/native/tab_limits.c" -o "$app/Contents/MacOS/bterm-limits"
codesign --force --sign - --identifier dev.hsm.bterm.limits "$app/Contents/MacOS/bterm-limits"
cp "$work/bterm" "$app/Contents/MacOS/bterm"
cp "$work/keep/keep" "$app/Contents/MacOS/keep"
cp "$work/look/look" "$app/Contents/MacOS/look"
cp "$here/Info.plist" "$app/Contents/Info.plist"
cp "$work/term/LICENSE" "$app/Contents/Resources/LICENSE"
install_omp_fonts "$app/Contents/Resources"
codesign --force --sign - --identifier dev.hsm.keep "$app/Contents/MacOS/keep"
codesign --force --sign - --identifier dev.hsm.look "$app/Contents/MacOS/look"
codesign --force --sign - --identifier dev.hsm.blood-terminal "$app"
echo "Built $app"

if [ "$install" = yes ]; then
  mkdir -p "$HOME/Applications"
  rm -rf "$HOME/Applications/Blood Terminal.app"
  cp -R "$app" "$HOME/Applications/"
  # macOS checks a new program before its first run, at times for more than ten
  # seconds. Better now than when the window asks keep what still runs.
  "$HOME/Applications/Blood Terminal.app/Contents/MacOS/keep" list >/dev/null
  "$HOME/Applications/Blood Terminal.app/Contents/MacOS/bterm" --help >/dev/null
  echo "Installed in $HOME/Applications"
fi
