#!/usr/bin/env bash
# Build the Company OS Desktop (Zeron-based) macOS app and publish the disk
# image to the marketing site's download slot.
#
#   bash scripts/company-os-desktop-download-artifact.sh                 # build + publish
#   bash scripts/company-os-desktop-download-artifact.sh --publish-only  # reuse an existing dmg
#   bash scripts/company-os-desktop-download-artifact.sh --verify-only   # build + verify, do not publish
#
# Writes:
#   web_interface/downloads/company-os-desktop-<version>-macos-<arch>.dmg  (gitignored)
#   web_interface/downloads/company-os-desktop-<version>-macos-arm64-candidate.json
#   web_interface/downloads/manifest.json                                   (tracked)
# then re-renders download.html so the button points at the real file.
#
# Fails closed: if the build cannot run (disk, toolchain) the manifest is left
# untouched and download.html keeps its "not yet published" state.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DESKTOP="$ROOT/external/company-os-desktop"
OUT="$ROOT/web_interface/downloads"
MIN_FREE_GIB="${MIN_FREE_GIB:-4}"
ACTION="build-and-publish"
case "${1:-}" in
  "") ;;
  --publish-only) ACTION="publish-existing" ;;
  --verify-only) ACTION="verify-only" ;;
  -h|--help)
    sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'
    exit 0
    ;;
  *) echo "unknown option: $1" >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || { echo "unknown option: $2" >&2; exit 2; }

