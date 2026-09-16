#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

DATABASE_URL="${HSM_COMPANY_OS_DATABASE_URL:-${DATABASE_URL:-}}"
if [[ -z "$DATABASE_URL" ]]; then
  echo "error: set HSM_COMPANY_OS_DATABASE_URL or DATABASE_URL" >&2
  exit 2
fi

psql "$DATABASE_URL" -X -v ON_ERROR_STOP=1 -Atq <<'SQL' |
SELECT count(*)
  FROM public.agent_runs_stored AS run
  LEFT JOIN LATERAL (
        SELECT event.event_type, event.snapshot
          FROM public.company_run_lifecycle_events AS event
         WHERE event.company_id = run.company_id
           AND event.run_id = run.id
         ORDER BY event.aggregate_version DESC
         LIMIT 1
       ) AS last_event ON TRUE
 WHERE COALESCE(last_event.event_type, '') <> 'run_deleted.v1'
   AND (
        last_event.snapshot IS NULL
        OR public.company_run_snapshot_normalize(last_event.snapshot)
           IS DISTINCT FROM public.company_run_snapshot_normalize(to_jsonb(run))
   );
SQL
awk '
  NF {
    print "run_ledger_drift_count=" $1
    found=1
    if ($1 != 0) exit 1
  }
  END { if (!found) exit 1 }
'
