#!/usr/bin/env bash
# End-to-end proof for the independent execution-integrity / outcome-quality lane.
#
# This runner seeds disposable rows and therefore refuses any database whose
# name does not look test-only. It expects an already-running Company OS built
# from the source under test and never emits bearer or principal credentials.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PSQL_BIN="${HSM_PSQL_BIN:-psql}"
CONSOLE_URL="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
DATABASE_URL="${HSM_COMPANY_OS_QUALITY_E2E_DATABASE_URL:-}"
BEARER="${HSM_COMPANY_API_BEARER_TOKEN:-}"
ASSUME_MIGRATION_ROLE="${HSM_COMPANY_OS_QUALITY_E2E_ASSUME_MIGRATION_ROLE:-1}"

[[ -n "$DATABASE_URL" ]] || { echo "set HSM_COMPANY_OS_QUALITY_E2E_DATABASE_URL" >&2; exit 2; }
[[ -n "$BEARER" ]] || { echo "set HSM_COMPANY_API_BEARER_TOKEN" >&2; exit 2; }
command -v "$PSQL_BIN" >/dev/null || { echo "psql is required" >&2; exit 2; }
command -v curl >/dev/null || { echo "curl is required" >&2; exit 2; }
command -v jq >/dev/null || { echo "jq is required" >&2; exit 2; }
command -v uuidgen >/dev/null || { echo "uuidgen is required" >&2; exit 2; }
[[ "$ASSUME_MIGRATION_ROLE" =~ ^[01]$ ]] || { echo "HSM_COMPANY_OS_QUALITY_E2E_ASSUME_MIGRATION_ROLE must be 0 or 1" >&2; exit 2; }

database_name="$($PSQL_BIN "$DATABASE_URL" -X -At -v ON_ERROR_STOP=1 -c 'SELECT current_database()')"
if [[ ! "$database_name" =~ ^_sqlx_test_ && ! "$database_name" =~ _test$ ]]; then
  echo "refusing non-test database: $database_name" >&2
  exit 2
fi

lower_uuid() { uuidgen | tr '[:upper:]' '[:lower:]'; }
company_id="$(lower_uuid)"
foreign_company_id="$(lower_uuid)"
run_id="$(lower_uuid)"
fail_run_id="$(lower_uuid)"
foreign_run_id="$(lower_uuid)"
eval_pass_id="$(lower_uuid)"
eval_wrong_subject_id="$(lower_uuid)"
eval_stale_dataset_id="$(lower_uuid)"
eval_expired_id="$(lower_uuid)"
eval_contradiction_id="$(lower_uuid)"
eval_fail_id="$(lower_uuid)"
foreign_eval_id="$(lower_uuid)"
principal_token="hsmp_quality_e2e_$(lower_uuid)"
slug="quality-verdict-e2e-${company_id:0:8}"
work="$(mktemp -d "${TMPDIR:-/tmp}/company-os-quality-verdict.XXXXXX")"

cleanup() {
  "$PSQL_BIN" "$DATABASE_URL" -X -q -v ON_ERROR_STOP=1 \
    -v assume_role="$ASSUME_MIGRATION_ROLE" -v company_id="$company_id" -v foreign_company_id="$foreign_company_id" <<'SQL' >/dev/null 2>&1 || true
\if :assume_role
SET ROLE hsm_company_migration_owner;
\endif
DELETE FROM public.companies WHERE id IN (:'company_id', :'foreign_company_id');
SQL
  rm -rf "$work"
}
trap cleanup EXIT

"$PSQL_BIN" "$DATABASE_URL" -X -q -v ON_ERROR_STOP=1 \
  -v assume_role="$ASSUME_MIGRATION_ROLE" \
  -v company_id="$company_id" -v foreign_company_id="$foreign_company_id" \
  -v run_id="$run_id" -v fail_run_id="$fail_run_id" -v foreign_run_id="$foreign_run_id" \
  -v eval_pass_id="$eval_pass_id" -v eval_wrong_subject_id="$eval_wrong_subject_id" \
  -v eval_stale_dataset_id="$eval_stale_dataset_id" -v eval_expired_id="$eval_expired_id" \
  -v eval_contradiction_id="$eval_contradiction_id" -v eval_fail_id="$eval_fail_id" \
  -v foreign_eval_id="$foreign_eval_id" -v principal_token="$principal_token" -v slug="$slug" <<'SQL'
\if :assume_role
SET ROLE hsm_company_migration_owner;
\endif
INSERT INTO public.companies(id,slug,display_name)
VALUES (:'company_id',:'slug','Quality verdict E2E'),
       (:'foreign_company_id',:'slug' || '-foreign','Quality verdict foreign E2E');
