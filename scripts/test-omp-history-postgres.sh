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
CREATE TABLE governance_events(company_id uuid,origin text,subject_type text,action text,payload jsonb,subject_id text);
CREATE TABLE tasks(id uuid,company_id uuid,project_id uuid,task_type_key text);
CREATE TABLE agent_runs(id uuid,company_id uuid,task_id uuid,status text,external_system text,finished_at timestamptz,meta jsonb);
CREATE TABLE company_eval_packs(company_id uuid,label text,scorer text,threshold numeric,enabled bool);
CREATE TABLE company_eval_runs(company_id uuid,id uuid,passed bool,scorer_version text,dataset_content_hash text,summary jsonb,
  candidate text,n_tasks int,mean_score numeric,pass_threshold numeric);
CREATE TABLE company_run_quality_verdicts(id uuid,company_id uuid,run_id uuid,eval_run_id uuid,recorded_at timestamptz,verdict_state text,evaluator text,expires_at timestamptz,scorer_version text,dataset_content_hash text);
CREATE TABLE run_feedback_events(company_id uuid,run_id uuid,kind text,created_at timestamptz);
CREATE TABLE run_execution_events(company_id uuid,run_id uuid,event_type text,error_code text,effective_model text,duration_ms int,cost_usd float8);
CREATE FUNCTION company_eval_dataset_content_hash(uuid) RETURNS text LANGUAGE sql AS $$ SELECT 'current' $$;
INSERT INTO tasks SELECT md5(i::text)::uuid, md5((i/5)::text)::uuid, md5('p')::uuid, CASE WHEN i=4 THEN 'other' ELSE 'finance' END FROM generate_series(1,6)i;
INSERT INTO agent_runs SELECT t.id,t.company_id,t.id,'success','zeron-desktop',now()+row_number() over(order by t.id)*interval '1 ms','{"provider":"omp","model":"pinned"}' FROM tasks t;
INSERT INTO company_eval_packs VALUES(md5('0')::uuid,'invoice','task_state',0.8,true);
INSERT INTO company_eval_runs
SELECT company_id,id,true,'v1','current',
       jsonb_build_object('subject',jsonb_build_object('kind','agent_run','run_id',id),
                          'evaluation_kind','business_quality','task_label','invoice','scorer','task_state'),
       'independent-fixture',1,0.9,0.75 FROM agent_runs;
INSERT INTO company_run_quality_verdicts SELECT id,company_id,id,id,now(),'pass','reviewer',now()+interval '1 hour','v1','current' FROM agent_runs;
INSERT INTO run_execution_events SELECT company_id,id,'runtime_turn_completed',NULL,'pinned',140,0.125 FROM agent_runs;
ALTER TABLE tasks ADD COLUMN state text DEFAULT 'done',
  ADD COLUMN terminal_run_id uuid, ADD COLUMN terminal_generation bigint DEFAULT 1;
UPDATE tasks SET terminal_run_id=id;
CREATE TABLE company_terminal_receipts(
  id uuid,company_id uuid,sequence bigint,task_id uuid,run_id uuid,terminal_generation bigint,
  terminal_state text,receipt_kind text,previous_hash text,receipt_hash text,payload jsonb);
CREATE FUNCTION app_current_company_id() RETURNS uuid LANGUAGE sql AS $$ SELECT md5('0')::uuid $$;
SQL
# Load the actual hash and chain verifier so a corrupt prefix fails for the same reason as in production.
sed -n '/^CREATE OR REPLACE FUNCTION company_terminal_receipt_hash(/,/^$/p' \
  "$root/migrations/20260728010000__company_ledger_roles_and_terminal_receipts.sql"
sed -n '/^CREATE OR REPLACE FUNCTION company_flywheel_verify_terminal_receipt_prefix(/,/^END \$\$;/p' \
  "$root/migrations/20260728070000__flywheel_exploration_outcome_lineage.sql"
