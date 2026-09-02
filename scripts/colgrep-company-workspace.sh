#!/usr/bin/env bash
# Company OS workspace-search helpers for a tenant workspace (hsmii_home).
# The API selects zvec-grep or ColGREP using HSM_WORKSPACE_SEARCH_BACKEND.
# Usage:
#   bash scripts/colgrep-company-workspace.sh status <company_id>
#   bash scripts/colgrep-company-workspace.sh init <company_id>
#   bash scripts/colgrep-company-workspace.sh search <company_id> "natural language query" [include_glob]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

HSM_CONSOLE_URL="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
HSM_CONSOLE_URL="${HSM_CONSOLE_URL%/}"

action="${1:-}"
company_id="${2:-}"
query="${3:-}"
include_glob="${4:-}"

if [[ -z "$action" || -z "$company_id" ]]; then
  echo "Usage: $0 {status|init|search} <company_id> [query] [include_glob]" >&2
  exit 1
fi

base="$HSM_CONSOLE_URL/api/company/companies/${company_id}/workspace/colgrep"

case "$action" in
  status)
    curl -sS "$base" | jq .
    ;;
  init)
    curl -sS -X POST "$base" \
      -H 'Content-Type: application/json' \
      -d '{"action":"init"}' | jq .
    ;;
  search)
    if [[ -z "$query" ]]; then
      echo "search requires a query string" >&2
      exit 1
    fi
    body=$(jq -n \
      --arg q "$query" \
      --arg inc "$include_glob" \
      '{action:"search", query:$q, k:15}
       + (if $inc != "" then {include:$inc} else {} end)')
    curl -sS -X POST "$base" -H 'Content-Type: application/json' -d "$body" | jq .
    ;;
  *)
    echo "Unknown action: $action" >&2
    exit 1
    ;;
esac