SELECT public.company_set_tenant_context(:'company_id');
INSERT INTO public.company_agents(company_id,name,role,status)
VALUES (:'company_id','quality-e2e-owner','owner','active') RETURNING id AS owner_id \gset
INSERT INTO public.company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id)
VALUES (:'company_id','quality-e2e-owner',encode(sha256(convert_to(:'principal_token','UTF8')),'hex'),
        'quality-verdict-e2e','company_agent',:'owner_id');
INSERT INTO public.agent_runs(id,company_id,external_system,status,started_at,finished_at,summary)
VALUES (:'run_id',:'company_id','hsm','success',clock_timestamp(),clock_timestamp(),'quality pass fixture'),
       (:'fail_run_id',:'company_id','hsm','error',clock_timestamp(),clock_timestamp(),'quality fail fixture'),
       (:'foreign_run_id',:'foreign_company_id','hsm','success',clock_timestamp(),clock_timestamp(),'foreign fixture');
INSERT INTO public.company_eval_packs(company_id,label,persona,prompt,scorer)
VALUES (:'company_id','quality-verdict-pack','operator','Assess the run','answer_keywords');
INSERT INTO public.company_eval_runs(id,company_id,candidate,scorer_version,n_tasks,mean_score,passed,summary,finished_at,dataset_content_hash)
VALUES
(:'eval_pass_id',:'company_id','valid-pass','scorer-v1',1,1.0,true,jsonb_build_object('subject',jsonb_build_object('kind','agent_run','run_id',:'run_id')),clock_timestamp(),public.company_eval_dataset_content_hash(:'company_id')),
(:'eval_wrong_subject_id',:'company_id','wrong-subject','scorer-v1',1,1.0,true,jsonb_build_object('subject',jsonb_build_object('kind','agent_run','run_id',gen_random_uuid())),clock_timestamp(),public.company_eval_dataset_content_hash(:'company_id')),
(:'eval_stale_dataset_id',:'company_id','stale-dataset','scorer-v1',1,1.0,true,jsonb_build_object('subject',jsonb_build_object('kind','agent_run','run_id',:'run_id')),clock_timestamp(),repeat('0',64)),
(:'eval_expired_id',:'company_id','expired','scorer-v1',1,1.0,true,jsonb_build_object('subject',jsonb_build_object('kind','agent_run','run_id',:'run_id')),clock_timestamp()-interval '8 days',public.company_eval_dataset_content_hash(:'company_id')),
(:'eval_contradiction_id',:'company_id','contradiction','scorer-v1',1,0.0,false,jsonb_build_object('subject',jsonb_build_object('kind','agent_run','run_id',:'run_id')),clock_timestamp(),public.company_eval_dataset_content_hash(:'company_id')),
(:'eval_fail_id',:'company_id','valid-fail','scorer-v1',1,0.0,false,jsonb_build_object('subject',jsonb_build_object('kind','agent_run','run_id',:'fail_run_id')),clock_timestamp(),public.company_eval_dataset_content_hash(:'company_id')),
(:'foreign_eval_id',:'foreign_company_id','foreign','scorer-v1',1,1.0,true,jsonb_build_object('subject',jsonb_build_object('kind','agent_run','run_id',:'foreign_run_id')),clock_timestamp(),public.company_eval_dataset_content_hash(:'foreign_company_id'));
SQL

post_case() {
  local name="$1" target_company="$2" target_run="$3" expected_status="$4" expected_error="$5" body="$6"
  local response="$work/$name.json" status
  status="$(curl -sS --max-time 20 -o "$response" -w '%{http_code}' -X POST \
    "$CONSOLE_URL/api/company/companies/$target_company/agent-runs/$target_run/quality-verdicts" \
    -H "authorization: Bearer $BEARER" -H "x-hsm-principal-token: $principal_token" \
    -H 'content-type: application/json' --data "$body")"
  [[ "$status" == "$expected_status" ]] || { echo "$name: expected HTTP $expected_status, got $status" >&2; jq . "$response" >&2; exit 1; }
  if [[ -n "$expected_error" ]]; then
    jq -e --arg error "$expected_error" '.error == $error' "$response" >/dev/null || { echo "$name: wrong error" >&2; jq . "$response" >&2; exit 1; }
  fi
}

