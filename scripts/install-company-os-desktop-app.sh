#!/usr/bin/env bash
set -euo pipefail

UPDATE=0
case "${1:-}" in
  --update) UPDATE=1; shift ;;
  --help)
    echo 'Usage: install-company-os-desktop-app.sh [--update]'
    echo 'Set COMPANY_OS_DESKTOP_SOURCE_ROOT to package a specific desktop checkout.'
    echo 'Set COMPANY_OS_DESKTOP_COMPUTER_CONTROL=1 plus HSM_COMPANY_DESKTOP_COMPANY_ID and HSM_COMPANY_DESKTOP_PRINCIPAL to bundle computer control.'
    echo 'Set HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS to an exact comma-separated version list for a private development database.'
    exit 0 ;;
esac
[[ $# -eq 0 ]] || { echo 'Unexpected installer argument; use --help.' >&2; exit 2; }

readonly HSM_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
readonly DESKTOP_ROOT="${COMPANY_OS_DESKTOP_SOURCE_ROOT:-$HSM_ROOT/external/company-os-desktop}"
readonly SOURCE_BINARY="${COMPANY_OS_DESKTOP_BINARY:-$HSM_ROOT/target/debug/company-os-desktop}"
readonly SOURCE_CONSOLE_BINARY="${COMPANY_OS_CONSOLE_BINARY:-$HSM_ROOT/target/debug/hsm_console}"
readonly SOURCE_RTK_BINARY="${COMPANY_OS_RTK_BINARY:-}"
readonly SOURCE_RTK_LICENSE="${COMPANY_OS_RTK_LICENSE:-}"
readonly USER_APPLICATIONS="${COMPANY_OS_USER_APPLICATIONS:-${HOME:?HOME is required}/Applications}"
readonly INSTALLED_APP="$USER_APPLICATIONS/Company OS.app"
readonly RUNTIME_TARGET="${COMPANY_OS_RUNTIME_TARGET_DIR:-${HOME:?HOME is required}/.company-os-desktop/runtime-target}"
readonly ROLLBACK_DIRECTORY="${COMPANY_OS_ROLLBACK_DIRECTORY:-${HOME:?HOME is required}/.company-os-desktop/rollbacks}"
readonly VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)"/\1/p' "$DESKTOP_ROOT/Cargo.toml" | head -1)"
readonly SOURCE_HELPER="${COMPANY_OS_DESKTOP_HELPER_BINARY:-$HSM_ROOT/services/company-os-desktop-control/build/company-os-desktop-control}"
readonly CONTROL_ENABLED="${COMPANY_OS_DESKTOP_COMPUTER_CONTROL:-0}"
readonly STOP_FILE="${HSM_COMPANY_DESKTOP_STOP_FILE:-${HOME:?HOME is required}/.company-os-desktop/computer-control.stop}"
installed_unpublished_migrations=""
if [[ -z "${HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS:-}" \
  && "$UPDATE" == "1" \
  && -f "$INSTALLED_APP/Contents/Info.plist" ]]; then
  installed_unpublished_migrations="$(
    plutil -extract LSEnvironment.HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS \
      raw -o - "$INSTALLED_APP/Contents/Info.plist" 2>/dev/null || true
  )"
fi
# An update must not silently discard the explicit private-development database
# authorization that made the currently installed app bootable. A caller can
# still replace it by passing a new exact list.
readonly UNPUBLISHED_MIGRATIONS="${HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS:-$installed_unpublished_migrations}"

