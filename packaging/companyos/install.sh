#!/usr/bin/env bash
# Company OS employee-device installer.  It never executes an unverified
# payload; production releases supply a signed bundle and detached checksum.
set -euo pipefail
umask 077

BASE_URL="${COMPANYOS_DOWNLOAD_BASE:-https://get.companyos.app/releases}"
VERSION="${COMPANYOS_VERSION:-latest}"
CHANNEL="stable"
ORG=""
TOKEN=""
BUNDLE=""
START=1

usage() {
  cat <<'EOF'
Company OS installer

  curl -fsSL https://get.companyos.app/install.sh | sh
  curl -fsSL https://get.companyos.app/install.sh | sh -s -- --org acme --token "$TOKEN"

Options:
  --bundle PATH   install a signed air-gap bundle instead of downloading one
  --org SLUG      enroll this device after installation
  --token TOKEN   short-lived enrollment token (never written to logs)
  --channel NAME  stable (default), beta, or org-pinned
  --no-start      install but do not activate the OS service
EOF
}

die() { printf 'Company OS install failed: %s\nRepair: rerun this command with --bundle <signed-bundle>.\n' "$*" >&2; exit 1; }
command -v mktemp >/dev/null || die "mktemp is required"

while (($#)); do
  case "$1" in
    --bundle) BUNDLE="${2:?missing bundle path}"; shift 2 ;;
    --org) ORG="${2:?missing organization slug}"; shift 2 ;;
    --token) TOKEN="${2:?missing enrollment token}"; shift 2 ;;
    --channel) CHANNEL="${2:?missing update channel}"; shift 2 ;;
    --no-start) START=0; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option: $1" ;;
  esac
done
[[ "$CHANNEL" == stable || "$CHANNEL" == beta || "$CHANNEL" == org-pinned ]] || die "--channel must be stable, beta, or org-pinned"
[[ -z "$ORG" || "$ORG" =~ ^[a-z0-9][a-z0-9-]{0,62}$ ]] || die "--org must be a lowercase slug"
[[ -z "$TOKEN" || "$TOKEN" != *$'\n'* ]] || die "invalid enrollment token"

os="$(uname -s)"; arch="$(uname -m)"
case "$os" in
  Linux) platform="linux"; install_root="${XDG_DATA_HOME:-$HOME/.local/share}/companyos"; config_root="${XDG_CONFIG_HOME:-$HOME/.config}/companyos" ;;
  Darwin) platform="macos"; install_root="$HOME/Library/Application Support/Company OS"; config_root="$install_root/config" ;;
  *) die "unsupported platform $os; use install.ps1 on Windows" ;;
esac
case "$arch" in x86_64|amd64) arch="x86_64" ;; arm64|aarch64) arch="aarch64" ;; *) die "unsupported architecture $arch" ;; esac

stage="$(mktemp -d "${TMPDIR:-/tmp}/companyos-install.XXXXXX")"
cleanup() { rm -rf -- "$stage"; }
trap cleanup EXIT

if [[ -n "$BUNDLE" ]]; then
  [[ -f "$BUNDLE" ]] || die "bundle does not exist"
  tar -xzf "$BUNDLE" -C "$stage"
else
  archive="companyos-bundle-${VERSION}-${platform}-${arch}.tar.gz"
  command -v curl >/dev/null || die "curl is required to download a signed release"
  curl --fail --location --proto '=https' --tlsv1.2 "$BASE_URL/$CHANNEL/$archive" -o "$stage/$archive" || die "release download failed"
  tar -xzf "$stage/$archive" -C "$stage"
fi

bundle_root="$(find "$stage" -mindepth 1 -maxdepth 1 -type d -name 'companyos-bundle-*' -print -quit)"
[[ -n "$bundle_root" ]] || die "bundle root missing"
[[ -f "$bundle_root/manifest.sha256" && -f "$bundle_root/manifest.sig" && -f "$bundle_root/manifest.pub" ]] || die "bundle signature material missing"
command -v openssl >/dev/null || die "openssl is required to verify the release signature"
# The bundle public key is checked against the release's pinned key fingerprint;
# an organization may replace this only through an MDM-managed policy file.
expected_key_fingerprint="${COMPANYOS_RELEASE_KEY_SHA256:-RELEASE_KEY_FINGERPRINT_MUST_BE_SET}"
actual_key_fingerprint="$(openssl pkey -pubin -in "$bundle_root/manifest.pub" -outform DER 2>/dev/null | openssl dgst -sha256 -r | awk '{print $1}')"
[[ "$expected_key_fingerprint" != RELEASE_KEY_FINGERPRINT_MUST_BE_SET && "$actual_key_fingerprint" == "$expected_key_fingerprint" ]] || die "release signing key is not trusted"
openssl dgst -sha256 -verify "$bundle_root/manifest.pub" -signature "$bundle_root/manifest.sig" "$bundle_root/manifest.sha256" >/dev/null || die "manifest signature verification failed"
(cd "$bundle_root" && sha256sum -c manifest.sha256) >/dev/null 2>&1 || (cd "$bundle_root" && shasum -a 256 -c manifest.sha256) >/dev/null 2>&1 || die "payload checksum verification failed"
[[ -x "$bundle_root/bin/companyos" && -x "$bundle_root/bin/companyos-daemon" ]] || die "device binaries missing from release"

