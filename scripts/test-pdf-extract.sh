#!/usr/bin/env bash
# Live check: Rust pdf_text + optional OCR on repo PDFs.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

PDF="${1:-$ROOT/.claude/skills/hermes-main/research/research-paper-writing/templates/icml2026/example_paper.pdf}"
if [[ ! -f "$PDF" ]]; then
  echo "missing pdf: $PDF" >&2
  exit 1
fi

echo "== PDF: $PDF ($(wc -c <"$PDF" | tr -d ' ') bytes) =="
echo "== pdftotext (baseline) =="
pdftotext "$PDF" - 2>/dev/null | wc -c | awk '{print "  chars:", $1}'
pdftotext "$PDF" - 2>/dev/null | rg -i "abstract|ICML" | head -2 | sed 's/^/  /'

echo "== Rust pdf_text (cargo test) =="
bash scripts/cargo-reliable.sh test -p hyper-stigmergy --lib extract_repo_icml -- --nocapture 2>&1 \
  | rg "extract_repo_icml_example_pdf:|test result:"

echo "== OCR path smoke (image-only page) =="
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
pdftoppm -png -r 150 -f 1 -l 1 "$PDF" "$SCRATCH/page" 2>/dev/null
IMG="$(ls "$SCRATCH"/page-*.png 2>/dev/null | head -1)"
if [[ -n "$IMG" ]]; then
  CHARS="$(tesseract "$IMG" stdout -l eng 2>/dev/null | wc -c | tr -d ' ')"
  echo "  tesseract page-1: $CHARS chars"
  tesseract "$IMG" stdout -l eng 2>/dev/null | head -3 | sed 's/^/  /'
else
  echo "  skip: pdftoppm produced no png"
fi

echo "ok"