if [[ "$CONTROL_ENABLED" == "1" ]]; then
  [[ "${HSM_COMPANY_DESKTOP_COMPANY_ID:-}" =~ ^[[:xdigit:]]{8}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{12}$ \
    && "${HSM_COMPANY_DESKTOP_PRINCIPAL:-}" =~ [^[:space:]] \
    && "${HSM_COMPANY_DESKTOP_PRINCIPAL:-}" != *$'\n'* \
    && "$STOP_FILE" == /* && "$USER_APPLICATIONS" == /* \
    && -x "$SOURCE_HELPER" ]] || {
    echo 'Computer control requires a company UUID, exact nonempty principal, executable helper, and absolute installation/stop paths.' >&2
    exit 2
  }
elif [[ "$CONTROL_ENABLED" != "0" ]]; then
  echo 'COMPANY_OS_DESKTOP_COMPUTER_CONTROL must be exactly 0 or 1.' >&2
  exit 2
fi
if [[ -n "$UNPUBLISHED_MIGRATIONS" && ! "$UNPUBLISHED_MIGRATIONS" =~ ^[0-9]{14}(,[0-9]{14})*$ ]]; then
  echo 'HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS must be an exact comma-separated list of 14-digit migration versions.' >&2
  exit 2
fi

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
if [[ -f "$INSTALLED_APP/Contents/Info.plist" ]]; then
  installed_version="$(plutil -extract CFBundleShortVersionString raw -o - "$INSTALLED_APP/Contents/Info.plist" 2>/dev/null || true)"
  if [[ "$installed_version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ \
    && "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] \
    && awk -F. -v installed="$installed_version" -v incoming="$VERSION" 'BEGIN {
      split(installed, old, "."); split(incoming, newv, ".");
      for (i = 1; i <= 3; i++) {
        if (old[i] + 0 > newv[i] + 0) exit 0;
        if (old[i] + 0 < newv[i] + 0) exit 1;
      }
      exit 1;
    }'; then
    echo "Refusing to replace Company OS $installed_version with older $VERSION." >&2
    exit 2
  fi
fi
[[ ! -e "$INSTALLED_APP" || "$UPDATE" == "1" ]] || {
  echo "Refusing to overwrite the existing app: $INSTALLED_APP" >&2
  exit 2
}

# Stage on the destination filesystems so publication and restoration use rename.
mkdir -p "$USER_APPLICATIONS" "$RUNTIME_TARGET/debug" "$ROLLBACK_DIRECTORY"
chmod 700 "$RUNTIME_TARGET"
chmod 700 "$ROLLBACK_DIRECTORY"
bundle_tmp="$(mktemp -d "$USER_APPLICATIONS/.company-os-install.XXXXXX")"
runtime_stage=""
app_backup=""
runtime_backup=""
app_published=0
runtime_published=0
committed=0
cleanup() {
  local result=$?
  if [[ "$committed" != "1" ]]; then
    [[ "$app_published" == "0" ]] || rm -rf -- "$INSTALLED_APP"
    [[ "$runtime_published" == "0" ]] || rm -f -- "$RUNTIME_TARGET/debug/hsm_console"
    if [[ -n "$app_backup" && -e "$app_backup" ]]; then
      mv "$app_backup" "$INSTALLED_APP" || echo "Restore app manually from: $app_backup" >&2
    fi
    if [[ -n "$runtime_backup" && -e "$runtime_backup" ]]; then
      mv "$runtime_backup" "$RUNTIME_TARGET/debug/hsm_console" || echo "Restore runtime manually from: $runtime_backup" >&2
    fi
  fi
  rm -rf -- "$bundle_tmp"
  [[ -z "$runtime_stage" ]] || rm -rf -- "$runtime_stage"
  return "$result"
}
trap cleanup EXIT
bundle="$bundle_tmp/Company OS.app"

mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
install -m 755 "$SOURCE_BINARY" "$bundle/Contents/MacOS/company-os-desktop"
printf '%s\n' "$HSM_ROOT" >"$bundle/Contents/Resources/hsmii-home"
mkdir -p "$bundle/Contents/Resources/licenses"
if [[ -f "$DESKTOP_ROOT/crates/ui/src/pickers/metrics.LICENSE" ]]; then
  install -m 644 "$DESKTOP_ROOT/crates/ui/src/pickers/metrics.LICENSE" \
    "$bundle/Contents/Resources/licenses/model-comparison.LICENSE"
fi
mkdir -p "$bundle/Contents/Resources/company-os-stack"
install -m 755 "$HSM_ROOT/install.sh" \
  "$bundle/Contents/Resources/company-os-stack/install.sh"
install -m 644 "$HSM_ROOT/docker-compose.company-os.yml" \
  "$bundle/Contents/Resources/company-os-stack/docker-compose.company-os.yml"
install -m 644 "$HSM_ROOT/docker-compose.credential-gateway.yml" \
  "$bundle/Contents/Resources/company-os-stack/docker-compose.credential-gateway.yml"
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
if [[ "$CONTROL_ENABLED" == "1" || -n "$UNPUBLISHED_MIGRATIONS" ]]; then
  plutil -insert LSEnvironment -dictionary "$bundle/Contents/Info.plist"
fi
if [[ "$CONTROL_ENABLED" == "1" ]]; then
  mkdir -p "$bundle/Contents/Helpers"
  install -m 755 "$SOURCE_HELPER" "$bundle/Contents/Helpers/company-os-desktop-control"
  codesign --force --sign - --identifier com.hsmii.companyos.desktop.control "$bundle/Contents/Helpers/company-os-desktop-control"
  codesign --verify --strict "$bundle/Contents/Helpers/company-os-desktop-control"
  # Only these non-secret installation values enter the bundle. Never capture
  # the ambient environment, company binding tokens, or provider credentials.
  for setting in \
    "COMPANY_OS_DESKTOP_COMPUTER_CONTROL=1" \
    "HSM_COMPANY_DESKTOP_HELPER_PATH=$INSTALLED_APP/Contents/Helpers/company-os-desktop-control" \
    "HSM_COMPANY_DESKTOP_COMPANY_ID=$HSM_COMPANY_DESKTOP_COMPANY_ID" \
    "HSM_COMPANY_DESKTOP_PRINCIPAL=$HSM_COMPANY_DESKTOP_PRINCIPAL" \
    "HSM_COMPANY_DESKTOP_ALLOWED_BUNDLE_IDS=com.apple.TextEdit" \
    "HSM_COMPANY_DESKTOP_STOP_FILE=$STOP_FILE"; do
    plutil -insert "LSEnvironment.${setting%%=*}" -string "${setting#*=}" "$bundle/Contents/Info.plist"
  done
fi
if [[ -n "$UNPUBLISHED_MIGRATIONS" ]]; then
  plutil -insert LSEnvironment.HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS \
    -string "$UNPUBLISHED_MIGRATIONS" "$bundle/Contents/Info.plist"
fi

node "$DESKTOP_ROOT/scripts/build-icns.mjs" \
  "$DESKTOP_ROOT/dist/macos/icon-1024.png" \
  "$bundle/Contents/Resources/company-os.icns"
codesign --deep --force --sign - "$bundle"
codesign --verify --deep --strict "$bundle"
plutil -lint "$bundle/Contents/Info.plist"

runtime_stage="$(mktemp -d "$RUNTIME_TARGET/.install.XXXXXX")"
if ! ln "$SOURCE_CONSOLE_BINARY" "$runtime_stage/hsm_console" 2>/dev/null; then
  install -m 755 "$SOURCE_CONSOLE_BINARY" "$runtime_stage/hsm_console"
fi
cmp -s "$SOURCE_CONSOLE_BINARY" "$runtime_stage/hsm_console" || {
  echo 'Company OS managed runtime verification failed before publication' >&2
  exit 1
}
# All validation precedes replacement. Preserve both old components, even when
# only a managed runtime existed before this installation.
backup_tag="$(date -u +%Y%m%dT%H%M%SZ)-$$"
if [[ -e "$INSTALLED_APP" ]]; then
  app_backup="$ROLLBACK_DIRECTORY/Company OS.rollback-$backup_tag.app"
  mv "$INSTALLED_APP" "$app_backup"
fi
if [[ -e "$RUNTIME_TARGET/debug/hsm_console" ]]; then
  runtime_backup="$RUNTIME_TARGET/debug/hsm_console.rollback-$backup_tag"
  mv "$RUNTIME_TARGET/debug/hsm_console" "$runtime_backup"
fi
mv "$runtime_stage/hsm_console" "$RUNTIME_TARGET/debug/hsm_console"
runtime_published=1
mv "$bundle" "$INSTALLED_APP"
app_published=1
committed=1

echo "Installed managed Company OS runtime: $RUNTIME_TARGET/debug/hsm_console"
echo "Installed clickable Company OS app: $INSTALLED_APP"
[[ -z "$app_backup" ]] || echo "Previous app preserved: $app_backup"
[[ -z "$runtime_backup" ]] || echo "Previous runtime preserved: $runtime_backup"
