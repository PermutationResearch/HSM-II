#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

MODE="${1:---report}"
if [[ "$MODE" != "--report" && "$MODE" != "--check" ]]; then
  echo "usage: $0 [--report|--check]" >&2
  exit 2
fi

DATABASE_URL="${HSM_COMPANY_OS_DATABASE_URL:-${DATABASE_URL:-}}"
if [[ -z "$DATABASE_URL" ]]; then
  echo "error: set HSM_COMPANY_OS_DATABASE_URL or DATABASE_URL" >&2
  exit 2
fi

# The output is intentionally line-oriented rather than a composite score.
# Each facet retains its own population and promotion policy:
#   gate     -- eligible to fail --check now
#   triage   -- visible evidence, not yet release authority
#   research -- observer coverage is not yet decision-safe
psql "$DATABASE_URL" -X -v ON_ERROR_STOP=1 -At -F $'\t' <<'SQL' |
WITH classified_runs AS (
    SELECT
        run.external_system AS writer_lane,
        CASE
            WHEN run.meta->>'task_lifecycle_authority' = 'none' THEN 'observational'
            ELSE 'canonical'
        END AS authority,
        CASE
            WHEN run.started_at < TIMESTAMPTZ '2026-07-14 00:00:00+00' THEN 'pre_generation'
            WHEN run.started_at < TIMESTAMPTZ '2026-07-17 00:00:00+00' THEN 'generation_pre_lease'
            WHEN run.started_at < TIMESTAMPTZ '2026-07-26 00:00:00+00' THEN 'lease_pre_guard'
            ELSE 'guarded'
        END AS schema_era,
        CASE
            WHEN NULLIF(btrim(run.meta->>'dispatch_generation'), '') IS NULL THEN 'without_generation'
            ELSE 'with_generation'
        END AS generation_presence
    FROM public.agent_runs_stored AS run
)
SELECT
    'population', writer_lane, authority, schema_era, generation_presence, count(*)::text
FROM classified_runs
GROUP BY writer_lane, authority, schema_era, generation_presence
ORDER BY authority, writer_lane, schema_era, generation_presence;

