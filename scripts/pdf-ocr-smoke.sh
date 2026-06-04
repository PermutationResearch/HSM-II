#!/usr/bin/env bash
# Smoke: PDF OCR toolchain (Poppler + Tesseract) for scanned PDF ingest.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

need() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "missing: $1 ($2)" >&2
    exit 1
  fi
}

need pdftotext "brew install poppler"
need pdftoppm "brew install poppler"
need tesseract "brew install tesseract"

echo "== pdf_text unit tests =="
bash scripts/cargo-reliable.sh test -p hyper-stigmergy pdf_text -- --nocapture 2>&1 | tail -15

echo "ok: PDF OCR toolchain present and pdf_text tests passed"
