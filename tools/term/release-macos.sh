#!/usr/bin/env bash
# Release a copy of the app made by build.sh. This command submits it to Apple.
set -euo pipefail

usage() {
  echo 'usage: release-macos.sh --identity "Developer ID Application: Name (TEAMID)" --keychain-profile PROFILE'
}

identity=
profile=
while [ "$#" -gt 0 ]; do
  case $1 in
    --help|-h) usage; exit 0 ;;
    --identity) identity=${2:-} ;;
    --keychain-profile) profile=${2:-} ;;
    *) usage >&2; exit 2 ;;
  esac
  if [ "$#" -lt 2 ]; then usage >&2; exit 2; fi
  shift 2
done
if [[ $identity != "Developer ID Application: "?* || -z $profile || $profile == -* ]]; then
  usage >&2
  exit 2
fi
if [ "$(uname -s)" != Darwin ]; then
  echo 'Release packaging requires macOS with Xcode.' >&2
  exit 1
fi

here=$(cd "$(dirname "$0")" && pwd)
work=${HSM_TERM_WORK:-$here/build}
case $work in /*) ;; *) work="$PWD/$work" ;; esac
source_app="$work/Blood Terminal.app"
for program in bterm keep look; do
  if [ ! -x "$source_app/Contents/MacOS/$program" ]; then
    echo "Missing $program in $source_app. Run tools/term/build.sh on macOS first." >&2
    exit 1
  fi
done

stage=$(mktemp -d "$work/.release.XXXXXX")
trap 'rm -rf "$stage"' EXIT
app="$stage/Blood Terminal.app"
ditto "$source_app" "$app"

# Sign the nested code first. Signing the outer bundle covers its main executable.
sign=(codesign --force --sign "$identity" --options runtime --timestamp)
for helper in keep look; do
  "${sign[@]}" --identifier "dev.hsm.$helper" "$app/Contents/MacOS/$helper"
done
"${sign[@]}" --identifier dev.hsm.blood-terminal "$app"
codesign --verify --deep --strict --verbose=2 "$app"

archive() {
  ditto -c -k --sequesterRsrc --keepParent "$app" "$1"
}
archive "$stage/submission.zip"
xcrun notarytool submit "$stage/submission.zip" --keychain-profile "$profile" \
  --wait --output-format plist > "$stage/result.plist"
status=$(plutil -extract status raw -o - "$stage/result.plist")
if [ "$status" != Accepted ]; then
  echo "Apple notarization status: $status. No release was produced." >&2
  exit 1
fi
xcrun stapler staple "$app"
xcrun stapler validate "$app"
codesign --verify --deep --strict --verbose=2 "$app"
spctl --assess --type execute --verbose=2 "$app"

# The ZIP sent to Apple predates the ticket. Package the stapled app anew.
archive "$stage/release.zip"
mv -f "$stage/release.zip" "$work/Blood Terminal.zip"
echo "Released $work/Blood Terminal.zip"