command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
VERSION="$(grep -m1 '^version' "$DESKTOP/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')"
ARCH="$(uname -m)"
TARGET_DIR="$(cd "$DESKTOP" && cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
DMG="$TARGET_DIR/package/company-os-desktop-$VERSION-macos-$ARCH.dmg"
APP="$TARGET_DIR/package/Company OS.app"
TARBALL="$TARGET_DIR/package/company-os-desktop-$VERSION-macos-$ARCH-app.tar.gz"
EVIDENCE="$TARGET_DIR/package/company-os-desktop-$VERSION-macos-arm64-candidate.json"
SBOM="$TARGET_DIR/package/company-os-desktop-$VERSION-macos-arm64.sbom.cdx.json"
RELEASE_MANIFEST="$TARGET_DIR/package/company-os-desktop-$VERSION-macos-arm64-release.json"
CHECKSUMS="$TARGET_DIR/package/company-os-desktop-$VERSION-macos-arm64.sha256"
SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(git -C "$ROOT" show -s --format=%ct HEAD)}"
[[ "$SOURCE_DATE_EPOCH" =~ ^[0-9]+$ ]] || { echo "SOURCE_DATE_EPOCH must be an integer" >&2; exit 2; }
FROZEN_TIMESTAMP="$(python3 - "$SOURCE_DATE_EPOCH" <<'PY'
import datetime, sys
print(datetime.datetime.fromtimestamp(int(sys.argv[1]), datetime.timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z"))
PY
)"
export SOURCE_DATE_EPOCH

if [[ "$ACTION" != "publish-existing" ]]; then
  free_kib="$(df -k "$ROOT" | awk 'NR==2 {print $4}')"
  free_gib=$((free_kib / 1024 / 1024))
  if (( free_gib < MIN_FREE_GIB )); then
    echo "refusing to build: ${free_gib} GiB free, need ${MIN_FREE_GIB} GiB (override with MIN_FREE_GIB)" >&2
    exit 2
  fi
  bash "$DESKTOP/scripts/package-macos.sh"
fi

[[ "$ARCH" == "arm64" ]] || { echo "desktop publication currently requires a native arm64 candidate, got $ARCH" >&2; exit 2; }
[[ -n "${COMPANY_OS_EXPECTED_TEAM_ID:-}" ]] || {
  echo "desktop publication requires COMPANY_OS_EXPECTED_TEAM_ID" >&2
  exit 2
}

node "$ROOT/scripts/company-os-desktop-arm64-release-candidate.mjs" \
  --app "$APP" \
  --dmg "$DMG" \
  --tarball "$TARBALL" \
  --expected-team-id "$COMPANY_OS_EXPECTED_TEAM_ID" \
  --timestamp "$FROZEN_TIMESTAMP" \
  --output "$EVIDENCE"

node "$ROOT/scripts/company-os-desktop-sbom.mjs" \
  --app "$APP" \
  --version "$VERSION" \
  --timestamp "$FROZEN_TIMESTAMP" \
  --output "$SBOM"

if [[ "$ACTION" == "verify-only" ]]; then
  echo "verified arm64 candidate and generated SBOM without publishing: $EVIDENCE"
  exit 0
fi

[[ -f "${COMPANY_OS_DESKTOP_LIFECYCLE_EVIDENCE:-}" ]] || {
  echo "desktop publication requires COMPANY_OS_DESKTOP_LIFECYCLE_EVIDENCE from the passed clean-machine lifecycle" >&2
  exit 2
}
[[ -f "${COMPANY_OS_DESKTOP_SOURCE_MANIFEST:-}" ]] || {
  echo "desktop publication requires COMPANY_OS_DESKTOP_SOURCE_MANIFEST from the frozen source tree" >&2
  exit 2
}
node "$ROOT/scripts/company-os-desktop-release-manifest.mjs" \
  --candidate-evidence "$EVIDENCE" \
  --lifecycle "$COMPANY_OS_DESKTOP_LIFECYCLE_EVIDENCE" \
  --sbom "$SBOM" \
  --source-manifest "$COMPANY_OS_DESKTOP_SOURCE_MANIFEST" \
  --output "$RELEASE_MANIFEST"

: >"$CHECKSUMS"
for artifact in "$DMG" "$TARBALL" "$SBOM" "$COMPANY_OS_DESKTOP_LIFECYCLE_EVIDENCE" "$RELEASE_MANIFEST"; do
  printf '%s  %s\n' "$(shasum -a 256 "$artifact" | awk '{print $1}')" "$(basename "$artifact")" >>"$CHECKSUMS"
done

mkdir -p "$OUT"
file="$(basename "$DMG")"
evidence_file="$(basename "$EVIDENCE")"
sbom_file="$(basename "$SBOM")"
release_file="$(basename "$RELEASE_MANIFEST")"
lifecycle_file="$(basename "$COMPANY_OS_DESKTOP_LIFECYCLE_EVIDENCE")"
checksums_file="$(basename "$CHECKSUMS")"
cp "$DMG" "$OUT/$file"
cp "$EVIDENCE" "$OUT/$evidence_file"
cp "$SBOM" "$OUT/$sbom_file"
cp "$RELEASE_MANIFEST" "$OUT/$release_file"
cp "$COMPANY_OS_DESKTOP_LIFECYCLE_EVIDENCE" "$OUT/$lifecycle_file"
cp "$CHECKSUMS" "$OUT/$checksums_file"
cmp -s "$DMG" "$OUT/$file" || { echo "published disk image differs from verified candidate" >&2; exit 1; }

python3 - "$OUT/manifest.json" "$OUT/$evidence_file" "$file" "$evidence_file" "$sbom_file" "$release_file" "$lifecycle_file" "$checksums_file" <<'PY'
import json, sys
path, evidence_path, file, evidence_file, sbom_file, release_file, lifecycle_file, checksums_file = sys.argv[1:]
with open(evidence_path) as source:
    evidence = json.load(source)
if not evidence.get("ok") or evidence.get("platform") != "macos-arm64":
    raise SystemExit("candidate evidence is not a verified macos-arm64 record")
artifact = evidence["artifacts"]["dmg"]
if artifact["file"] != file:
    raise SystemExit("candidate evidence names a different disk image")
with open(path, "w") as fh:
    json.dump({
        "schema": "hsm.company_os.desktop_download_manifest.v1",
        "product": "Company OS Desktop",
        "published": True,
        "version": evidence["version"],
        "platform": evidence["platform"],
        "file": file,
        "size_bytes": artifact["size_bytes"],
        "sha256": artifact["sha256"],
        "built_at": evidence["verified_at"],
        "signed": True,
        "notarized": True,
        "team_id": evidence["team_id"],
        "candidate_evidence": evidence_file,
        "lifecycle_evidence": lifecycle_file,
        "sbom": sbom_file,
        "release_manifest": release_file,
        "checksums": checksums_file,
        "source": "external/company-os-desktop/scripts/package-macos.sh via scripts/company-os-desktop-download-artifact.sh",
    }, fh, indent=2)
    fh.write("\n")
PY

node "$ROOT/web_interface/company-os-site/render-pages.mjs"
echo "published verified arm64 candidate $file (release manifest: $release_file)"
