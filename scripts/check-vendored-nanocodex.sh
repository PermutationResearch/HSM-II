#!/usr/bin/env bash
# Verify the vendored nanocodex tree is byte-identical to what was pinned.
#
# The vendored tree exists so ports can be checked against real upstream source.
# That guarantee only holds if the tree is pristine: a local edit turns the
# reference into a fabrication that still looks authoritative. This check is what
# makes "verified against upstream" a claim rather than a hope.
#
# Re-pinning is a deliberate act — see third_party/nanocodex/PROVENANCE.md.
set -euo pipefail

VENDOR_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/third_party/nanocodex"
MANIFEST="${VENDOR_DIR}/MANIFEST.sha256"

if [[ ! -d "${VENDOR_DIR}" ]]; then
  echo "FAIL: vendored tree missing: ${VENDOR_DIR}" >&2
  exit 1
fi
if [[ ! -f "${MANIFEST}" ]]; then
  echo "FAIL: manifest missing: ${MANIFEST}" >&2
  exit 1
fi

cd "${VENDOR_DIR}"

# Portability: macOS ships Perl's `shasum`, Linux CI ships GNU `sha256sum`. The
# manifest format ("<hash>  <path>") is common to both, so either can verify it.
if command -v sha256sum >/dev/null 2>&1; then
  SHA_CHECK=(sha256sum --quiet --check)
elif command -v shasum >/dev/null 2>&1; then
  SHA_CHECK=(shasum -a 256 --quiet --check)
else
  echo "FAIL: neither sha256sum nor shasum is available to verify the manifest." >&2
  exit 1
fi

# 1. Every manifested file must still hash identically (catches edits + deletions).
if ! "${SHA_CHECK[@]}" "${MANIFEST}" >/tmp/nanocodex-drift.$$ 2>&1; then
  echo "FAIL: vendored nanocodex has drifted from its pinned commit:" >&2
  grep -v ': OK$' /tmp/nanocodex-drift.$$ >&2 || true
  rm -f /tmp/nanocodex-drift.$$
  echo >&2
  echo "The vendored tree must stay byte-identical to upstream. Restore it, or" >&2
  echo "re-pin deliberately per third_party/nanocodex/PROVENANCE.md." >&2
  exit 1
fi
rm -f /tmp/nanocodex-drift.$$

# 2. No unmanifested files (catches additions the checksum pass cannot see).
actual="$(find . -type f \( -name '*.rs' -o -name '*.js' -o -name '*.toml' \
  -o -name '*.lock' -o -name 'LICENSE*' -o -name '*.md' \) \
  ! -name 'PROVENANCE.md' | LC_ALL=C sort)"
expected="$(awk '{ sub(/^[^ ]+  /, ""); print }' "${MANIFEST}" | LC_ALL=C sort)"

if [[ "${actual}" != "${expected}" ]]; then
  echo "FAIL: vendored file set differs from the manifest:" >&2
  diff <(echo "${expected}") <(echo "${actual}") >&2 || true
  exit 1
fi

# 3. Both license files must survive — dropping them breaks redistribution terms.
for license in LICENSE-APACHE LICENSE-MIT; do
  if [[ ! -f "${license}" ]]; then
    echo "FAIL: ${license} is missing; upstream is dual-licensed and both must ship." >&2
    exit 1
  fi
done

echo "OK: vendored nanocodex matches its pinned commit ($(wc -l < "${MANIFEST}" | tr -d ' ') files)."
