#!/usr/bin/env bash
# Build the Company OS Desktop (Zeron-based) macOS app and publish the disk
# image to the marketing site's download slot.
#
#   bash scripts/company-os-desktop-download-artifact.sh                 # build + publish
#   bash scripts/company-os-desktop-download-artifact.sh --publish-only  # reuse an existing dmg
#
# Writes:
#   web_interface/downloads/company-os-desktop-<version>-macos-<arch>.dmg  (gitignored)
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
PUBLISH_ONLY=0
[[ "${1:-}" == "--publish-only" ]] && PUBLISH_ONLY=1

command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
VERSION="$(grep -m1 '^version' "$DESKTOP/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')"
ARCH="$(uname -m)"
TARGET_DIR="$(cd "$DESKTOP" && cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
DMG="$TARGET_DIR/package/company-os-desktop-$VERSION-macos-$ARCH.dmg"

if [[ "$PUBLISH_ONLY" -eq 0 ]]; then
  free_kib="$(df -k "$ROOT" | awk 'NR==2 {print $4}')"
  free_gib=$((free_kib / 1024 / 1024))
  if (( free_gib < MIN_FREE_GIB )); then
    echo "refusing to build: ${free_gib} GiB free, need ${MIN_FREE_GIB} GiB (override with MIN_FREE_GIB)" >&2
    exit 2
  fi
  bash "$DESKTOP/scripts/package-macos.sh"
fi

[[ -f "$DMG" ]] || { echo "no disk image at $DMG" >&2; exit 1; }

mkdir -p "$OUT"
file="$(basename "$DMG")"
cp "$DMG" "$OUT/$file"
sha="$(shasum -a 256 "$OUT/$file" | awk '{print $1}')"
size="$(stat -f%z "$OUT/$file")"
built_at="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
signed="false"; [[ -n "${CODESIGN_IDENTITY:-}" ]] && signed="true"
notarized="false"; [[ -n "${NOTARY_KEY_PATH:-}" ]] && notarized="true"

python3 - "$OUT/manifest.json" "$VERSION" "$ARCH" "$file" "$size" "$sha" "$built_at" "$signed" "$notarized" <<'PY'
import json, sys
path, version, arch, file, size, sha, built_at, signed, notarized = sys.argv[1:]
platform = "macos-arm64" if arch == "arm64" else f"macos-{arch}"
with open(path, "w") as fh:
    json.dump({
        "schema": "hsm.company_os.desktop_download_manifest.v1",
        "product": "Company OS Desktop",
        "published": True,
        "version": version,
        "platform": platform,
        "file": file,
        "size_bytes": int(size),
        "sha256": sha,
        "built_at": built_at,
        "signed": signed == "true",
        "notarized": notarized == "true",
        "source": "external/company-os-desktop/scripts/package-macos.sh via scripts/company-os-desktop-download-artifact.sh",
    }, fh, indent=2)
    fh.write("\n")
PY

node "$ROOT/web_interface/company-os-site/render-pages.mjs"
echo "published $file ($size bytes, sha256 $sha)"