cat <<'SQL'
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid; previous text:=repeat('0',64); digest text;
BEGIN
FOR i IN 1..3 LOOP
  t:=md5(i::text)::uuid;
  digest:=company_terminal_receipt_hash(t,c,i,t,t,1,'done','terminal_settled',previous,'{}');
  INSERT INTO company_terminal_receipts VALUES(t,c,i,t,t,1,'done','terminal_settled',previous,digest,'{}');
  previous:=digest;
END LOOP;
END $$;
CREATE FUNCTION history(uuid,uuid) RETURNS jsonb LANGUAGE sql AS $history$
SQL
cat "$root/src/company_os/http_tasks/omp_history.sql"
cat <<'SQL'
$history$;
-- The evidence window follows feedback time as well as completion time.
BEGIN;
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid:=md5('1')::uuid; h jsonb;
BEGIN
UPDATE agent_runs SET finished_at=now()-interval '1 day';
UPDATE agent_runs SET finished_at=now()-interval '9 days' WHERE id=t;
INSERT INTO run_feedback_events VALUES
  (c,t,'correction',now()-interval '8 days'),(c,t,'praise',now()),
  (gen_random_uuid(),t,'blocker',now());
h:=history(c,t)->0;
ASSERT (h->>'wins')::int=2 AND (h->>'failures')::int=0, 'expired or foreign feedback revived an old run';
INSERT INTO run_feedback_events VALUES(c,t,'correction',now()),(c,t,'blocker',now());
h:=history(c,t)->0;
ASSERT (h->>'wins')::int=2 AND (h->>'failures')::int=1 AND (h->>'last_failed')::boolean,
       'fresh feedback on an old run must suspend reuse exactly once';
END $$;
ROLLBACK;

BEGIN;
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid:=md5('1')::uuid; h jsonb;
BEGIN
UPDATE agent_runs SET finished_at=now()-interval '1 hour';
UPDATE agent_runs SET finished_at=now()-interval '2 days' WHERE id=t;
INSERT INTO agent_runs
SELECT gen_random_uuid(),c,t,'success','zeron-desktop',now()-interval '1 day',
       '{"provider":"omp","model":"pinned"}'::jsonb FROM generate_series(1,100);
INSERT INTO run_feedback_events VALUES(c,t,'correction',now());
h:=history(c,t)->0;
ASSERT (h->>'wins')::int=2 AND (h->>'failures')::int=1 AND (h->>'last_failed')::boolean,
       'the 100-run cutoff hid a newer correction';
END $$;
ROLLBACK;

BEGIN;
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid:=md5('1')::uuid; h jsonb;
BEGIN
UPDATE tasks SET terminal_run_id=gen_random_uuid() WHERE id=t;
UPDATE tasks SET terminal_generation=2 WHERE id=md5('2')::uuid;
UPDATE tasks SET state='in_progress' WHERE id=md5('3')::uuid;
h:=history(c,t)->0;
ASSERT (h->>'wins')::int=0 AND (h->>'failures')::int=0, 'wrong run, superseded generation or reopened task earned a win';
INSERT INTO run_feedback_events VALUES(c,t,'blocker',now());
ASSERT (history(c,t)->0->>'failures')::int=1, 'settlement check suppressed negative evidence';
END $$;
ROLLBACK;
BEGIN;
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid:=md5('1')::uuid;
BEGIN
UPDATE company_terminal_receipts SET payload='{"edited":true}' WHERE sequence=1;
ASSERT (history(c,t)->0->>'wins')::int=0, 'corrupted receipt chain earned a win';
DELETE FROM company_terminal_receipts;
ASSERT (history(c,t)->0->>'wins')::int=0, 'missing receipt earned a win';
END $$;
ROLLBACK;
BEGIN;
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid:=md5('1')::uuid; h jsonb;
BEGIN
UPDATE agent_runs SET finished_at=now()+interval '1 second' WHERE id=t;
INSERT INTO governance_events VALUES
(md5('foreign')::uuid,'system','run_capability_action','run_capability_action_settled',jsonb_build_object('run_id',t,'outcome','error')),
(c,'system','run_capability_action','run_capability_action_settled',jsonb_build_object('run_id',t,'outcome','success'));
ASSERT (history(c,t)->0->>'wins')::int=3, 'foreign failed action affected a successful run';
INSERT INTO governance_events VALUES
(c,'system','run_capability_action','run_capability_action_settled',jsonb_build_object('run_id',t,'outcome','error'));
h:=history(c,t)->0;
ASSERT (h->>'wins')::int=2 AND (h->>'failures')::int=1 AND (h->>'last_failed')::boolean,
       'failed action hidden by successful final turn';
