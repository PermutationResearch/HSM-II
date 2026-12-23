#!/usr/bin/env bash
# Build "Blood Terminal", Blood's own terminal with the Company OS panel in it.
# Usage: tools/term/build.sh [--test] [--install]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
source_repo=${BLOOD_SRC:-$HOME/hsm-stack/blood-src}
commit=2d107f137191b2c89b36998034017627a48fbf34
work=${HSM_TERM_WORK:-$here/build}
blood=$(command -v blood || echo "$HOME/.blood/bin/blood")
app="$work/Blood Terminal.app"
run_tests=no
install=no
for a in "$@"; do
  case $a in
    --test) run_tests=yes ;;
    --install) install=yes ;;
    *) echo "usage: build.sh [--test] [--install]" >&2; exit 2 ;;
  esac
done

if ! git -C "$source_repo" cat-file -e "$commit:apps/bterm" 2>/dev/null; then
  echo "Blood's source at $commit is not in $source_repo. Clone github.com/anomalyco/blood there, or set BLOOD_SRC." >&2
  exit 1
fi

# The sources are made anew each time; what Blood has compiled before stays.
mkdir -p "$work"
rm -rf "$work/term" "$work/desk"
mkdir "$work/term" "$work/desk"
git -C "$source_repo" archive "$commit" apps/bterm LICENSE | tar -x -C "$work/term"
mv "$work/term/apps/bterm"/* "$work/term/"
rm -r "$work/term/apps"
(cd "$work/term" && patch -s -p1 < "$here/desk.patch")
cp "$here/desk_tests.blood" "$here/status.blood" "$here/status_tests.blood" "$work/term/"
cp "$here"/../desk/*.blood "$work/desk/"
# In a workspace the version is said once, here.
grep -v '^ *toolchain:' "$here/../desk/package.blood" > "$work/desk/package.blood"
cp "$here/workspace.blood" "$work/workspace.blood"

cd "$work"
"$blood" pkg lock
if [ "$run_tests" = yes ]; then "$blood" test bterm; fi
# A failed build leaves the program of the last one, so that one goes first.
rm -f "$work/bterm"
"$blood" build bterm.main -o "$work/bterm"

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$work/bterm" "$app/Contents/MacOS/bterm"
cp "$here/Info.plist" "$app/Contents/Info.plist"
cp "$work/term/LICENSE" "$app/Contents/Resources/LICENSE"
codesign --force --sign - --identifier dev.hsm.blood-terminal "$app"
echo "Built $app"

if [ "$install" = yes ]; then
  mkdir -p "$HOME/Applications"
  rm -rf "$HOME/Applications/Blood Terminal.app"
  cp -R "$app" "$HOME/Applications/"
  echo "Installed in $HOME/Applications"
fi
