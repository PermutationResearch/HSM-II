#!/usr/bin/env bash
# Smoke: document parser status + optional live parse on a repo file.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

HSM_CONSOLE_URL="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
HSM_CONSOLE_URL="${HSM_CONSOLE_URL%/}"

echo "== Parser status (global) =="
curl -sf "$HSM_CONSOLE_URL/api/company/companies/00000000-0000-0000-0000-000000000000/workspace/document-parse" 2>/dev/null \
  | jq . || echo "(console not up or route 404 — start hsm_console)"

echo ""
echo "== Local CLI probes =="
for bin in officemd lit; do
  if command -v "$bin" >/dev/null 2>&1; then
    echo "  $bin: $(command -v "$bin")"
    "$bin" --version 2>/dev/null | head -1 | sed 's/^/    /' || true
  else
    echo "  $bin: not on PATH"
  fi
done

PDF="${1:-$ROOT/.claude/skills/hermes-main/research/research-paper-writing/templates/icml2026/example_paper.pdf}"
if [[ -f "$PDF" ]] && command -v lit >/dev/null 2>&1 && [[ "${HSM_LITEPARSE_ENABLED:-0}" == "1" ]]; then
  echo ""
  echo "== LiteParse sample PDF =="
  lit parse "$PDF" --format text -q --max-pages 3 2>/dev/null | head -5 | sed 's/^/  /'
  echo "  …"
fi

echo ""
echo "ok (set HSM_OFFICEMD_ENABLED=1 / HSM_LITEPARSE_ENABLED=1 on console for ingest)"