END $$;
ROLLBACK;

-- One completed operation cannot cover a second outstanding authorization.
BEGIN;
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid:=md5('1')::uuid; h jsonb;
        allow_action text:='run_capability_action_allowed';
        settled text:='run_capability_action_settled';
        binding jsonb:=jsonb_build_object('run_id',t,'binding_digest','second');
        receipt jsonb:=binding||'{"outcome":"success"}';
BEGIN
INSERT INTO governance_events VALUES
(c,'system','run_capability_action',allow_action,binding,'pending'),
(c,'system','run_capability_action',settled,receipt,'different-action'),
(c,'system','run_capability_action',settled,receipt||'{"binding_digest":"different"}','pending'),
(c,'system','run_capability_action',settled,receipt||'{"run_id":"different"}','pending'),
(gen_random_uuid(),'system','run_capability_action',settled,receipt,'pending');
h:=history(c,t)->0;
ASSERT (h->>'wins')::int=2 AND (h->>'failures')::int=0, 'unconfirmed action credited as a win or counted as a known failure';
INSERT INTO governance_events VALUES(c,'system','run_capability_action',settled,receipt,'pending');
ASSERT (history(c,t)->0->>'wins')::int=3, 'matching confirmation did not restore the verified win';
END $$;
ROLLBACK;

-- A reviewer cannot upgrade a live instrument into an independent evaluation.
BEGIN;
UPDATE company_eval_runs SET candidate='live-signals',scorer_version='live-signals-v2',
    summary=jsonb_build_object('subject',summary->'subject','scorer','live-signals-v2');
UPDATE company_run_quality_verdicts SET evaluator='live_scoring',scorer_version='live-signals-v2';
INSERT INTO company_run_quality_verdicts
SELECT gen_random_uuid(),company_id,run_id,eval_run_id,recorded_at+interval '1 second',
       verdict_state,'reviewer',expires_at,scorer_version,dataset_content_hash
FROM company_run_quality_verdicts;
DO $$
DECLARE h jsonb:=history(md5('0')::uuid,md5('1')::uuid)->0;
BEGIN
RAISE NOTICE 're-attested live instrument %',h;
ASSERT (h->>'wins')::int=0, 'reviewer re-attested live measurements counted as wins';
END $$;
ROLLBACK;

BEGIN;
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid:=md5('1')::uuid;
BEGIN
UPDATE company_eval_runs SET summary=summary||'{"evaluation_kind":"receipt_conformance"}' WHERE id=t;
UPDATE company_eval_runs SET summary=summary||'{"evaluation_kind":"human_review"}' WHERE id=md5('2')::uuid;
UPDATE company_eval_runs SET summary=summary-'evaluation_kind' WHERE id=md5('3')::uuid;
ASSERT (history(c,t)->0->>'wins')::int=0, 'receipt-only, review-only or unattributed evaluation admitted';
UPDATE company_eval_runs SET summary=summary||'{"evaluation_kind":"business_quality"}';
UPDATE company_eval_runs SET candidate='live-signals' WHERE id=t;
UPDATE company_eval_runs SET scorer_version='live-signals-v2' WHERE id=md5('2')::uuid;
UPDATE company_run_quality_verdicts SET scorer_version='live-signals-v2' WHERE run_id=md5('2')::uuid;
INSERT INTO company_run_quality_verdicts
SELECT gen_random_uuid(),company_id,run_id,eval_run_id,recorded_at-interval '1 second',
       verdict_state,'live_scoring',expires_at,scorer_version,dataset_content_hash