pass_body="$(jq -cn --arg eval "$eval_pass_id" '{state:"pass",eval_run_id:$eval,idempotency_key:"quality-e2e-pass",evidence_refs:[{kind:"artifact",id:"report",digest:("sha256:"+("A"*64))}]}')"
post_case valid_pass "$company_id" "$run_id" 201 "" "$pass_body"
jq -e '.replayed == false and .verdict.state == "pass" and (.verdict.evidence_refs[] | select(.kind == "artifact") | .digest == ("sha256:" + ("a" * 64)))' "$work/valid_pass.json" >/dev/null
post_case replay "$company_id" "$run_id" 200 "" "$pass_body"
jq -e '.replayed == true' "$work/replay.json" >/dev/null
post_case conflict "$company_id" "$run_id" 409 quality_verdict_idempotency_conflict "$(jq -cn --arg eval "$eval_pass_id" '{state:"needs_review",eval_run_id:$eval,idempotency_key:"quality-e2e-pass"}')"
post_case valid_fail "$company_id" "$fail_run_id" 201 "" "$(jq -cn --arg eval "$eval_fail_id" '{state:"fail",eval_run_id:$eval,idempotency_key:"quality-e2e-fail"}')"
post_case wrong_subject "$company_id" "$run_id" 400 quality_verdict_eval_subject_mismatch "$(jq -cn --arg eval "$eval_wrong_subject_id" '{state:"pass",eval_run_id:$eval,idempotency_key:"wrong-subject"}')"
post_case stale_dataset "$company_id" "$run_id" 409 quality_verdict_eval_dataset_stale "$(jq -cn --arg eval "$eval_stale_dataset_id" '{state:"pass",eval_run_id:$eval,idempotency_key:"stale-dataset"}')"
post_case expired "$company_id" "$run_id" 409 quality_verdict_eval_stale "$(jq -cn --arg eval "$eval_expired_id" '{state:"pass",eval_run_id:$eval,idempotency_key:"expired"}')"
post_case contradiction "$company_id" "$run_id" 409 quality_verdict_eval_disagreement "$(jq -cn --arg eval "$eval_contradiction_id" '{state:"pass",eval_run_id:$eval,idempotency_key:"contradiction"}')"
post_case foreign_eval "$company_id" "$run_id" 400 quality_verdict_eval_not_found "$(jq -cn --arg eval "$foreign_eval_id" '{state:"pass",eval_run_id:$eval,idempotency_key:"foreign-eval"}')"
post_case wrong_tenant "$foreign_company_id" "$foreign_run_id" 403 "principal token is bound to a different company" "$(jq -cn --arg eval "$foreign_eval_id" '{state:"pass",eval_run_id:$eval,idempotency_key:"wrong-tenant"}')"

"$PSQL_BIN" "$DATABASE_URL" -X -q -v ON_ERROR_STOP=1 -v assume_role="$ASSUME_MIGRATION_ROLE" -v company_id="$company_id" -v run_id="$run_id" <<'SQL'
\if :assume_role
SET ROLE hsm_company_migration_owner;
\endif
INSERT INTO public.run_execution_events(run_id,company_id,event_seq,event_type,payload)
SELECT :'run_id',:'company_id',COALESCE(max(event_seq),0)+1,'outcome_quality_verdict',
       '{"state":"fail","schema":"hsm.company_os.outcome_quality_verdict.v1"}'::jsonb
  FROM public.run_execution_events WHERE run_id=:'run_id';
SQL
curl -sS --max-time 20 -o "$work/story.json" \
  "$CONSOLE_URL/api/company/companies/$company_id/agent-runs/$run_id/story" \
  -H "authorization: Bearer $BEARER"
jq -e '.trust.execution_integrity.state == "unknown" and .trust.outcome_quality.state == "pass" and ([.events[] | select(.event_type == "outcome_quality_verdict" or .kind == "outcome_quality_verdict")] | length) == 1' "$work/story.json" >/dev/null

"$PSQL_BIN" "$DATABASE_URL" -X -q -v ON_ERROR_STOP=1 -v assume_role="$ASSUME_MIGRATION_ROLE" -v company_id="$company_id" <<'SQL'
\if :assume_role
SET ROLE hsm_company_migration_owner;
\endif
INSERT INTO public.company_eval_packs(company_id,label,persona,prompt,scorer)
VALUES (:'company_id','quality-verdict-drift','operator','Change dataset revision','answer_keywords');
SQL
curl -sS --max-time 20 -o "$work/story-stale.json" \
  "$CONSOLE_URL/api/company/companies/$company_id/agent-runs/$run_id/story" \
  -H "authorization: Bearer $BEARER"
jq -e '.trust.outcome_quality.state == "not_evaluated" and (.trust.outcome_quality.reason_codes | index("quality_instrument_revision_mismatch"))' "$work/story-stale.json" >/dev/null

jq -n \
  --arg schema 'hsm.company_os.quality_verdict_e2e.v1' \
  --arg company_id "$company_id" --arg run_id "$run_id" \
  --slurpfile valid "$work/valid_pass.json" --slurpfile story "$work/story.json" --slurpfile stale "$work/story-stale.json" \
  '{schema:$schema,status:"pass",company_id:$company_id,run_id:$run_id,checks:{valid_pass:$valid[0],idempotent_replay:true,idempotency_conflict:true,valid_fail:true,wrong_subject_rejected:true,stale_dataset_rejected:true,expired_evidence_rejected:true,contradiction_rejected:true,foreign_eval_rejected:true,wrong_tenant_rejected:true,generic_event_cannot_change_quality:true,revision_drift_becomes_not_evaluated:true},story_trust:$story[0].trust,stale_story_trust:$stale[0].trust}'
