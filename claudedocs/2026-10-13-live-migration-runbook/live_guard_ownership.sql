-- Pre-step 2 for the operating DB: hand seven append-only guard trigger functions,
-- created out of band as the superuser `hsm`, to the migration owner. Without this,
-- 20261013010200__company_erasure_cascade_exception (which re-creates every guard
-- that a company DELETE cascades into, keeping its owner) fails with
-- "must be owner of function company_overshoot_detector_policy_guard".
\set ON_ERROR_STOP on
BEGIN;
ALTER FUNCTION public.company_overshoot_detector_policy_guard() OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_papercut_occurrences_forbid_mutation() OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_resilience_append_only_guard() OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_resilience_response_policy_guard() OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_resilience_response_transition_guard() OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.reject_agent_run_budget_event_mutation() OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.reject_agent_run_guardrail_contract_mutation() OWNER TO hsm_company_migration_owner;
SELECT proname, pg_get_userbyid(proowner) AS owner FROM pg_proc
 WHERE proname IN ('company_overshoot_detector_policy_guard','company_papercut_occurrences_forbid_mutation',
                   'company_resilience_append_only_guard','company_resilience_response_policy_guard',
                   'company_resilience_response_transition_guard','reject_agent_run_budget_event_mutation',
                   'reject_agent_run_guardrail_contract_mutation') ORDER BY 1;
COMMIT;
