#!/usr/bin/env bash
set -euo pipefail

readonly HSM_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
readonly DESKTOP_ROOT="$HSM_ROOT/external/company-os-desktop"
readonly SOURCE_BINARY="${COMPANY_OS_DESKTOP_BINARY:-$HSM_ROOT/target/debug/company-os-desktop}"
readonly SOURCE_CONSOLE_BINARY="${COMPANY_OS_CONSOLE_BINARY:-$HSM_ROOT/target/debug/hsm_console}"
readonly SOURCE_RTK_BINARY="${COMPANY_OS_RTK_BINARY:-}"
readonly SOURCE_RTK_LICENSE="${COMPANY_OS_RTK_LICENSE:-}"
readonly USER_APPLICATIONS="${COMPANY_OS_USER_APPLICATIONS:-${HOME:?HOME is required}/Applications}"
readonly INSTALLED_APP="$USER_APPLICATIONS/Company OS.app"
readonly RUNTIME_TARGET="${COMPANY_OS_RUNTIME_TARGET_DIR:-${HOME:?HOME is required}/.company-os-desktop/runtime-target}"
readonly VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)"/\1/p' "$DESKTOP_ROOT/Cargo.toml" | head -1)"

[[ -x "$SOURCE_BINARY" ]] || {
  echo "Company OS desktop binary is missing: $SOURCE_BINARY" >&2
  echo 'Build it with: cargo build -p company-os-desktop' >&2
  exit 1
}
[[ -x "$SOURCE_CONSOLE_BINARY" ]] || {
  echo "Company OS managed runtime is missing: $SOURCE_CONSOLE_BINARY" >&2
  echo 'Build it with: cargo build --bin hsm_console' >&2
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
runtime_stage=""
trap 'rm -rf -- "$bundle_tmp"; if [[ -n "${runtime_stage:-}" ]]; then rm -rf -- "$runtime_stage"; fi' EXIT
bundle="$bundle_tmp/Company OS.app"
iconset="$bundle_tmp/company-os.iconset"

mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources" "$iconset"
install -m 755 "$SOURCE_BINARY" "$bundle/Contents/MacOS/company-os-desktop"
printf '%s\n' "$HSM_ROOT" >"$bundle/Contents/Resources/hsmii-home"
if [[ -n "$SOURCE_RTK_BINARY" || -n "$SOURCE_RTK_LICENSE" ]]; then
  [[ -x "$SOURCE_RTK_BINARY" && -f "$SOURCE_RTK_LICENSE" ]] || {
    echo 'COMPANY_OS_RTK_BINARY and COMPANY_OS_RTK_LICENSE must name an executable and its license together.' >&2
    exit 2
  }
  mkdir -p "$bundle/Contents/Resources/bin" "$bundle/Contents/Resources/licenses/rtk"
  install -m 755 "$SOURCE_RTK_BINARY" "$bundle/Contents/Resources/bin/rtk"
  install -m 644 "$SOURCE_RTK_LICENSE" "$bundle/Contents/Resources/licenses/rtk/LICENSE"
else
  "$DESKTOP_ROOT/scripts/fetch-rtk.sh" \
    "$bundle/Contents/Resources/bin/rtk" \
    "$bundle/Contents/Resources/licenses/rtk/LICENSE"
fi
"$bundle/Contents/Resources/bin/rtk" --version | grep -F 'rtk 0.49.0' >/dev/null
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

mkdir -p "$RUNTIME_TARGET/debug"
chmod 700 "$RUNTIME_TARGET"
runtime_stage="$(mktemp -d "$RUNTIME_TARGET/.install.XXXXXX")"
if ! ln "$SOURCE_CONSOLE_BINARY" "$runtime_stage/hsm_console" 2>/dev/null; then
  install -m 755 "$SOURCE_CONSOLE_BINARY" "$runtime_stage/hsm_console"
fi
chmod 755 "$runtime_stage/hsm_console"
cmp -s "$SOURCE_CONSOLE_BINARY" "$runtime_stage/hsm_console" || {
  echo 'Company OS managed runtime verification failed before publication' >&2
  exit 1
}
mv -f "$runtime_stage/hsm_console" "$RUNTIME_TARGET/debug/hsm_console"
rm -f -- "$runtime_stage/hsm_console"
rmdir "$runtime_stage"
runtime_stage=""

mkdir -p "$USER_APPLICATIONS"
ditto "$bundle" "$INSTALLED_APP"

echo "Installed managed Company OS runtime: $RUNTIME_TARGET/debug/hsm_console"
echo "Installed clickable Company OS app: $INSTALLED_APP"
