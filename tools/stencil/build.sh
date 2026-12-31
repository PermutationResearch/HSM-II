#!/usr/bin/env bash
# Source-only offline tools. No package manager or PATH changes.
set -euo pipefail
: "${BLOOD_SRC:?Set BLOOD_SRC to the local Blood v0.0.23 mirror}"
BLOOD_SRC=$(cd "$BLOOD_SRC" && pwd)
rev=f3fc22cb0beab5bef698feaf274a7d472deb61af
[[ $(git -C "$BLOOD_SRC" rev-parse 'v0.0.23^{commit}') == "$rev" ]] || exit 2
root=$(cd "$(dirname "$0")" && pwd)
out="$root/../../.cache/stencil-tools"
mkdir -p "$out"
out=$(cd "$out" && pwd)
tmp=$(mktemp -d "$out/.build.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
tools=(bawk2 bbat bbench bcsv bdiff bdu bfd bfzf bgrep bhash bjq blood-loc blood-sd bmd bsed bsort bsqlite btoml bwc)
mkdir "$tmp/source"
git -C "$BLOOD_SRC" archive "$rev" LICENSE THIRD-PARTY-NOTICES.md UNICODE-LICENSE.txt pkg "${tools[@]/#/apps/}" | tar -x -C "$tmp/source"
cd "$tmp/source"
printf 'Workspace {\n    toolchain: "0.0.23"\n    members: ["pkg/**", "apps/*"]\n}\n' >workspace.blood
export BLOOD_CALLS=off BLOOD_OFFLINE=1 BLOOD_TOOLCHAIN_AUTO=0
mkdir bin
for tool in "${tools[@]}"; do
    entry=$(sed -n 's/^ *entry: "\([^"]*\)".*/\1/p' "apps/$tool/package.blood")
    blood build "$entry" -o "bin/$tool"
done
mkdir "$tmp/inspect"
cp "$root"/inspect/{package.blood,package.lock,main.blood} "$tmp/inspect/"
(
    cd "$tmp/inspect"
    mirror=$(git -C "$BLOOD_SRC" rev-parse --absolute-git-dir)
    export BLOOD_PKG_OFFICIAL_REPO="file://$mirror"
    blood test stencil
    blood build stencil.main -o "$tmp/source/bin/stencil"
)
tools+=(stencil)
cp LICENSE THIRD-PARTY-NOTICES.md UNICODE-LICENSE.txt bin/
(cd bin && shasum -a 256 "${tools[@]}" > SHA256SUMS)
mkdir -p "$out/bin"
for f in bin/*; do mv -f "$f" "$out/$f"; done
