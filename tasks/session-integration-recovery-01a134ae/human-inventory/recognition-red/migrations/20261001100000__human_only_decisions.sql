-- Approvals are decided by people, in every approval system, by construction.
--
-- Company OS has several approval systems (tool-call and gateway grants,
-- workflow approvals, native action approvals, review deliveries, handbook and
-- eval promotions, resilience responses, self-improvement applies, analytics
-- queries, extension effects). Each decision route checked something about its
-- decider, but none refused a model-driven principal, so one agent holding the
-- right scope could approve another agent's send. Rather than trusting every
-- current and future route to remember, each table that records a decider now
-- refuses a decision written by a model-driven principal:
--
--   * a run's own requester identity ('run:<id>'),
--   * a company agent row wired to a model adapter (adapter_type IS NOT NULL),
--   * a runtime agent binding (agent_bindings.label).
--
-- Humans (agent rows without a model adapter, human memberships, operators and
-- system actors) are unaffected. The Rust classification is
-- agent_oversight::principal_is_model_driven_tx; both must agree.

CREATE OR REPLACE FUNCTION public.company_principal_is_model_driven(
    p_company_id UUID,
    p_principal TEXT
) RETURNS BOOLEAN
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT btrim(p_principal) LIKE 'run:%'
        OR EXISTS (
            SELECT 1 FROM public.company_agents AS agent
             WHERE agent.company_id = p_company_id
               AND agent.name = btrim(p_principal)
               AND agent.adapter_type IS NOT NULL)
        OR EXISTS (
            SELECT 1 FROM public.agent_bindings AS binding
             WHERE binding.company_id = p_company_id
               AND binding.label = btrim(p_principal))
$$;

-- TG_ARGV[0]: the column naming the decider.
-- TG_ARGV[1] (optional): a status column; with it, only rows whose status is
-- one of TG_ARGV[2..] are decisions (other rows, such as requests, are not).
CREATE OR REPLACE FUNCTION public.company_forbid_model_driven_decider()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_new JSONB := to_jsonb(NEW);
    v_decider TEXT := v_new ->> TG_ARGV[0];
    v_status TEXT;
    v_decision_statuses TEXT[];
BEGIN
    IF v_decider IS NULL OR btrim(v_decider) = '' THEN
        RETURN NEW;
    END IF;
    IF TG_OP = 'UPDATE' AND (to_jsonb(OLD) ->> TG_ARGV[0]) IS NOT DISTINCT FROM v_decider THEN
        RETURN NEW;
    END IF;
    IF TG_NARGS > 1 THEN
        v_status := v_new ->> TG_ARGV[1];
        v_decision_statuses := TG_ARGV[2:TG_NARGS - 1];
        IF v_status IS NULL OR NOT (v_status = ANY(v_decision_statuses)) THEN
            RETURN NEW;
        END IF;
    END IF;
    IF public.company_principal_is_model_driven((v_new ->> 'company_id')::UUID, v_decider) THEN
        RAISE EXCEPTION
            'approvals are decided by people; % cannot record a decision in %', v_decider, TG_TABLE_NAME
            USING ERRCODE = 'check_violation',
                  HINT = 'approval_decider_not_human';
    END IF;
    RETURN NEW;
END
$$;

DO $$
DECLARE
    target RECORD;
BEGIN
    FOR target IN
        SELECT * FROM (VALUES
            ('company_approval_requests', 'decided_by', NULL::TEXT, NULL::TEXT[]),
            ('company_email_operator_queue', 'decided_by', NULL, NULL),
            ('company_eval_promotions', 'decided_by', NULL, NULL),
            ('company_handbook_decisions', 'decided_by', NULL, NULL),
            ('company_resilience_response_proposals', 'decided_by', NULL, NULL),
            ('company_review_delivery_approvals', 'approved_by', NULL, NULL),
            ('company_review_policy_version_events', 'decided_by', NULL, NULL),
            ('improvement_runs', 'decided_by', NULL, NULL),
            ('self_improvement_applies', 'approved_by', NULL, NULL),
            ('company_extension_effect_human_approvals', 'principal', NULL, NULL),
            ('company_analytics_query_approval_events', 'created_by', 'status',
                ARRAY['approved', 'rejected'])
        ) AS t(table_name, decider_column, status_column, decision_statuses)
    LOOP
        IF to_regclass('public.' || target.table_name) IS NULL THEN
            RAISE EXCEPTION 'decision table % does not exist', target.table_name;
        END IF;
        IF target.status_column IS NULL THEN
            EXECUTE format(
                'CREATE TRIGGER company_human_only_decider BEFORE INSERT OR UPDATE ON public.%I '
                'FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider(%L)',
                target.table_name, target.decider_column);
        ELSE
            EXECUTE format(
                'CREATE TRIGGER company_human_only_decider BEFORE INSERT OR UPDATE ON public.%I '
                'FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider(%s)',
                target.table_name,
                (SELECT string_agg(quote_literal(arg), ', ')
                   FROM unnest(ARRAY[target.decider_column, target.status_column]
                               || target.decision_statuses) AS arg));
        END IF;
    END LOOP;
END
$$;

REVOKE ALL ON FUNCTION public.company_principal_is_model_driven(UUID, TEXT) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_principal_is_model_driven(UUID, TEXT)
            TO hsm_company_runtime;
    END IF;
END
$$;
