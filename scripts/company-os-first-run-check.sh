#!/usr/bin/env bash
# First-run contract for a fresh Company OS install.
#
#   bash scripts/company-os-first-run-check.sh [--dir ~/.hsm-ii]
#
# "It starts" is not the claim worth making. This asserts the install can do the
# thing it exists to do: authenticate a principal, admit a governed mutation,
# and show that mutation on an independent read. It also asserts the negative —
# that an unauthenticated mutation is refused — because an install that accepts
# anonymous writes is worse than one that does not start.
set -euo pipefail

INSTALL_DIR="${HSMII_INSTALL_DIR:-$HOME/.hsm-ii}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dir) INSTALL_DIR="${2:?missing value for --dir}"; shift 2 ;;
    -h|--help) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 1 ;;
  esac
done

ENV_FILE="$INSTALL_DIR/.env"
[[ -f "$ENV_FILE" ]] || { echo "no install at $INSTALL_DIR" >&2; exit 1; }

env_value() { grep "^$1=" "$ENV_FILE" | head -1 | cut -d= -f2-; }

API_PORT="$(env_value COMPANY_OS_API_PORT)"
CONSOLE_PORT="$(env_value COMPANY_OS_CONSOLE_PORT)"
TOKEN="$(env_value COMPANY_OS_API_TOKEN)"
API="http://127.0.0.1:${API_PORT:-3847}"
CONSOLE="http://127.0.0.1:${CONSOLE_PORT:-3050}"

failures=0
pass() { printf '  ok    %s\n' "$1"; }
fail() { printf '  FAIL  %s\n' "$1" >&2; failures=$((failures + 1)); }

# 1 — Postgres is actually wired, not merely "the process is up". The health
# endpoint answers 200 with postgres_configured=false when the ledger is absent,
# so a bare 200 proves nothing.
health="$(curl -fsS "$API/api/company/health" 2>/dev/null || true)"
if [[ -z "$health" ]]; then
  fail "health endpoint did not answer"
else
  case "$health" in
    *'"postgres_configured":true'*) pass "postgres configured" ;;
    *) fail "postgres not configured (health: $health)" ;;
  esac
  case "$health" in
    *'"postgres_ok":true'*) pass "postgres reachable" ;;
    *) fail "postgres not reachable (health: $health)" ;;
  esac
  if [[ "$(env_value COMPANY_OS_PROFILE)" == "companion" ]]; then
    case "$health" in
      *'"execute_worker":false'*) pass "companion native model execution disabled" ;;
      *) fail "companion health still advertises native model execution" ;;
    esac
    case "$health" in
      *'"llm_providers":[]'*) pass "companion selects no Company OS model provider" ;;
      *) fail "companion health still selects a Company OS model provider" ;;
    esac
  fi
fi

# 2 — The negative. A mutation without a principal must be refused.
slug="first-run-$(date +%s)"
anon_status="$(curl -s -o /dev/null -w '%{http_code}' \
  -X POST "$API/api/company/companies" \
  -H 'Content-Type: application/json' \
  -d "{\"slug\":\"$slug-anon\",\"display_name\":\"First Run Anon\"}" || true)"
case "$anon_status" in
  401|403) pass "unauthenticated mutation refused ($anon_status)" ;;
  *) fail "unauthenticated mutation returned $anon_status — expected 401/403" ;;
esac

# 3 — The governed mutation itself.
created="$(curl -s -X POST "$API/api/company/companies" \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d "{\"slug\":\"$slug\",\"display_name\":\"First Run Check\"}" || true)"
if [[ "$created" == *'"id"'* ]]; then
  pass "governed mutation admitted"
else
  fail "could not create a company (response: ${created:-<empty>})"
fi

# 4 — Independent readback. A successful write response is not evidence the row
# is durable; the list endpoint reads through a different query path.
listed="$(curl -s -H "Authorization: Bearer $TOKEN" "$API/api/company/companies" || true)"
if [[ "$listed" == *"$slug"* ]]; then
  pass "mutation visible on independent read"
else
  fail "created company is absent from GET /api/company/companies"
fi

# 5 — The console is the surface a person actually opens.
if curl -fsS -o /dev/null "$CONSOLE/" 2>/dev/null; then
  pass "console serving on $CONSOLE"
else
  fail "console did not answer on $CONSOLE"
fi

# 6 — Six distinct LOGIN principals. Startup validates this, but assert it here
# too: a single shared credential is the failure this whole layout prevents.
if command -v docker >/dev/null 2>&1; then
  lane_count="$(docker compose \
    --project-directory "$INSTALL_DIR" \
    -f "$INSTALL_DIR/docker-compose.company-os.yml" \
    exec -T postgres psql -U "$(env_value COMPANY_OS_SUPERUSER)" -d "$(env_value COMPANY_OS_DATABASE)" -tAc \
    "SELECT count(*) FROM pg_roles WHERE rolcanlogin AND NOT rolinherit AND rolname IN ('company_migration_login','company_runtime_login','company_executor_login','company_reconciler_login','company_readonly_login','company_human_exchange_login')" \
    2>/dev/null | tr -d '[:space:]')"
  if [[ "$lane_count" == "6" ]]; then
    pass "six NOINHERIT lane principals provisioned"
  else
    fail "expected 6 NOINHERIT lane principals, found '${lane_count:-none}'"
  fi
fi

echo
if (( failures > 0 )); then
  echo "first-run check: $failures failed" >&2
  exit 1
fi
echo "first-run check: passed"
