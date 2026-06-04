#!/usr/bin/env bash
# Install/verify OfficeMD + LiteParse for Company OS document ingest (required stack).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

need_officemd=1
need_lit=1
fail=0

if command -v officemd >/dev/null 2>&1; then
  echo "ok: officemd $(command -v officemd)"
  need_officemd=0
else
  echo "missing: officemd (office uploads will fail ingest)"
fi

if command -v lit >/dev/null 2>&1; then
  echo "ok: lit $(command -v lit)"
  need_lit=0
elif command -v liteparse >/dev/null 2>&1; then
  echo "ok: liteparse $(command -v liteparse)"
  need_lit=0
else
  echo "missing: lit/liteparse (PDF/images: install or use legacy PDF via poppler)"
fi

if [[ "$need_officemd" -eq 1 ]]; then
  if command -v uv >/dev/null 2>&1; then
    echo "installing officemd via uv tool install …"
    uv tool install officemd && need_officemd=0 || true
  elif command -v brew >/dev/null 2>&1; then
    echo "hint: brew tap thomaub/officemd && brew install thomaub/officemd/officemd_cli"
    fail=1
  else
    echo "hint: https://github.com/ThomAub/officemd#install"
    fail=1
  fi
fi

if [[ "$need_lit" -eq 1 ]]; then
  if command -v pip3 >/dev/null 2>&1; then
    echo "installing liteparse via pip …"
    pip3 install --user liteparse 2>/dev/null || pip3 install liteparse || true
    command -v lit >/dev/null 2>&1 && need_lit=0
  fi
  if [[ "$need_lit" -eq 1 ]] && command -v cargo >/dev/null 2>&1; then
    echo "hint: cargo install liteparse  # provides lit"
    fail=1
  fi
fi

command -v officemd >/dev/null 2>&1 || fail=1
if ! command -v lit >/dev/null 2>&1 && ! command -v liteparse >/dev/null 2>&1; then
  echo "warn: lit missing — PDF will use legacy pdftotext/OCR only"
fi

if [[ "$fail" -ne 0 ]]; then
  echo "document parser preflight failed — see docs/company-os/document-parsing.md" >&2
  exit 1
fi
echo "document parsers ready"
