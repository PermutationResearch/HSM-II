-- The command guard takes SELECT ... FOR UPDATE on the sealed offer.
-- PostgreSQL needs UPDATE on one column for the row lock. The existing
-- company_control_offer_guard_trigger rejects every change to an offer.
GRANT UPDATE (id) ON public.company_control_action_offers TO hsm_company_runtime;

-- The read-only story must never get the raw arguments, flow or resume token.
-- Project only the governed fields it renders, within the current tenant.
CREATE VIEW public.company_run_story_effects WITH (security_barrier = true) AS
SELECT id, company_id, tool_key, status, idempotency_key, created_at, updated_at,
       CASE WHEN flow->'governed_effect'->'run_binding' IS NOT NULL
            THEN flow->'governed_effect'->>'run_id'
            ELSE flow->>'run_id' END AS run_id,
       flow->'governed_effect'->>'effect_class' AS effect_class,
       flow->'governed_effect'->>'input_digest' AS input_digest,
       flow->'governed_effect'->>'descriptor_digest' AS descriptor_digest,
       flow->'governed_effect'->>'state' AS settlement,
       flow->'governed_effect'->'human_approval'->>'approval_request_id' AS approval_request_id,
       flow->'governed_effect'->'human_approval'->>'decided_by' AS approved_by,
       COALESCE(flow->'governed_effect'->>'run_binding','caller_claimed_legacy') AS run_binding
  FROM public.company_tool_executions
 WHERE company_id = (SELECT public.app_current_company_id())
   AND flow->'governed_effect' IS NOT NULL;

REVOKE ALL ON public.company_run_story_effects FROM PUBLIC;
GRANT SELECT ON public.company_run_story_effects TO hsm_company_readonly, hsm_company_runtime;
