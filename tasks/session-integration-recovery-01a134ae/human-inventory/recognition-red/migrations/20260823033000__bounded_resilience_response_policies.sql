-- Separately approved, append-only policy authority for bounded resilience
-- responses.  The only executable effect in this version is an operator
-- alert; no task, run, admission, RuntimePolicy, grant, connector delivery, or
-- recovery-outbox authority is created.

ALTER TABLE public.company_output_resource_attributions
    DROP CONSTRAINT company_output_resource_attribution_kind_chk,
    ADD CONSTRAINT company_output_resource_attribution_kind_chk CHECK (
        resource_kind IN (
            'agent','tool','provider','model','skill','human','memory','money',
            'time','quota','artifact'
        )
    );

CREATE TABLE public.company_resilience_response_policies (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    version BIGINT NOT NULL,
    approval_request_id UUID NOT NULL,
    allowed_actions JSONB NOT NULL,
    max_alerts_per_proposal INTEGER NOT NULL,
    effective_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    registered_by TEXT NOT NULL,
    registered_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    idempotency_key TEXT NOT NULL,
    request_payload JSONB NOT NULL,
    CONSTRAINT company_resilience_response_policy_approval_fk
        FOREIGN KEY(company_id,approval_request_id)
        REFERENCES public.company_approval_requests(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_resilience_response_policy_version_chk CHECK (version>0),
    CONSTRAINT company_resilience_response_policy_actions_chk CHECK (
        jsonb_typeof(allowed_actions)='array'
        AND jsonb_array_length(allowed_actions) BETWEEN 1 AND 5
        AND allowed_actions <@ '["notify_operator","request_human_review","recommend_admission_pause","recommend_budget_hold","recommend_provider_failover"]'::jsonb
    ),
    CONSTRAINT company_resilience_response_policy_alert_limit_chk
        CHECK (max_alerts_per_proposal BETWEEN 1 AND 5),
    CONSTRAINT company_resilience_response_policy_time_chk CHECK (
        expires_at>effective_at
        AND expires_at<=GREATEST(effective_at,registered_at)+interval '1 year'
    ),
    CONSTRAINT company_resilience_response_policy_text_chk CHECK (
        registered_by=btrim(registered_by) AND registered_by<>''
        AND idempotency_key=btrim(idempotency_key) AND idempotency_key<>''
        AND jsonb_typeof(request_payload)='object'
    ),
    UNIQUE(company_id,version),
    UNIQUE(company_id,approval_request_id),
    UNIQUE(company_id,idempotency_key),
    UNIQUE(company_id,id)
);

CREATE INDEX company_resilience_response_policy_effective_idx
    ON public.company_resilience_response_policies(
        company_id,effective_at DESC,version DESC
    );

CREATE OR REPLACE FUNCTION public.company_resilience_response_policy_guard()
RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    approval public.company_approval_requests%ROWTYPE;
    prior_version BIGINT;
BEGIN
    IF TG_OP<>'INSERT' THEN
        RAISE EXCEPTION 'company resilience response policies are append-only'
            USING ERRCODE='55000';
    END IF;
    SELECT * INTO approval
      FROM public.company_approval_requests request
     WHERE request.company_id=NEW.company_id
       AND request.id=NEW.approval_request_id
     FOR SHARE;
    IF NOT FOUND OR approval.status<>'approved'
       OR approval.risk_domain<>'resilience'
       OR approval.action_type<>'activate_resilience_response_policy'
       OR approval.subject_type<>'company'
       OR approval.subject_id<>NEW.company_id::text
       OR approval.decided_by IS NULL
       OR approval.requested_by IS NULL
       OR approval.decided_by=approval.requested_by
       OR approval.decided_at IS NULL
       OR (approval.expires_at IS NOT NULL AND approval.expires_at<=transaction_timestamp()) THEN
        RAISE EXCEPTION 'resilience response policy requires an active independent approval'
            USING ERRCODE='42501';
    END IF;
    IF approval.request_payload->>'schema'<>'company_resilience_response_policy_approval.v1'
       OR approval.request_payload->>'policyId'<>NEW.id::text
       OR (approval.request_payload->>'version')::bigint<>NEW.version
       OR approval.request_payload->'allowedActions'<>NEW.allowed_actions
       OR (approval.request_payload->>'maxAlertsPerProposal')::integer<>NEW.max_alerts_per_proposal
       OR (approval.request_payload->>'effectiveAt')::timestamptz<>NEW.effective_at
       OR (approval.request_payload->>'expiresAt')::timestamptz<>NEW.expires_at THEN
        RAISE EXCEPTION 'approval payload does not bind the exact resilience response policy'
            USING ERRCODE='23514';
    END IF;
    SELECT max(policy.version) INTO prior_version
      FROM public.company_resilience_response_policies policy
     WHERE policy.company_id=NEW.company_id;
    IF NEW.version<>COALESCE(prior_version,0)+1 THEN
        RAISE EXCEPTION 'resilience response policy version must advance exactly once'
            USING ERRCODE='40001';
    END IF;
    IF NEW.effective_at<approval.decided_at THEN
        RAISE EXCEPTION 'resilience response policy cannot predate its approval'
            USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_resilience_response_policy_append_only
BEFORE INSERT OR UPDATE OR DELETE ON public.company_resilience_response_policies
FOR EACH ROW EXECUTE FUNCTION public.company_resilience_response_policy_guard();

CREATE TABLE public.company_resilience_response_action_receipts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    proposal_id UUID NOT NULL,
    policy_id UUID NOT NULL,
    policy_version BIGINT NOT NULL,
    action TEXT NOT NULL,
    result TEXT NOT NULL,
    details JSONB NOT NULL,
    actor TEXT NOT NULL,
    execution_authority_created BOOLEAN NOT NULL DEFAULT false,
    created_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    idempotency_key TEXT NOT NULL,
    CONSTRAINT company_resilience_response_action_proposal_fk
        FOREIGN KEY(company_id,proposal_id)
        REFERENCES public.company_resilience_response_proposals(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_resilience_response_action_policy_fk
        FOREIGN KEY(company_id,policy_id)
        REFERENCES public.company_resilience_response_policies(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_resilience_response_action_kind_chk CHECK (
        action IN ('notify_operator','request_human_review','recommend_admission_pause','recommend_budget_hold','recommend_provider_failover')
    ),
    CONSTRAINT company_resilience_response_action_result_chk
        CHECK (result='operator_alert_created'),
    CONSTRAINT company_resilience_response_action_shape_chk CHECK (
        jsonb_typeof(details)='object' AND execution_authority_created=false
    ),
    CONSTRAINT company_resilience_response_action_text_chk CHECK (
        actor=btrim(actor) AND actor<>''
        AND idempotency_key=btrim(idempotency_key) AND idempotency_key<>''
    ),
    UNIQUE(company_id,proposal_id,action),
    UNIQUE(company_id,idempotency_key),
    UNIQUE(company_id,id)
);

CREATE TABLE public.company_resilience_operator_alerts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    proposal_id UUID NOT NULL,
    action_receipt_id UUID NOT NULL,
    action TEXT NOT NULL,
    severity TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    evidence JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    visible_until TIMESTAMPTZ NOT NULL,
    CONSTRAINT company_resilience_operator_alert_proposal_fk
        FOREIGN KEY(company_id,proposal_id)
        REFERENCES public.company_resilience_response_proposals(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_resilience_operator_alert_receipt_fk
        FOREIGN KEY(company_id,action_receipt_id)
        REFERENCES public.company_resilience_response_action_receipts(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_resilience_operator_alert_action_chk CHECK (
        action IN ('notify_operator','request_human_review','recommend_admission_pause','recommend_budget_hold','recommend_provider_failover')
    ),
    CONSTRAINT company_resilience_operator_alert_severity_chk
        CHECK (severity IN ('info','warning','critical')),
    CONSTRAINT company_resilience_operator_alert_shape_chk CHECK (
        jsonb_typeof(evidence)='object' AND visible_until>created_at
        AND visible_until<=created_at+interval '90 days'
    ),
    CONSTRAINT company_resilience_operator_alert_text_chk CHECK (
        title=btrim(title) AND title<>'' AND char_length(title)<=500
        AND body=btrim(body) AND body<>'' AND char_length(body)<=4000
    ),
    UNIQUE(company_id,action_receipt_id),
    UNIQUE(company_id,id)
);

CREATE INDEX company_resilience_operator_alerts_visible_idx
    ON public.company_resilience_operator_alerts(company_id,created_at DESC)
    WHERE visible_until>created_at;

CREATE TRIGGER company_resilience_response_action_receipts_append_only
BEFORE UPDATE OR DELETE ON public.company_resilience_response_action_receipts
FOR EACH ROW EXECUTE FUNCTION public.company_resilience_append_only_guard();

CREATE TRIGGER company_resilience_operator_alerts_append_only
BEFORE UPDATE OR DELETE ON public.company_resilience_operator_alerts
FOR EACH ROW EXECUTE FUNCTION public.company_resilience_append_only_guard();

DO $$
DECLARE table_name TEXT;
BEGIN
    FOREACH table_name IN ARRAY ARRAY[
        'company_resilience_response_policies',
        'company_resilience_response_action_receipts',
        'company_resilience_operator_alerts'
    ] LOOP
        EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY',table_name);
        EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY',table_name);
        EXECUTE format(
            'CREATE POLICY company_isolation ON public.%I USING '
            '(company_id=public.app_current_company_id()) WITH CHECK '
            '(company_id=public.app_current_company_id())',table_name
        );
        EXECUTE format('REVOKE ALL ON public.%I FROM PUBLIC',table_name);
        IF to_regrole('hsm_company_readonly') IS NOT NULL THEN
            EXECUTE format('GRANT SELECT ON public.%I TO hsm_company_readonly',table_name);
        END IF;
        IF to_regrole('hsm_company_runtime') IS NOT NULL THEN
            EXECUTE format('GRANT SELECT,INSERT ON public.%I TO hsm_company_runtime',table_name);
        END IF;
    END LOOP;
END;
$$;

COMMENT ON TABLE public.company_resilience_response_policies IS
    'Append-only, independently approved policy versions authorizing exact bounded advisory response actions.';
COMMENT ON TABLE public.company_resilience_response_action_receipts IS
    'Durable proof of each policy-bound resilience response action; execution authority is structurally forbidden.';
COMMENT ON TABLE public.company_resilience_operator_alerts IS
    'Durable operator-inbox alerts created by approved resilience responses; no external delivery or execution authority.';