mkdir -p "$install_root/bin" "$config_root" "$install_root/logs"
chmod 700 "$install_root" "$config_root" "$install_root/logs"
install -m 755 "$bundle_root/bin/companyos" "$install_root/bin/companyos"
install -m 755 "$bundle_root/bin/companyos-daemon" "$install_root/bin/companyos-daemon"
[[ -f "$config_root/policy.yaml" ]] || install -m 600 "$bundle_root/defaults/policy.yaml" "$config_root/policy.yaml"
printf '%s\n' "$CHANNEL" >"$config_root/update-channel"; chmod 600 "$config_root/update-channel"

if [[ "$platform" == linux ]]; then
  unit_root="$HOME/.config/systemd/user"; mkdir -p "$unit_root"
  sed "s|__COMPANYOS_DAEMON__|$install_root/bin/companyos-daemon|g" "$bundle_root/services/companyos-daemon.service" >"$unit_root/companyos-daemon.service"
  if [[ "$START" == 1 ]] && command -v systemctl >/dev/null && systemctl --user daemon-reload && systemctl --user enable --now companyos-daemon.service; then daemon_status="running"; else daemon_status="installed; start with: systemctl --user enable --now companyos-daemon.service"; fi
else
  agent_root="$HOME/Library/LaunchAgents"; mkdir -p "$agent_root"
  sed "s|__COMPANYOS_DAEMON__|$install_root/bin/companyos-daemon|g" "$bundle_root/services/com.companyos.daemon.plist" >"$agent_root/com.companyos.daemon.plist"
  [[ -x "$bundle_root/bin/companyos-desktop" && -f "$bundle_root/macos/Info.plist" ]] || die "native macOS desktop is missing from release"
  app_root="$HOME/Applications/Company OS.app"
  mkdir -p "$app_root/Contents/MacOS" "$app_root/Contents/Resources/bin"
  install -m 755 "$bundle_root/bin/companyos-desktop" "$app_root/Contents/MacOS/companyos-desktop"
  install -m 755 "$bundle_root/bin/companyos" "$app_root/Contents/Resources/bin/companyos"
  sed "s|__COMPANYOS_VERSION__|$VERSION|g" "$bundle_root/macos/Info.plist" >"$app_root/Contents/Info.plist"
  plutil -lint "$app_root/Contents/Info.plist" >/dev/null || die "native app metadata is invalid"
  if [[ "$START" == 1 ]] && launchctl bootstrap "gui/$(id -u)" "$agent_root/com.companyos.daemon.plist" 2>/dev/null; then daemon_status="running"; else daemon_status="installed; start by signing in again or run: launchctl bootstrap gui/$(id -u) $agent_root/com.companyos.daemon.plist"; fi
fi

enroll_status="not requested"
if [[ -n "$ORG" ]]; then
  # Enrollment is handed directly to the binary; the installer neither prints
  # nor persists the short-lived token. A refused enrollment is reported, not
  # fatal: the binaries and service are already in place, the device stays
  # usable in local mode, and the binary has printed the remaining manual
  # steps. Failing here would make every MDM deployment report failure after
  # a successful install.
  if "$install_root/bin/companyos" enroll --org "$ORG" --token "$TOKEN"; then
    enroll_status="enrolled in $ORG"
  else
    enroll_status="not completed; local mode remains available (see the enrollment message above)"
  fi
fi

printf '\nCompany OS installed\nVersion: %s\nDaemon: %s\nEnrollment: %s\nCLI: "%s/bin/companyos"\nInteractive example: "%s/bin/companyos" harness run claude-code --workspace /path/to/repository\nReattach: "%s/bin/companyos" harness terminal SESSION_ID\nLogs: %s/companyos.log\nTelemetry: visible in %s/policy.yaml\n' \
  "$VERSION" "$daemon_status" "$enroll_status" "$install_root" "$install_root" "$install_root" "$install_root/logs" "$config_root"
