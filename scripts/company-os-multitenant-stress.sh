#!/usr/bin/env bash
# Bounded multi-tenant API stress and authority-isolation proof (Bash 3.2 compatible).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DB_URL="${HSM_COMPANY_OS_DATABASE_URL:-postgres://hsm:hsm@127.0.0.1:55432/hsm_company_os}"
API_URL="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
BEARER="${HSM_COMPANY_API_BEARER_TOKEN:-}"
TENANTS="${HSM_STRESS_TENANTS:-20}"
CONCURRENCY="${HSM_STRESS_CONCURRENCY:-8}"
ROWS_PER_TENANT="${HSM_STRESS_ROWS_PER_TENANT:-25}"
RUN_ID="stress_$(date +%s)_${RANDOM}"
TMP_DIR="$(mktemp -d)"
EVIDENCE_DIR="${HSM_STRESS_EVIDENCE_DIR:-$ROOT/runs/company-os-stress/$RUN_ID}"
TENANT_FILE="$TMP_DIR/tenants"
JOB_FILE="$TMP_DIR/jobs"

for value in "$TENANTS" "$CONCURRENCY" "$ROWS_PER_TENANT"; do
  [[ "$value" =~ ^[1-9][0-9]*$ ]] || { echo "stress bounds must be positive integers" >&2; exit 2; }
done
(( TENANTS <= 200 && CONCURRENCY <= 64 && ROWS_PER_TENANT <= 500 )) || {
  echo "refusing unbounded stress run (max tenants=200 concurrency=64 rows=500)" >&2; exit 2;
}
(( TENANTS < 2 )) && { echo "tenant isolation proof requires at least 2 tenants" >&2; exit 2; }
[[ -n "$BEARER" ]] || { echo "HSM_COMPANY_API_BEARER_TOKEN is required" >&2; exit 2; }
for tool in curl node psql xargs; do command -v "$tool" >/dev/null || { echo "$tool is required" >&2; exit 1; }; done
chmod 700 "$TMP_DIR"
mkdir -p "$EVIDENCE_DIR"; chmod 700 "$EVIDENCE_DIR"

cleanup() {
  local prior_status="$1" cleanup_status=0 company_id token
  trap - EXIT
  if [[ -f "$TENANT_FILE" ]]; then
    while read -r company_id token; do
      [[ -z "$company_id" ]] && continue
      if [[ ! "$company_id" =~ ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-5][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$ ]]; then
        echo "cleanup failed: unsafe non-UUID company id in run ledger" >&2
        cleanup_status=1
        continue
      fi
      psql "$DB_URL" -v ON_ERROR_STOP=1 -v company_id="$company_id" \
        -c "DELETE FROM companies WHERE id=:'company_id'::uuid" >/dev/null 2>&1 || cleanup_status=1
    done <"$TENANT_FILE"
  fi
  rm -rf "$TMP_DIR"
  if (( cleanup_status != 0 )); then echo "cleanup failed: one or more stress tenants remain" >&2; fi
  if (( prior_status != 0 )); then exit "$prior_status"; fi
  exit "$cleanup_status"
}
trap 'cleanup $?' EXIT

capture_db_evidence() {
  local phase="$1" output="$2"
  psql "$DB_URL" -At -v ON_ERROR_STOP=1 -v phase="$phase" -c \
    "SELECT json_build_object(
       'phase', :'phase', 'captured_at', clock_timestamp(),
       'numbackends', stats.numbackends, 'xact_commit', stats.xact_commit,
       'xact_rollback', stats.xact_rollback, 'deadlocks', stats.deadlocks,
       'conflicts', stats.conflicts,
       'active_sessions', count(*) FILTER (WHERE activity.state='active'),
       'idle_sessions', count(*) FILTER (WHERE activity.state='idle'),
       'waiting_sessions', count(*) FILTER (WHERE activity.wait_event IS NOT NULL),
       'ungranted_locks', (SELECT count(*) FROM pg_locks WHERE NOT granted))
     FROM pg_stat_database stats
     LEFT JOIN pg_stat_activity activity ON activity.datid=stats.datid
     WHERE stats.datname=current_database()
     GROUP BY stats.numbackends,stats.xact_commit,stats.xact_rollback,stats.deadlocks,stats.conflicts" >"$output"
}

