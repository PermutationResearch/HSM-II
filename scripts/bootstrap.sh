#!/usr/bin/env bash
# P1-01 — One-shot Company OS bootstrap for design partners.
#
# Provisions Postgres (Docker), writes .env tokens, starts hsm_console, creates
# the first company, prints console URL + company_id.
#
# Usage (from repo root):
#   bash scripts/bootstrap.sh
#
# Options:
#   --slug demo          company slug (default: demo)
#   --name "Demo Co"     display name
#   --skip-console       only DB + .env; do not start hsm_console
#   --skip-ui            do not print Next.js steps
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

SLUG="${BOOTSTRAP_COMPANY_SLUG:-demo}"
DISPLAY_NAME="${BOOTSTRAP_COMPANY_NAME:-Demo Company}"
SKIP_CONSOLE=0
SKIP_UI=0
for arg in "$@"; do
  case "$arg" in
    --slug) SLUG="${2:?}"; shift 2 ;;
    --name) DISPLAY_NAME="${2:?}"; shift 2 ;;
    --skip-console) SKIP_CONSOLE=1 ;;
    --skip-ui) SKIP_UI=1 ;;
    -h|--help)
      sed -n '2,12p' "$0"
      exit 0
      ;;
  esac
done

HSM_CONSOLE_PORT="${HSM_CONSOLE_PORT:-3847}"
HSM_COMPANY_CONSOLE_PORT="${HSM_COMPANY_CONSOLE_PORT:-3050}"
DOCKER_DB_URL="postgres://hsm:hsm@127.0.0.1:55432/hsm_company_os"
CONSOLE_ORIGIN="http://127.0.0.1:${HSM_CONSOLE_PORT}"

gen_token() {
  if command -v openssl &>/dev/null; then
    openssl rand -hex 24
  else
    python3 -c 'import secrets; print(secrets.token_hex(24))'
  fi
}

echo "== HSM-II bootstrap =="

# ── Postgres ─────────────────────────────────────────────────────────────────
if [[ -z "${HSM_COMPANY_OS_DATABASE_URL:-}" ]]; then
  echo "→ Starting Docker Postgres (scripts/company_os_postgres.sh up)…"
  bash "$ROOT/scripts/company_os_postgres.sh" up
  export HSM_COMPANY_OS_DATABASE_URL="$DOCKER_DB_URL"
else
  echo "→ Using existing HSM_COMPANY_OS_DATABASE_URL"
fi

# ── Tokens / .env ────────────────────────────────────────────────────────────
API_TOKEN="${HSM_COMPANY_API_BEARER_TOKEN:-${HSM_COMPANY_API_TOKEN:-}}"
if [[ -z "$API_TOKEN" ]]; then
  API_TOKEN="$(gen_token)"
fi

ENV_FILE="$ROOT/.env"
touch "$ENV_FILE"
upsert_env() {
  local key="$1" val="$2"
  if grep -q "^${key}=" "$ENV_FILE" 2>/dev/null; then
    if [[ "$(uname)" == Darwin ]]; then
      sed -i '' "s|^${key}=.*|${key}=${val}|" "$ENV_FILE"
    else
      sed -i "s|^${key}=.*|${key}=${val}|" "$ENV_FILE"
    fi
  else
    echo "${key}=${val}" >>"$ENV_FILE"
  fi
}

upsert_env HSM_COMPANY_OS_DATABASE_URL "$HSM_COMPANY_OS_DATABASE_URL"
upsert_env HSM_COMPANY_API_BEARER_TOKEN "$API_TOKEN"
upsert_env HSM_CONSOLE_PORT "$HSM_CONSOLE_PORT"
upsert_env HSM_COMPANY_CONSOLE_PORT "$HSM_COMPANY_CONSOLE_PORT"

set -a
# shellcheck disable=SC1091
source "$ENV_FILE"
set +a

echo "→ Wrote the Company API transport token to .env"

# ── Build console API ────────────────────────────────────────────────────────
if [[ "$SKIP_CONSOLE" -eq 0 ]]; then
  echo "→ Building hsm_console (debug)…"
  bash "$ROOT/scripts/cargo-reliable.sh" build --bin hsm_console 2>&1 | tail -5

  if lsof -i ":${HSM_CONSOLE_PORT}" -sTCP:LISTEN &>/dev/null; then
    echo "→ Port ${HSM_CONSOLE_PORT} already in use — assuming hsm_console is running"
  else
    echo "→ Starting hsm_console on ${CONSOLE_ORIGIN}…"
    HSM_COMPANY_OS_DATABASE_URL="$HSM_COMPANY_OS_DATABASE_URL" \
      HSM_COMPANY_API_BEARER_TOKEN="$API_TOKEN" \
      ./target/debug/hsm_console &
    HSM_PID=$!
    trap 'kill "$HSM_PID" 2>/dev/null || true' EXIT
    for i in $(seq 1 60); do
      if curl -sf "${CONSOLE_ORIGIN}/api/company/health" >/dev/null 2>&1; then
        break
      fi
      sleep 1
    done
  fi
fi

# ── Create company ───────────────────────────────────────────────────────────
COMPANY_ID=""
if curl -sf "${CONSOLE_ORIGIN}/api/company/health" >/dev/null 2>&1; then
  echo "→ Creating company slug=${SLUG}…"
  RESP="$(curl -sf -X POST "${CONSOLE_ORIGIN}/api/company/companies" \
    -H "Authorization: Bearer ${API_TOKEN}" \
    -H "Content-Type: application/json" \
    -d "{\"slug\":\"${SLUG}\",\"display_name\":\"${DISPLAY_NAME}\"}" 2>/dev/null || true)"
  if [[ -n "$RESP" ]]; then
    COMPANY_ID="$(printf '%s' "$RESP" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("company",{}).get("id",""))' 2>/dev/null || true)"
  fi
  if [[ -z "$COMPANY_ID" ]]; then
    COMPANY_ID="$(curl -sf "${CONSOLE_ORIGIN}/api/company/companies" \
      -H "Authorization: Bearer ${API_TOKEN}" | python3 -c "
import json,sys
d=json.load(sys.stdin)
for c in d.get('companies',[]):
  if c.get('slug')=='${SLUG}':
    print(c['id']); break
" 2>/dev/null || true)"
  fi
fi

# ── Summary ───────────────────────────────────────────────────────────────────
echo ""
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo " Bootstrap complete"
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo ""
echo "  API:        ${CONSOLE_ORIGIN}"
echo "  API token:  ${API_TOKEN}"
if [[ -n "$COMPANY_ID" ]]; then
  echo "  company_id: ${COMPANY_ID}"
  echo ""
  echo "  Console URL (set company in header or query):"
  echo "    http://127.0.0.1:${HSM_COMPANY_CONSOLE_PORT}/workspace?company=${COMPANY_ID}"
  echo ""
  echo "  Before starting hsm_daemon, mint its identity-bound credential:"
  echo "    cargo run --bin hsm_daemon_credential -- mint ${COMPANY_ID} <device-id> <agent-ref>"
  echo "    # Store the show-once token as HSM_DAEMON_CREDENTIAL."
else
  echo "  company_id: (create via console or POST /api/company/companies)"
fi
echo ""
if [[ "$SKIP_UI" -eq 0 ]]; then
  echo "  Next (separate terminal):"
  echo "    cd web/company-console && npm install && npm run dev"
  echo "    # or: bash scripts/company-os-up.sh"
  echo ""
  echo "  Docs: docs/QUICKSTART.md"
fi
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
