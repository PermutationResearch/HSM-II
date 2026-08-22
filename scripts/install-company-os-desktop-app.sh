#!/usr/bin/env bash
set -euo pipefail

readonly HSM_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
readonly DESKTOP_ROOT="$HSM_ROOT/external/company-os-desktop"
readonly SOURCE_BINARY="${COMPANY_OS_DESKTOP_BINARY:-$HSM_ROOT/target/debug/company-os-desktop}"
readonly USER_APPLICATIONS="${COMPANY_OS_USER_APPLICATIONS:-${HOME:?HOME is required}/Applications}"
readonly INSTALLED_APP="$USER_APPLICATIONS/Company OS.app"
readonly VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)"/\1/p' "$DESKTOP_ROOT/Cargo.toml" | head -1)"

[[ -x "$SOURCE_BINARY" ]] || {
  echo "Company OS desktop binary is missing: $SOURCE_BINARY" >&2
  echo 'Build it with: cargo build -p company-os-desktop' >&2
  exit 1
}
[[ -n "$VERSION" ]] || {
  echo 'Could not determine the Company OS desktop version' >&2
  exit 1
}
[[ ! -e "$INSTALLED_APP" ]] || {
  echo "Refusing to overwrite the existing app: $INSTALLED_APP" >&2
  exit 2
}

bundle_tmp="$(mktemp -d "${TMPDIR:-/tmp}/company-os-app.XXXXXX")"
trap 'rm -rf -- "$bundle_tmp"' EXIT
bundle="$bundle_tmp/Company OS.app"
iconset="$bundle_tmp/company-os.iconset"

mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources" "$iconset"
install -m 755 "$SOURCE_BINARY" "$bundle/Contents/MacOS/company-os-desktop"
printf '%s\n' "$HSM_ROOT" >"$bundle/Contents/Resources/hsmii-home"
cp "$DESKTOP_ROOT/dist/macos/Info.plist" "$bundle/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$bundle/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$VERSION" "$bundle/Contents/Info.plist"

for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$DESKTOP_ROOT/dist/macos/icon-1024.png" \
    --out "$iconset/icon_${size}x${size}.png" >/dev/null
  retina=$((size * 2))
  sips -z "$retina" "$retina" "$DESKTOP_ROOT/dist/macos/icon-1024.png" \
    --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$bundle/Contents/Resources/company-os.icns"
codesign --deep --force --sign - "$bundle"

mkdir -p "$USER_APPLICATIONS"
ditto "$bundle" "$INSTALLED_APP"

echo "Installed clickable Company OS app: $INSTALLED_APP"