echo "multi-tenant API stress: tenants=$TENANTS concurrency=$CONCURRENCY rows=$ROWS_PER_TENANT"
: >"$TENANT_FILE"; : >"$JOB_FILE"
bash "$ROOT/scripts/company-os-pool-capacity-check.sh" >"$EVIDENCE_DIR/pool-capacity.txt"
capture_db_evidence before "$EVIDENCE_DIR/contention-before.json"
for tenant in $(seq 1 "$TENANTS"); do
  slug="${RUN_ID}_${tenant}"
  response=$(curl -fsS -X POST "$API_URL/api/company/companies" \
    -H "Authorization: Bearer $BEARER" -H "content-type: application/json" \
    --data "{\"slug\":\"$slug\",\"display_name\":\"$slug\"}")
  parsed=$(printf '%s' "$response" | node -e '
    let s=""; process.stdin.on("data",d=>s+=d).on("end",()=>{
      const v=JSON.parse(s); const id=v.company?.id; const token=v.bootstrap?.governance?.principal_token;
      if(!id||!token) process.exit(2); process.stdout.write(`${id} ${token}`);
    });')
  printf '%s\n' "$parsed" >>"$TENANT_FILE"
  company_id=${parsed%% *}; token=${parsed#* }
  [[ "$company_id" =~ ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-5][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$ ]] || { echo "API returned an unsafe non-UUID company id" >&2; exit 1; }
  for row in $(seq 1 "$ROWS_PER_TENANT"); do printf '%s %s %s\n' "$company_id" "$token" "$row" >>"$JOB_FILE"; done
done

export API_URL BEARER RUN_ID
xargs -n 3 -P "$CONCURRENCY" sh -c '
  company_id=$1; token=$2; row=$3
  code=$(curl -sS -o /dev/null -w "%{http_code}" -X POST "$API_URL/api/company/companies/$company_id/tasks" \
    -H "Authorization: Bearer $BEARER" -H "x-hsm-principal-token: $token" \
    -H "x-hsm-principal-company-id: $company_id" -H "content-type: application/json" \
    --data "{\"title\":\"$RUN_ID-task-$row\"}")
  [ "$code" = 201 ] || { echo "task create failed: HTTP $code" >&2; exit 1; }
' _ <"$JOB_FILE"

first=$(sed -n '1p' "$TENANT_FILE"); second=$(sed -n '2p' "$TENANT_FILE")
first_token=${first#* }; second_company=${second%% *}
cross_code=$(curl -sS -o /dev/null -w "%{http_code}" -X POST "$API_URL/api/company/companies/$second_company/tasks" \
  -H "Authorization: Bearer $BEARER" -H "x-hsm-principal-token: $first_token" \
  -H "x-hsm-principal-company-id: $second_company" -H "content-type: application/json" \
  --data '{"title":"cross-tenant-write-must-fail"}')
[[ "$cross_code" == "403" ]] || { echo "tenant isolation failed: cross-tenant mutation returned HTTP $cross_code" >&2; exit 1; }

actual=$(psql "$DB_URL" -tAc "SELECT count(*) FROM tasks t JOIN companies c ON c.id=t.company_id WHERE c.slug LIKE '${RUN_ID}_%'" | tr -d ' ')
expected=$((TENANTS * ROWS_PER_TENANT))
[[ "$actual" == "$expected" ]] || { echo "row loss: expected=$expected actual=$actual" >&2; exit 1; }
capture_db_evidence after "$EVIDENCE_DIR/contention-after.json"
printf 'run_id=%s\ntenants=%s\nconcurrency=%s\nrows_per_tenant=%s\ngoverned_writes=%s\ncross_tenant_http=%s\n' \
  "$RUN_ID" "$TENANTS" "$CONCURRENCY" "$ROWS_PER_TENANT" "$actual" "$cross_code" >"$EVIDENCE_DIR/result.txt"
echo "PASS: $actual governed writes; cross-tenant principal mutation denied; pool/contention evidence=$EVIDENCE_DIR"