FROM company_run_quality_verdicts WHERE run_id=md5('3')::uuid;
ASSERT (history(c,t)->0->>'wins')::int=0, 'conflicting live provenance admitted';
END $$;
ROLLBACK;

BEGIN;
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid:=md5('1')::uuid;
BEGIN
UPDATE company_eval_packs SET enabled=false;
ASSERT (history(c,t)->0->>'wins')::int=0, 'disabled instrument admitted';
UPDATE company_eval_packs SET enabled=true;
UPDATE company_eval_runs SET mean_score=0.79 WHERE id=t;
UPDATE company_eval_runs SET summary=summary||'{"scorer":"answer_keywords"}' WHERE id=md5('2')::uuid;
UPDATE company_eval_runs SET summary=summary||'{"task_label":"missing"}' WHERE id=md5('3')::uuid;
ASSERT (history(c,t)->0->>'wins')::int=0, 'unmatched or subthreshold instrument admitted';
END $$;
ROLLBACK;

BEGIN;
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid:=md5('1')::uuid;
BEGIN
UPDATE company_eval_runs SET summary=jsonb_set(summary,'{subject,run_id}',to_jsonb(gen_random_uuid())) WHERE id=t;
UPDATE company_eval_runs SET company_id=md5('1')::uuid WHERE id=md5('2')::uuid;
UPDATE company_eval_runs SET dataset_content_hash='previous' WHERE id=md5('3')::uuid;
UPDATE company_run_quality_verdicts SET dataset_content_hash='previous' WHERE run_id=md5('3')::uuid;
ASSERT (history(c,t)->0->>'wins')::int=0, 'wrong subject, foreign or stale evaluation admitted';
END $$;
ROLLBACK;

BEGIN;
DO $$
DECLARE c uuid:=md5('0')::uuid; t uuid:=md5('1')::uuid; h jsonb;
BEGIN
UPDATE run_execution_events SET cost_usd=CASE WHEN run_id=t THEN 0.002 END;
h:=history(c,t)->0;
RAISE NOTICE 'partial cost %',h;
ASSERT h->>'mean_usd' IS NULL AND (h->>'mean_ms')::numeric=140, 'partial cost averaged across wins';
ASSERT (h->>'measured_usd_runs')::int=1 AND (h->>'measured_ms_runs')::int=3;
UPDATE run_execution_events SET cost_usd=0,duration_ms=CASE WHEN run_id=t THEN NULL ELSE 0 END;
h:=history(c,t)->0;
ASSERT h->>'mean_ms' IS NULL AND (h->>'mean_usd')::numeric=0, 'lost true zero or averaged partial latency';
ASSERT (h->>'measured_usd_runs')::int=3 AND (h->>'measured_ms_runs')::int=2;
UPDATE run_execution_events SET duration_ms=0;
INSERT INTO run_execution_events VALUES(c,t,'runtime_turn_completed',NULL,'pinned',NULL,NULL);
h:=history(c,t)->0;
ASSERT h->>'mean_ms' IS NULL AND h->>'mean_usd' IS NULL, 'partial multi-turn measurement admitted';
ASSERT (h->>'measured_usd_runs')::int=2 AND (h->>'measured_ms_runs')::int=2;
INSERT INTO run_feedback_events VALUES(c,t,'correction',now()+interval '1 second');
h:=history(c,t)->0;
ASSERT (h->>'wins')::int=2 AND (h->>'mean_ms')::numeric=0 AND (h->>'mean_usd')::numeric=0;
END $$;
ROLLBACK;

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