WITH runs AS (
    SELECT
        run.*,
        NULLIF(btrim(run.meta->>'dispatch_generation'), '') AS dispatch_generation,
        COALESCE(run.meta->>'task_lifecycle_authority', 'canonical') <> 'none' AS is_canonical
    FROM public.agent_runs_stored AS run
),
terminal_runs AS (
    SELECT *
    FROM runs
    WHERE status IN ('waiting', 'success', 'error', 'cancelled')
),
terminal_receipts AS (
    SELECT
        event.id,
        event.company_id,
        event.task_id,
        event.event_type,
        event.payload,
        NULLIF(btrim(event.payload->>'run_id'), '') AS run_id,
        NULLIF(btrim(event.payload->>'dispatch_generation'), '') AS dispatch_generation,
        NULLIF(btrim(event.payload->>'status'), '') AS status,
        NULLIF(btrim(event.payload->>'terminal_fingerprint'), '') AS terminal_fingerprint,
        NULLIF(btrim(event.payload->>'reason'), '') AS reason
    FROM public.task_events AS event
    WHERE event.event_type IN ('execution_complete', 'execution_dead_letter')
      AND NULLIF(btrim(event.payload->>'run_id'), '') IS NOT NULL
),
receipt_groups AS (
    SELECT
        company_id,
        run_id,
        dispatch_generation,
        count(*) AS receipt_count,
        count(DISTINCT status) AS status_count,
        count(DISTINCT terminal_fingerprint) AS fingerprint_count
    FROM terminal_receipts
    WHERE dispatch_generation IS NOT NULL
    GROUP BY company_id, run_id, dispatch_generation
),
eligible_terminal_runs AS (
    SELECT *
    FROM terminal_runs
    WHERE is_canonical
      AND dispatch_generation IS NOT NULL
      AND started_at >= TIMESTAMPTZ '2026-08-01 00:00:00+00'
),
snapshot_pairs AS (
    SELECT run.status, snapshot.run_status
    FROM runs AS run
    JOIN public.task_run_snapshots AS snapshot
      ON snapshot.company_id = run.company_id
     AND snapshot.run_id::text = run.id::text
     AND snapshot.dispatch_generation::text = run.dispatch_generation
),
checks AS (
    SELECT
        'U_RECEIPT_CONFLICTS' AS check_id,
        'gate' AS policy,
        count(*) FILTER (
            WHERE status_count > 1 OR fingerprint_count > 1
        )::bigint AS violations,
        count(*)::bigint AS population
    FROM receipt_groups

    UNION ALL

    SELECT
        'U_RECEIPT_CHAIN_INVALID',
        'gate',
        count(*) FILTER (WHERE NOT verification.valid)::bigint,
        count(*)::bigint
    FROM public.companies AS company
    CROSS JOIN LATERAL public.company_verify_terminal_receipt_chain(company.id) AS verification

    UNION ALL

    SELECT
        'I1_STATUS_FINISHED_AT',
        'triage',
        count(*) FILTER (
            WHERE (status IN ('waiting', 'success', 'error', 'cancelled'))
                  IS DISTINCT FROM (finished_at IS NOT NULL)
        )::bigint,
        count(*)::bigint
    FROM runs

    UNION ALL

    SELECT
        'L_OWNERLESS_RUNNING',
        'triage',
        count(*) FILTER (
            WHERE status = 'running'
              AND (
                    (worker_lease_expires_at IS NULL AND started_at < now() - interval '24 hours')
                    OR worker_lease_expires_at < now() - interval '15 minutes'
                  )
        )::bigint,
        count(*)::bigint
    FROM runs
    WHERE is_canonical AND dispatch_generation IS NOT NULL

    UNION ALL

    SELECT
        'R_TERMINAL_WITHOUT_RECEIPT',
        'triage',
        count(*) FILTER (
            WHERE NOT EXISTS (
                SELECT 1
                FROM terminal_receipts AS receipt
                WHERE receipt.company_id = run.company_id
                  AND receipt.run_id = run.id::text
                  AND receipt.dispatch_generation = run.dispatch_generation
            )
        )::bigint,
        count(*)::bigint
    FROM eligible_terminal_runs AS run

    UNION ALL

    SELECT
        'R_ORPHAN_RECEIPT',
        'triage',
        count(*) FILTER (
            WHERE receipt.dispatch_generation IS NOT NULL
              AND NOT EXISTS (
                  SELECT 1
                  FROM terminal_runs AS run
                  WHERE run.company_id = receipt.company_id
                    AND run.id::text = receipt.run_id
                    AND run.dispatch_generation = receipt.dispatch_generation
              )
        )::bigint,
        count(*) FILTER (WHERE receipt.dispatch_generation IS NOT NULL)::bigint
    FROM terminal_receipts AS receipt

    UNION ALL

    SELECT
        'R_NON_SUCCESS_REASON_MISSING',
        'triage',
        count(*) FILTER (
            WHERE reason IS NULL
               OR reason = 'unspecified native worker error (no failure reason was captured)'
        )::bigint,
        count(*)::bigint
    FROM terminal_receipts
    WHERE status IN ('waiting', 'error', 'cancelled')

    UNION ALL

    SELECT
        'F_SNAPSHOT_DISAGREEMENT',
        'research',
        count(*) FILTER (
            WHERE run_status IS DISTINCT FROM
                  CASE WHEN status = 'cancelled' THEN 'error' ELSE status END
        )::bigint,
        count(*)::bigint
    FROM snapshot_pairs
)
SELECT 'check', check_id, policy, violations::text, population::text
FROM checks
ORDER BY check_id;
SQL
awk -v mode="${MODE#--}" '
BEGIN {
  FS="\t"
  found=0
  gate_failed=0
  print "tsi_mode=" mode
}
$1 == "population" {
  found=1
  printf "tsi_population writer_lane=%s authority=%s schema_era=%s generation=%s count=%s\n", $2, $3, $4, $5, $6
  next
}
$1 == "check" {
  found=1
  status=($5 == 0 ? "no_data" : ($4 == 0 ? "pass" : "fail"))
  printf "tsi_check=%s policy=%s status=%s violations=%s population=%s\n", $2, $3, status, $4, $5
  if (mode == "check" && $3 == "gate" && ($4 != 0 || $5 == 0)) gate_failed=1
  next
}
NF {
  printf "error: unexpected terminal settlement audit row: %s\n", $0 > "/dev/stderr"
  malformed=1
}
END {
  if (!found) {
    print "error: terminal settlement audit returned no rows" > "/dev/stderr"
    exit 2
  }
  if (malformed) exit 2
  if (gate_failed) exit 1
}
'
