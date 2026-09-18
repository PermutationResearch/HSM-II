#!/usr/bin/env bash
# Build a signed, portable Company OS device bundle. CI supplies the private
# signing key through its secret store; developer machines never need it.
set -euo pipefail
umask 077

VERSION="${1:?usage: package-companyos-bundle.sh VERSION OS ARCH OUTPUT_DIR}"
PLATFORM="${2:?usage: package-companyos-bundle.sh VERSION OS ARCH OUTPUT_DIR}"
ARCH="${3:?usage: package-companyos-bundle.sh VERSION OS ARCH OUTPUT_DIR}"
OUTPUT_DIR="${4:?usage: package-companyos-bundle.sh VERSION OS ARCH OUTPUT_DIR}"
SIGNING_KEY="${COMPANYOS_SIGNING_KEY:?COMPANYOS_SIGNING_KEY must point to the release private key}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
[[ "$PLATFORM" == linux || "$PLATFORM" == macos || "$PLATFORM" == windows ]] || { echo "platform must be linux, macos, or windows" >&2; exit 2; }
[[ -f "$SIGNING_KEY" && ! -L "$SIGNING_KEY" ]] || { echo "signing key must be a regular file" >&2; exit 2; }
mkdir -p "$OUTPUT_DIR"
stage="$(mktemp -d "${TMPDIR:-/tmp}/companyos-bundle.XXXXXX")"
bundle="$stage/companyos-bundle-${VERSION}-${PLATFORM}-${ARCH}"
cleanup() { rm -rf -- "$stage"; }
trap cleanup EXIT

CARGO_BUILD_RUSTC_WRAPPER='' cargo build --release -p companyos-device --bin companyos --bin companyos-daemon
mkdir -p "$bundle/bin" "$bundle/defaults" "$bundle/services"
install -m 755 "$ROOT/target/release/companyos" "$bundle/bin/companyos"
install -m 755 "$ROOT/target/release/companyos-daemon" "$bundle/bin/companyos-daemon"
if [[ "$PLATFORM" == "macos" ]]; then
  swift build -c release --package-path "$ROOT/native/companyos_desktop" --product companyos-desktop
  install -m 755 "$ROOT/native/companyos_desktop/.build/release/companyos-desktop" "$bundle/bin/companyos-desktop"
  mkdir -p "$bundle/macos"
  install -m 644 "$ROOT/packaging/companyos/macos/Info.plist" "$bundle/macos/Info.plist"
fi
install -m 644 "$ROOT/packaging/companyos/defaults/policy.yaml" "$bundle/defaults/policy.yaml"
install -m 644 "$ROOT/packaging/companyos/services/companyos-daemon.service" "$bundle/services/companyos-daemon.service"
install -m 644 "$ROOT/packaging/companyos/services/com.companyos.daemon.plist" "$bundle/services/com.companyos.daemon.plist"
checksum_roots=(bin defaults services)
[[ "$PLATFORM" != "macos" ]] || checksum_roots+=(macos)
(cd "$bundle" && find "${checksum_roots[@]}" -type f -print0 | sort -z | xargs -0 shasum -a 256 > manifest.sha256)
openssl pkey -in "$SIGNING_KEY" -pubout -out "$bundle/manifest.pub"
openssl dgst -sha256 -sign "$SIGNING_KEY" -out "$bundle/manifest.sig" "$bundle/manifest.sha256"
tar -C "$stage" -czf "$OUTPUT_DIR/companyos-bundle-${VERSION}-${PLATFORM}-${ARCH}.tar.gz" "$(basename "$bundle")"
echo "Wrote signed bundle: $OUTPUT_DIR/companyos-bundle-${VERSION}-${PLATFORM}-${ARCH}.tar.gz"
