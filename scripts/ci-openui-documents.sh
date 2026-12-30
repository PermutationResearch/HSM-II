#!/usr/bin/env bash
# Build both browser fixtures with the pinned desktop document generator.
set -euo pipefail
desktop="$PWD/external/company-os-desktop"
work=$(mktemp -d "$RUNNER_TEMP/openui.XXXXXXXX")
mkdir "$work/scripts"
ln -s "$desktop/crates" "$work/crates"

# Adapt the macOS scratch directory to Linux. Populate Cargo's cache from
# the generated manifest before the verifier runs its offline tests and build.
awk '
  { sub("/private/tmp/", "${RUNNER_TEMP}/") }
  /cargo test --offline/ { print "cargo fetch --manifest-path \"$verification_dir/Cargo.toml\"" }
  { print }
' "$desktop/scripts/verify-openui-document.sh" > "$work/scripts/verify.sh"
document="$work/revenue.html"
bash "$work/scripts/verify.sh" integrations/company-os-openui/fixtures/revenue.openui "$document"
test -s "$document"
test -s "$document.compiled.html"
{
  echo "COMPANY_OS_OPENUI_NATIVE_DOCUMENT=$document"
  echo "COMPANY_OS_OPENUI_INTERACTIVE_NATIVE_DOCUMENT=$document.compiled.html"
  echo "COMPANY_OS_OPENUI_COMPILED_DOCUMENT=$document.compiled.html"
} >> "$GITHUB_ENV"
