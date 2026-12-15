#!/usr/bin/env bash
# Exercise the production read query in a private, disposable PostgreSQL cluster.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
if [[ -n "${HSM_TEST_PG_BIN:-}" ]]; then
  export PATH="$HSM_TEST_PG_BIN:$PATH"
fi
base="$(mktemp -d "${TMPDIR:-/tmp}/omp-history.XXXXXX")"
cleanup() {
  if [[ -e "$base/pg/postmaster.pid" ]]; then
    pg_ctl -D "$base/pg" -m fast -w stop >/dev/null || return 1
  fi
  rm -rf -- "$base"
}
trap cleanup EXIT
initdb --no-locale -E UTF8 -D "$base/pg" -A trust > "$base/init"
pg_ctl -D "$base/pg" -l "$base/pglog" -o "-h '' -k '$base' -p 55432" -w start
{
cat <<'SQL'
CREATE TABLE tasks(id uuid,company_id uuid,project_id uuid,task_type_key text);
CREATE TABLE agent_runs(id uuid,company_id uuid,task_id uuid,status text,external_system text,finished_at timestamptz,meta jsonb);
CREATE TABLE company_eval_runs(company_id uuid,id uuid,passed bool,scorer_version text,dataset_content_hash text,summary jsonb);
CREATE TABLE company_run_quality_verdicts(id uuid,company_id uuid,run_id uuid,eval_run_id uuid,recorded_at timestamptz,verdict_state text,evaluator text,expires_at timestamptz,scorer_version text,dataset_content_hash text);
CREATE TABLE run_feedback_events(company_id uuid,run_id uuid,kind text,created_at timestamptz);
CREATE TABLE run_execution_events(company_id uuid,run_id uuid,event_type text,error_code text,effective_model text,duration_ms int,cost_usd float8);
CREATE FUNCTION company_eval_dataset_content_hash(uuid) RETURNS text LANGUAGE sql AS $$ SELECT 'current' $$;
INSERT INTO tasks SELECT md5(i::text)::uuid, md5((i/5)::text)::uuid, md5('p')::uuid, CASE WHEN i=4 THEN 'other' ELSE 'finance' END FROM generate_series(1,6)i;
INSERT INTO agent_runs SELECT t.id,t.company_id,t.id,'success','zeron-desktop',now()+row_number() over(order by t.id)*interval '1 ms','{"provider":"omp","model":"pinned"}' FROM tasks t;
INSERT INTO company_eval_runs SELECT company_id,id,true,'v1','current',jsonb_build_object('subject',jsonb_build_object('kind','agent_run','run_id',id)) FROM agent_runs;
INSERT INTO company_run_quality_verdicts SELECT id,company_id,id,id,now(),'pass','reviewer',now()+interval '1 hour','v1','current' FROM agent_runs;
INSERT INTO run_execution_events SELECT company_id,id,'runtime_turn_completed',NULL,'pinned',140,0.125 FROM agent_runs;
CREATE FUNCTION history(uuid,uuid) RETURNS jsonb LANGUAGE sql AS $history$
SQL
cat "$root/src/company_os/http_tasks/omp_history.sql"
cat <<'SQL'
$history$;
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid:=md5('1')::uuid; h jsonb;
BEGIN
h:=history(c,t)->0;
RAISE NOTICE 'company-scoped baseline %',h;
ASSERT (h->>'wins')::int=3 AND (h->>'mean_ms')::numeric=140 AND (h->>'mean_usd')::float8=0.125;
ASSERT history(md5('1')::uuid,t)='[]'::jsonb;
UPDATE agent_runs SET finished_at=now()-interval '2 seconds' WHERE id=t;
INSERT INTO run_feedback_events VALUES(c,t,'correction',now()+interval '1 second');
h:=history(c,t)->0;
ASSERT (h->>'wins')::int=2 AND (h->>'failures')::int=1 AND (h->>'last_failed')::bool;
UPDATE company_eval_runs SET dataset_content_hash='stale' WHERE id=md5('2')::uuid;
UPDATE run_execution_events SET cost_usd=NULL WHERE run_id=md5('3')::uuid;
h:=history(c,t)->0;
ASSERT (h->>'wins')::int=1 AND h->>'mean_usd' IS NULL;
UPDATE run_execution_events SET event_type='runtime_turn_failed' WHERE run_id=md5('3')::uuid;
h:=history(c,t)->0;
ASSERT (h->>'wins')::int=0 AND (h->>'failures')::int=2;
RAISE NOTICE 'verified corrections, stale dataset, failed turn, missing cost and tenant isolation';
UPDATE run_execution_events SET event_type='runtime_turn_completed' WHERE run_id=md5('3')::uuid;
UPDATE company_run_quality_verdicts SET evaluator='live_scoring' WHERE run_id=md5('3')::uuid;
ASSERT (history(c,t)->0->>'wins')::int=0;
UPDATE company_run_quality_verdicts SET evaluator='reviewer',expires_at=now()-interval '1 hour';
ASSERT (history(c,t)->0->>'wins')::int=0;
END $$;
SQL
} | psql -X -v ON_ERROR_STOP=1 -q -h "$base" -p 55432 postgres
