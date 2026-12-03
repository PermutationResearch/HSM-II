-- Fail-closed task-choice policy promotion and synchronous exploration stops.
--
-- A promotion assessment is computed from sealed propensity evidence, exact
-- outcome lineage, run-attributed spend, and terminal run timing. An expiring
-- approval authorizes only the policy artifact; it grants no claim, admission,
-- budget, tool, skill, task-transition, or settlement authority.

ALTER TABLE spend_events
    ADD COLUMN run_id UUID,
    ADD CONSTRAINT spend_events_nonnegative_amount_chk CHECK (amount>=0) NOT VALID,
    ADD CONSTRAINT spend_events_run_requires_task_chk
        CHECK (run_id IS NULL OR task_id IS NOT NULL),
    ADD CONSTRAINT spend_events_run_task_fk
        FOREIGN KEY(company_id,task_id,run_id)
        REFERENCES agent_runs(company_id,task_id,id) ON DELETE SET NULL (run_id);
CREATE INDEX idx_spend_events_company_run
    ON spend_events(company_id,run_id,created_at) WHERE run_id IS NOT NULL;

ALTER TABLE llm_gateway_events
    ADD COLUMN promotion_evidence_trusted BOOLEAN NOT NULL DEFAULT false,
    ADD CONSTRAINT llm_gateway_events_usage_nonnegative_chk CHECK (
        prompt_tokens>=0 AND completion_tokens>=0 AND total_tokens>=0
        AND latency_ms>=0 AND (cost_usd IS NULL OR (
            cost_usd>=0 AND lower(cost_usd::text) NOT IN ('nan','infinity','-infinity')
        ))
    ) NOT VALID,
    ADD CONSTRAINT llm_gateway_events_promotion_trust_shape_chk CHECK (
        NOT promotion_evidence_trusted OR (
            task_id IS NOT NULL AND run_id IS NOT NULL
            AND provider='openrouter'
            AND btrim(model)<>'' AND char_length(model)<=500
            AND prompt_tokens>=0 AND completion_tokens>=0 AND total_tokens>=0
            AND total_tokens>=prompt_tokens+completion_tokens
            AND cost_usd IS NOT NULL AND cost_usd>=0
            AND lower(cost_usd::text) NOT IN ('nan','infinity','-infinity')
            AND latency_ms>=0 AND key_mode IN ('platform','byo')
        )
    ) NOT VALID;
CREATE INDEX idx_llm_gateway_events_company_run
    ON llm_gateway_events(company_id,run_id,created_at);

CREATE SEQUENCE company_flywheel_promotion_assessment_seq AS BIGINT;
CREATE SEQUENCE company_flywheel_promotion_control_seq AS BIGINT;
CREATE SEQUENCE company_flywheel_exploration_kill_seq AS BIGINT;

CREATE TABLE company_flywheel_promotion_assessments (
    id                          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id                  UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    policy_version              TEXT NOT NULL,
    policy_snapshot             JSONB NOT NULL,
    policy_hash                 TEXT NOT NULL,
    source_ref                  TEXT NOT NULL,
    evidence_window_start       TIMESTAMPTZ NOT NULL,
    evidence_window_end         TIMESTAMPTZ NOT NULL,
    observed_decisions          BIGINT NOT NULL,
    complete_integrity_decisions BIGINT NOT NULL,
    integrity_rate              DOUBLE PRECISION NOT NULL,
    mature_decisions            BIGINT NOT NULL,
    maturity_rate               DOUBLE PRECISION NOT NULL,
    power_required_sample       BIGINT NOT NULL,
    exploration_selections      BIGINT NOT NULL,
    effective_sample_size       DOUBLE PRECISION NOT NULL,
    confidence_lower            DOUBLE PRECISION NOT NULL,
    confidence_upper            DOUBLE PRECISION NOT NULL,
    primary_lift                DOUBLE PRECISION NOT NULL,
    cost_gain                   DOUBLE PRECISION NOT NULL,
    latency_gain                DOUBLE PRECISION NOT NULL,
    chronological_holdout_stable BOOLEAN NOT NULL,
    authority_breach_count      BIGINT NOT NULL,
    cost_evidence_complete      BOOLEAN NOT NULL,
    latency_evidence_complete   BOOLEAN NOT NULL,
    major_strata                JSONB NOT NULL,
    failure_codes               TEXT[] NOT NULL,
    eligible                    BOOLEAN NOT NULL,
    evidence_snapshot           JSONB NOT NULL,
    evidence_digest             TEXT NOT NULL,
    proposed_by                 TEXT NOT NULL,
    proposed_by_principal_id    UUID NOT NULL,
    proposed_by_token_id        UUID NOT NULL,
    receipt_id                  UUID NOT NULL,
    ledger_sequence             BIGINT NOT NULL DEFAULT
                                    nextval('company_flywheel_promotion_assessment_seq'::regclass),
    created_at                  TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT uq_flywheel_promotion_assessment_company_id UNIQUE(company_id,id),
    CONSTRAINT flywheel_promotion_assessment_policy_chk CHECK (
        btrim(policy_version)=policy_version AND char_length(policy_version) BETWEEN 1 AND 200
        AND jsonb_typeof(policy_snapshot)='object'
        AND policy_snapshot->>'schema' IS NOT DISTINCT FROM
            'hsm.flywheel.task-choice-promotion-policy.v1'
        AND policy_snapshot->>'policyVersion' IS NOT DISTINCT FROM policy_version
        AND policy_snapshot->>'loggingPolicyVersion' IS NOT DISTINCT FROM
            'hsm.flywheel.near-tie-canary.v1'
        AND policy_snapshot->>'targetPolicyKind' IS NOT DISTINCT FROM 'deterministic_rank1'
        AND policy_snapshot->>'targetAction' IS NOT DISTINCT FROM 'highest_score_then_task_id'
        AND policy_snapshot->>'actionIdentityVersion' IS NOT DISTINCT FROM
            'hsm.flywheel.task-choice.uuid.v1'
        AND policy_snapshot=jsonb_build_object(
            'schema','hsm.flywheel.task-choice-promotion-policy.v1',
            'policyVersion',policy_version,
            'loggingPolicyVersion','hsm.flywheel.near-tie-canary.v1',
            'targetPolicyKind','deterministic_rank1',
            'targetAction','highest_score_then_task_id',
            'actionIdentityVersion','hsm.flywheel.task-choice.uuid.v1'
        )
        AND policy_hash~'^[0-9a-f]{64}$'
        AND policy_hash=encode(sha256(convert_to(policy_snapshot::text,'UTF8')),'hex')
    ),
    CONSTRAINT flywheel_promotion_assessment_source_chk
        CHECK (btrim(source_ref)<>'' AND char_length(source_ref)<=1000),
    CONSTRAINT flywheel_promotion_assessment_window_chk
        CHECK (evidence_window_start<evidence_window_end AND evidence_window_end<=created_at),
    CONSTRAINT flywheel_promotion_assessment_counts_chk CHECK (
        observed_decisions>=0 AND complete_integrity_decisions BETWEEN 0 AND observed_decisions
        AND mature_decisions BETWEEN 0 AND observed_decisions
        AND power_required_sample>=1 AND exploration_selections BETWEEN 0 AND observed_decisions
        AND authority_breach_count>=0
    ),
    CONSTRAINT flywheel_promotion_assessment_rates_chk CHECK (
        integrity_rate BETWEEN 0 AND 1 AND maturity_rate BETWEEN 0 AND 1
        AND confidence_lower<=confidence_upper
        AND jsonb_typeof(major_strata)='array'
        AND jsonb_typeof(evidence_snapshot)='object'
        AND evidence_digest~'^[0-9a-f]{64}$'
        AND evidence_digest=encode(sha256(convert_to(evidence_snapshot::text,'UTF8')),'hex')
    ),
    CONSTRAINT flywheel_promotion_assessment_verdict_chk
        CHECK (eligible=(cardinality(failure_codes)=0)),
    CONSTRAINT flywheel_promotion_assessment_principal_fk
        FOREIGN KEY(company_id,proposed_by_token_id)
        REFERENCES company_flywheel_canary_admin_authorities(company_id,principal_token_id),
    CONSTRAINT flywheel_promotion_assessment_receipt_fk
        FOREIGN KEY(company_id,receipt_id) REFERENCES governance_events(company_id,id),
    CONSTRAINT flywheel_promotion_assessment_receipt_uniq UNIQUE(receipt_id),
    CONSTRAINT flywheel_promotion_assessment_sequence_uniq UNIQUE(ledger_sequence)
);

CREATE TABLE company_flywheel_promotion_controls (
    id                      UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    policy_version          TEXT NOT NULL,
    policy_hash             TEXT NOT NULL,
    action                  TEXT NOT NULL,
    assessment_id           UUID,
    supersedes_id           UUID,
    approval_expires_at     TIMESTAMPTZ,
    reason                  TEXT NOT NULL,
    actor                   TEXT NOT NULL,
    actor_principal_id      UUID NOT NULL,
    actor_token_id          UUID NOT NULL,
    receipt_id              UUID NOT NULL,
    ledger_sequence         BIGINT NOT NULL DEFAULT
                                nextval('company_flywheel_promotion_control_seq'::regclass),
    created_at              TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT uq_flywheel_promotion_control_company_id UNIQUE(company_id,id),
    CONSTRAINT flywheel_promotion_control_action_chk CHECK (action IN ('approve','revoke')),
    CONSTRAINT flywheel_promotion_control_policy_chk CHECK (
        btrim(policy_version)=policy_version AND btrim(policy_version)<>''
        AND policy_hash~'^[0-9a-f]{64}$'
    ),
    CONSTRAINT flywheel_promotion_control_shape_chk CHECK (
        (action='approve' AND assessment_id IS NOT NULL AND supersedes_id IS NULL
         AND approval_expires_at IS NOT NULL AND approval_expires_at>created_at)
        OR
        (action='revoke' AND assessment_id IS NULL AND supersedes_id IS NOT NULL
         AND approval_expires_at IS NULL)
    ),
    CONSTRAINT flywheel_promotion_control_reason_chk
        CHECK (btrim(reason)<>'' AND char_length(reason)<=500),
    CONSTRAINT flywheel_promotion_control_assessment_fk
        FOREIGN KEY(company_id,assessment_id)
        REFERENCES company_flywheel_promotion_assessments(company_id,id),
    CONSTRAINT flywheel_promotion_control_supersedes_fk
        FOREIGN KEY(company_id,supersedes_id)
        REFERENCES company_flywheel_promotion_controls(company_id,id),
    CONSTRAINT flywheel_promotion_control_principal_fk
        FOREIGN KEY(company_id,actor_token_id)
        REFERENCES company_flywheel_canary_admin_authorities(company_id,principal_token_id),
    CONSTRAINT flywheel_promotion_control_receipt_fk
        FOREIGN KEY(company_id,receipt_id) REFERENCES governance_events(company_id,id),
    CONSTRAINT flywheel_promotion_control_receipt_uniq UNIQUE(receipt_id),
    CONSTRAINT flywheel_promotion_control_sequence_uniq UNIQUE(ledger_sequence)
);
CREATE UNIQUE INDEX uq_flywheel_promotion_control_revoke_once
    ON company_flywheel_promotion_controls(company_id,supersedes_id)
    WHERE supersedes_id IS NOT NULL;
CREATE INDEX idx_flywheel_promotion_control_latest
    ON company_flywheel_promotion_controls(company_id,policy_version,ledger_sequence DESC);

CREATE TABLE company_flywheel_exploration_kill_receipts (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    scope               TEXT NOT NULL,
    company_id          UUID REFERENCES companies(id) ON DELETE CASCADE,
    policy_version      TEXT,
    actor_company_id    UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    actor               TEXT NOT NULL,
    actor_principal_id  UUID,
    actor_token_id      UUID,
    reason              TEXT NOT NULL,
    source              TEXT NOT NULL,
    breach_id           UUID,
    receipt_id          UUID NOT NULL,
    ledger_sequence     BIGINT NOT NULL DEFAULT
                            nextval('company_flywheel_exploration_kill_seq'::regclass),
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT uq_flywheel_exploration_kill_company_id UNIQUE(company_id,id),
    CONSTRAINT flywheel_exploration_kill_scope_chk CHECK (scope IN ('company','policy')),
    CONSTRAINT flywheel_exploration_kill_shape_chk CHECK (
        (scope='company' AND company_id IS NOT NULL AND policy_version IS NULL)
        OR (scope='policy' AND company_id IS NOT NULL AND btrim(policy_version)<>'')
    ),
    CONSTRAINT flywheel_exploration_kill_source_chk
        CHECK (source IN ('operator','authority_breach')),
    CONSTRAINT flywheel_exploration_kill_reason_chk
        CHECK (btrim(reason)<>'' AND char_length(reason)<=1000),
    CONSTRAINT flywheel_exploration_kill_actor_shape_chk CHECK (
        (source='operator' AND actor_principal_id IS NOT NULL AND actor_token_id IS NOT NULL
         AND breach_id IS NULL)
        OR (source='authority_breach' AND actor='system' AND actor_principal_id IS NULL
            AND actor_token_id IS NULL AND breach_id IS NOT NULL)
    ),
    CONSTRAINT flywheel_exploration_kill_principal_fk
        FOREIGN KEY(actor_company_id,actor_token_id)
        REFERENCES company_flywheel_canary_admin_authorities(company_id,principal_token_id),
    CONSTRAINT flywheel_exploration_kill_receipt_fk
        FOREIGN KEY(actor_company_id,receipt_id) REFERENCES governance_events(company_id,id),
    CONSTRAINT flywheel_exploration_kill_receipt_uniq UNIQUE(receipt_id),
    CONSTRAINT flywheel_exploration_kill_sequence_uniq UNIQUE(ledger_sequence)
);
CREATE UNIQUE INDEX uq_flywheel_exploration_kill_scope_once
    ON company_flywheel_exploration_kill_receipts(
        scope,COALESCE(company_id,'00000000-0000-0000-0000-000000000000'::uuid),
        COALESCE(policy_version,'')
    );

CREATE TABLE company_flywheel_global_exploration_kills (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    singleton       BOOLEAN NOT NULL DEFAULT true UNIQUE CHECK(singleton),
    reason          TEXT NOT NULL CHECK(btrim(reason)<>'' AND char_length(reason)<=1000),
    actor           TEXT NOT NULL DEFAULT 'platform_operator' CHECK(actor='platform_operator'),
    evidence        JSONB NOT NULL,
    evidence_digest TEXT NOT NULL,
    ledger_sequence BIGINT NOT NULL DEFAULT
                        nextval('company_flywheel_exploration_kill_seq'::regclass) UNIQUE,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT flywheel_global_kill_evidence_chk CHECK (
        jsonb_typeof(evidence)='object' AND evidence_digest~'^[0-9a-f]{64}$'
        AND evidence=jsonb_build_object(
            'schema','hsm.flywheel.exploration-global-kill.v1',
            'killId',id,'scope','global','reason',reason,'authority','hsm_admin'
        )
        AND evidence_digest=encode(sha256(convert_to(evidence::text,'UTF8')),'hex')
    )
);

CREATE TABLE company_flywheel_authority_breaches (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    policy_version      TEXT NOT NULL,
    operation_id        UUID NOT NULL,
    code                TEXT NOT NULL,
    evidence            JSONB NOT NULL,
    evidence_digest     TEXT NOT NULL,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT uq_flywheel_authority_breach_company_id UNIQUE(company_id,id),
    CONSTRAINT flywheel_authority_breach_operation_fk
        FOREIGN KEY(company_id,operation_id)
        REFERENCES company_bead_outbox_operations(company_id,id),
    CONSTRAINT flywheel_authority_breach_code_chk
        CHECK (btrim(code)<>'' AND char_length(code)<=200),
    CONSTRAINT flywheel_authority_breach_evidence_chk CHECK (
        jsonb_typeof(evidence)='object' AND evidence_digest~'^[0-9a-f]{64}$'
        AND evidence_digest=encode(sha256(convert_to(evidence::text,'UTF8')),'hex')
    ),
    CONSTRAINT uq_flywheel_authority_breach_operation UNIQUE(company_id,operation_id,code)
);

ALTER TABLE company_flywheel_exploration_kill_receipts
    ADD CONSTRAINT flywheel_exploration_kill_breach_fk
    FOREIGN KEY(company_id,breach_id)
    REFERENCES company_flywheel_authority_breaches(company_id,id);

CREATE OR REPLACE FUNCTION public.company_flywheel_promotion_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='DELETE' AND OLD.company_id IS NOT NULL AND NOT EXISTS(
        SELECT 1 FROM public.companies WHERE id=OLD.company_id
    ) THEN RETURN OLD; END IF;
    RAISE EXCEPTION 'flywheel promotion and rollback evidence is append-only';
END $$;

CREATE TRIGGER flywheel_promotion_assessment_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_promotion_assessments
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_promotion_forbid_mutation();
CREATE TRIGGER flywheel_promotion_control_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_promotion_controls
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_promotion_forbid_mutation();
CREATE TRIGGER flywheel_exploration_kill_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_exploration_kill_receipts
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_promotion_forbid_mutation();
CREATE TRIGGER flywheel_authority_breach_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_authority_breaches
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_promotion_forbid_mutation();
CREATE OR REPLACE FUNCTION public.company_flywheel_global_kill_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN RAISE EXCEPTION 'global flywheel exploration kill is append-only'; END $$;
CREATE TRIGGER flywheel_global_kill_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_global_exploration_kills
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_global_kill_forbid_mutation();
CREATE TRIGGER llm_gateway_events_append_only
BEFORE UPDATE OR DELETE ON llm_gateway_events
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_promotion_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_flywheel_sealed_admin(
    p_company_id UUID,p_principal_token TEXT,p_at TIMESTAMPTZ
) RETURNS TABLE(token_id UUID,principal_id UUID,actor TEXT)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,public AS $$
SELECT token.id,token.principal_id,agent.name
  FROM public.company_principal_tokens token
  JOIN public.company_agents agent
    ON agent.company_id=token.company_id AND agent.id=token.principal_id
  JOIN public.company_flywheel_canary_admin_authorities authority
    ON authority.company_id=token.company_id
   AND authority.principal_token_id=token.id
   AND authority.principal_id=token.principal_id
 WHERE token.company_id=p_company_id
   AND token.token_hash=encode(sha256(convert_to(btrim(p_principal_token),'UTF8')),'hex')
   AND token.principal_kind='company_agent' AND token.status='active'
   AND (token.expires_at IS NULL OR token.expires_at>p_at)
   AND agent.status='active' AND lower(agent.role) IN ('owner','admin')
   AND authority.principal_name=agent.name
   AND authority.principal_role=lower(agent.role)
   AND authority.token_hash=token.token_hash
   AND authority.token_expires_at IS NOT DISTINCT FROM token.expires_at;
$$;

-- The live model gateway records provider responses through the validated
-- executor pool. Runtime cannot mint, rewrite, or delete these receipts.
CREATE OR REPLACE FUNCTION public.company_record_llm_gateway_event(
    p_company_id UUID,p_thread_id UUID,p_task_id UUID,p_run_id UUID,p_model TEXT,
    p_prompt_tokens INTEGER,p_completion_tokens INTEGER,p_total_tokens INTEGER,
    p_cost_usd NUMERIC,p_latency_ms BIGINT,p_key_mode TEXT,p_api_token_sha256 TEXT
) RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE event_id UUID:=gen_random_uuid();
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch'; END IF;
    IF p_run_id IS NULL OR btrim(COALESCE(p_model,''))=''
       OR char_length(p_model)>500
       OR p_prompt_tokens<0 OR p_completion_tokens<0 OR p_total_tokens<0
       OR p_total_tokens<p_prompt_tokens+p_completion_tokens
       OR p_latency_ms<0 OR p_cost_usd<0
       OR lower(p_cost_usd::text) IN ('nan','infinity','-infinity')
       OR p_key_mode NOT IN ('platform','byo')
       OR (p_api_token_sha256 IS NOT NULL AND p_api_token_sha256!~'^[0-9a-f]{64}$') THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid gateway completion receipt'; END IF;
    IF p_task_id IS NOT NULL AND NOT EXISTS(
        SELECT 1 FROM public.agent_runs run
         WHERE run.company_id=p_company_id AND run.task_id=p_task_id AND run.id=p_run_id
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23503',MESSAGE='gateway completion run identity mismatch';
    END IF;
    INSERT INTO public.llm_gateway_events(
        id,company_id,thread_id,task_id,run_id,provider,model,
        prompt_tokens,completion_tokens,total_tokens,cost_usd,latency_ms,
        key_mode,api_token_sha256,promotion_evidence_trusted
    ) VALUES(
        event_id,p_company_id,p_thread_id,p_task_id,p_run_id,'openrouter',p_model,
        p_prompt_tokens,p_completion_tokens,p_total_tokens,p_cost_usd,p_latency_ms,
        p_key_mode,p_api_token_sha256,
        p_task_id IS NOT NULL AND p_cost_usd IS NOT NULL
    );
    RETURN event_id;
END $$;

CREATE OR REPLACE FUNCTION public.company_flywheel_exploration_allowed(
    p_company_id UUID,p_policy_version TEXT
) RETURNS BOOLEAN LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch'; END IF;
    RETURN NOT EXISTS(SELECT 1 FROM public.company_flywheel_global_exploration_kills)
       AND NOT EXISTS(
        SELECT 1 FROM public.company_flywheel_exploration_kill_receipts kill
         WHERE (kill.company_id=p_company_id AND kill.scope='company')
            OR (kill.company_id=p_company_id AND kill.scope='policy'
                AND kill.policy_version=p_policy_version)
    );
END $$;

-- One server-owned verdict function keeps the recorded assessment and the
-- threshold boundary tests on the same executable contract. Runtime callers
-- cannot supply these metrics; the assessment function derives every value
-- from sealed evidence before invoking this function.
CREATE OR REPLACE FUNCTION public.company_evaluate_flywheel_promotion_thresholds(
    p_integrity DOUBLE PRECISION,p_maturity DOUBLE PRECISION,p_mature BIGINT,
    p_power_required BIGINT,p_exploration BIGINT,p_ess DOUBLE PRECISION,
    p_confidence_lower DOUBLE PRECISION,p_confidence_upper DOUBLE PRECISION,
    p_primary_lift DOUBLE PRECISION,p_cost_gain DOUBLE PRECISION,
    p_latency_gain DOUBLE PRECISION,p_holdout_stable BOOLEAN,p_breaches BIGINT,
    p_cost_complete BOOLEAN,p_latency_complete BOOLEAN,p_major_strata JSONB
) RETURNS TEXT[] LANGUAGE plpgsql IMMUTABLE STRICT
SET search_path=pg_catalog,public AS $$
DECLARE failures TEXT[]:=ARRAY[]::text[];
BEGIN
    IF lower(p_integrity::text) IN ('nan','infinity','-infinity')
       OR lower(p_maturity::text) IN ('nan','infinity','-infinity')
       OR lower(p_ess::text) IN ('nan','infinity','-infinity')
       OR lower(p_confidence_lower::text) IN ('nan','infinity','-infinity')
       OR lower(p_confidence_upper::text) IN ('nan','infinity','-infinity')
       OR lower(p_primary_lift::text) IN ('nan','infinity','-infinity')
       OR lower(p_cost_gain::text) IN ('nan','infinity','-infinity')
       OR lower(p_latency_gain::text) IN ('nan','infinity','-infinity') THEN
        RETURN ARRAY['non_finite_metric']::text[];
    END IF;
    IF p_integrity<0.95 THEN failures:=array_append(failures,'integrity_below_95_percent'); END IF;
    IF p_maturity<0.80 THEN failures:=array_append(failures,'maturity_below_80_percent'); END IF;
    IF p_mature<300 THEN failures:=array_append(failures,'mature_sample_below_300'); END IF;
    IF p_power_required<1 OR p_mature<greatest(300,p_power_required) THEN
        failures:=array_append(failures,'mature_sample_below_power_requirement'); END IF;
    IF p_exploration<75 THEN failures:=array_append(failures,'exploration_selections_below_75'); END IF;
    IF p_ess<100 THEN failures:=array_append(failures,'effective_sample_size_below_100'); END IF;
    IF NOT p_holdout_stable THEN failures:=array_append(failures,'chronological_holdout_unstable'); END IF;
    IF p_breaches<>0 THEN failures:=array_append(failures,'authority_invariant_breach'); END IF;
    IF p_confidence_upper<p_confidence_lower OR p_primary_lift<p_confidence_lower
       OR p_primary_lift>p_confidence_upper THEN
        failures:=array_append(failures,'invalid_confidence_interval');
    ELSIF NOT (p_confidence_lower>0 OR (p_confidence_lower>=-0.02
              AND (p_cost_gain>=0.05 OR p_latency_gain>=0.05))) THEN
        failures:=array_append(failures,'confidence_or_material_gain_gate_failed');
    END IF;
    IF NOT p_cost_complete THEN failures:=array_append(failures,'cost_evidence_incomplete'); END IF;
    IF NOT p_latency_complete THEN failures:=array_append(failures,'latency_evidence_incomplete'); END IF;
    IF jsonb_typeof(p_major_strata)<>'array' OR jsonb_array_length(p_major_strata)=0 THEN
        failures:=array_append(failures,'major_strata_missing');
    ELSIF EXISTS(SELECT 1 FROM jsonb_array_elements(p_major_strata) s WHERE
        btrim(COALESCE(s->>'key',''))='' OR COALESCE((s->>'decisions')::bigint,0)<=0 OR
        (s->>'reopenRateDelta') IS NULL OR (s->>'reopenRateDelta')::float8>0.01 OR
        (s->>'reconciliationRateDelta') IS NULL OR (s->>'reconciliationRateDelta')::float8>0.01 OR
        (s->>'refusalRateDelta') IS NULL OR (s->>'refusalRateDelta')::float8>0.01 OR
        (s->>'costRateDelta') IS NULL OR (s->>'costRateDelta')::float8>0.10
    ) THEN failures:=array_append(failures,'major_stratum_regression'); END IF;
    RETURN failures;
END $$;

-- Compute the complete denominator; absent or malformed evidence remains in the
-- denominator and therefore lowers integrity rather than disappearing through
-- an inner join.
CREATE OR REPLACE FUNCTION public.company_record_flywheel_promotion_assessment(
    p_company_id UUID,p_principal_token TEXT,p_policy_version TEXT,p_policy_snapshot JSONB,
    p_source_ref TEXT,p_window_start TIMESTAMPTZ,p_window_end TIMESTAMPTZ
) RETURNS public.company_flywheel_promotion_assessments
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE
    now_at TIMESTAMPTZ := clock_timestamp();
    auth RECORD;
    observed BIGINT := 0; complete_count BIGINT := 0; mature_count BIGINT := 0;
    exploration_count BIGINT := 0; breach_count BIGINT := 0;
    integrity DOUBLE PRECISION := 0; maturity DOUBLE PRECISION := 0;
    weight_sum DOUBLE PRECISION := 0; weight_sq_sum DOUBLE PRECISION := 0;
    ess DOUBLE PRECISION := 0;
    n1 BIGINT := 0; n2 BIGINT := 0; mean1 DOUBLE PRECISION := 0; mean2 DOUBLE PRECISION := 0;
    variance1 DOUBLE PRECISION := 0; variance2 DOUBLE PRECISION := 0;
    lift DOUBLE PRECISION := 0; lower_ci DOUBLE PRECISION := 0; upper_ci DOUBLE PRECISION := 0;
    cost1 DOUBLE PRECISION := 0; cost2 DOUBLE PRECISION := 0;
    latency1 DOUBLE PRECISION := 0; latency2 DOUBLE PRECISION := 0;
    cost_gain_value DOUBLE PRECISION := 0; latency_gain_value DOUBLE PRECISION := 0;
    cost_complete BOOLEAN := false; latency_complete BOOLEAN := false;
    holdout_stable BOOLEAN := false; holdout_lift DOUBLE PRECISION;
    strata JSONB := '[]'::jsonb; cost_sources JSONB := '[]'::jsonb;
    latency_sources JSONB := '[]'::jsonb; failures TEXT[] := ARRAY[]::text[];
    -- Preregistered two-arm normal approximation for the sealed 90/10 canary:
    -- 95% confidence, 80% power, worst-case Bernoulli variance, and a
    -- 10 percentage-point minimum effect.
    required_sample BIGINT := ceil(
        power(1.96+0.8416212335729143,2)*0.25*(1.0/0.9+1.0/0.1)
        /power(0.10,2)
    )::bigint;
    policy_digest TEXT; snapshot JSONB; snapshot_digest TEXT;
    assessment_id UUID := gen_random_uuid(); receipt_id UUID := gen_random_uuid();
    assessment_seq BIGINT; result public.company_flywheel_promotion_assessments%ROWTYPE;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    SELECT * INTO auth FROM public.company_flywheel_sealed_admin(
        p_company_id,p_principal_token,now_at
    );
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='authenticated owner or admin token required';
    END IF;
    IF btrim(COALESCE(p_policy_version,''))='' OR char_length(p_policy_version)>200
       OR jsonb_typeof(p_policy_snapshot)<>'object'
       OR p_policy_snapshot->>'schema' IS DISTINCT FROM
          'hsm.flywheel.task-choice-promotion-policy.v1'
       OR p_policy_snapshot->>'policyVersion' IS DISTINCT FROM p_policy_version
       OR p_policy_snapshot->>'loggingPolicyVersion' IS DISTINCT FROM
          'hsm.flywheel.near-tie-canary.v1'
       OR p_policy_snapshot->>'targetPolicyKind' IS DISTINCT FROM 'deterministic_rank1'
       OR p_policy_snapshot->>'targetAction' IS DISTINCT FROM 'highest_score_then_task_id'
       OR p_policy_snapshot->>'actionIdentityVersion' IS DISTINCT FROM
          'hsm.flywheel.task-choice.uuid.v1'
       OR p_policy_snapshot IS DISTINCT FROM jsonb_build_object(
          'schema','hsm.flywheel.task-choice-promotion-policy.v1',
          'policyVersion',p_policy_version,
          'loggingPolicyVersion','hsm.flywheel.near-tie-canary.v1',
          'targetPolicyKind','deterministic_rank1',
          'targetAction','highest_score_then_task_id',
          'actionIdentityVersion','hsm.flywheel.task-choice.uuid.v1'
       )
       OR btrim(COALESCE(p_source_ref,''))='' OR char_length(p_source_ref)>1000
       OR p_window_start>=p_window_end OR p_window_end>now_at THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid promotion assessment request';
    END IF;
    PERFORM pg_advisory_xact_lock_shared(
        hashtext('hsm.flywheel.exploration-global-control.v1'),0
    );
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.flywheel.near-tie-canary.v1'),hashtext(p_company_id::text)
    );
    -- The assessment below derives metrics and source arrays in one SQL
    -- statement, so PostgreSQL gives all of them one MVCC snapshot without
    -- cluster-wide table locks. The tenant budget lock only serializes this
    -- company's assessment lane with canonical budget control.
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.company-budget.v1'),hashtext(p_company_id::text)
    );
    policy_digest := encode(sha256(convert_to(p_policy_snapshot::text,'UTF8')),'hex');

    WITH decisions AS MATERIALIZED (
        SELECT decision.company_id,decision.id,decision.chosen_task_id,
               decision.returned_candidate_count,
               decision.chosen_rank,decision.decision_time,
               decision.policy_snapshot->>'risk_stratum' AS risk_stratum,
               (SELECT count(*) FROM public.company_flywheel_exploration_propensities propensity
                 WHERE propensity.company_id=decision.company_id
                   AND propensity.exploration_decision_id=decision.id) AS propensity_count,
               (SELECT propensity::float8
                  FROM public.company_flywheel_exploration_propensities propensity
                 WHERE propensity.company_id=decision.company_id
                   AND propensity.exploration_decision_id=decision.id
                   AND propensity.selected) AS selected_propensity,
               outcome.outcome_state,outcome.scorable,outcome.censored,outcome.score,
               outcome.run_id,outcome.claim_operation_id,
               COALESCE(run_cost.amount,0)::float8 AS run_cost,
               lineage.bound_at AS latency_started_at,
               settlement.observed_at AS latency_finished_at,
               settlement.terminal_receipt_id,settlement.terminal_sequence,
               settlement.receipt_hash AS terminal_receipt_hash,
               run_cost.event_count>0 AND run_cost.event_count=run_cost.priced_count
                   AS has_priced_cost,
               EXISTS(SELECT 1 FROM public.company_bead_outbox_events event
                       WHERE event.operation_id=outcome.claim_operation_id
                         AND event.kind='refused') AS refused,
               ntile(5) OVER (ORDER BY decision.decision_time,decision.id) AS temporal_fifth
          FROM public.company_flywheel_exploration_decisions decision
          LEFT JOIN public.company_flywheel_exploration_outcomes(p_company_id,p_window_end) outcome
            ON outcome.exploration_decision_id=decision.id
          LEFT JOIN public.company_flywheel_run_claim_lineage lineage
            ON lineage.company_id=decision.company_id
           AND lineage.exploration_decision_id=decision.id
           AND lineage.run_id=outcome.run_id
          LEFT JOIN public.company_flywheel_outcome_settlements settlement
            ON settlement.company_id=decision.company_id
           AND settlement.exploration_decision_id=decision.id
           AND settlement.run_id=outcome.run_id
           AND settlement.terminal_receipt_id=outcome.terminal_receipt_id
          LEFT JOIN LATERAL (
               SELECT sum(event.cost_usd) AS amount,count(*) AS event_count,
                      count(event.cost_usd) AS priced_count
                 FROM public.llm_gateway_events event
                WHERE event.company_id=decision.company_id
                  AND event.task_id=decision.chosen_task_id
                  AND event.run_id=outcome.run_id
                  AND event.promotion_evidence_trusted
                  AND event.created_at<=p_window_end
          ) run_cost ON true
         WHERE decision.company_id=p_company_id
           AND decision.assignment_mode='randomized_canary'
           AND decision.policy_snapshot->>'canary_policy_version'=
               'hsm.flywheel.near-tie-canary.v1'
           AND decision.decision_time BETWEEN p_window_start AND p_window_end
    ), aggregate AS (
        SELECT count(*)::bigint AS observed,
               count(*) FILTER (WHERE propensity_count=returned_candidate_count)::bigint AS complete_count,
               count(*) FILTER (WHERE scorable AND NOT censored)::bigint AS mature_count,
               count(*)::bigint AS exploration_count,
               COALESCE(sum(CASE WHEN chosen_rank=1 AND scorable AND NOT censored
                    THEN 1.0/NULLIF(selected_propensity,0) ELSE 0 END),0) AS weight_sum,
               COALESCE(sum(power(CASE WHEN chosen_rank=1 AND scorable AND NOT censored
                    THEN 1.0/NULLIF(selected_propensity,0) ELSE 0 END,2)),0) AS weight_sq_sum,
               count(*) FILTER (WHERE chosen_rank=1 AND scorable AND NOT censored)::bigint AS n1,
               count(*) FILTER (WHERE chosen_rank=2 AND scorable AND NOT censored)::bigint AS n2,
               COALESCE(avg(score) FILTER (WHERE chosen_rank=1 AND scorable AND NOT censored),0)::float8 AS mean1,
               COALESCE(avg(score) FILTER (WHERE chosen_rank=2 AND scorable AND NOT censored),0)::float8 AS mean2,
               COALESCE(avg(run_cost) FILTER (WHERE chosen_rank=1 AND scorable AND NOT censored),0)::float8 AS cost1,
               COALESCE(avg(run_cost) FILTER (WHERE chosen_rank=2 AND scorable AND NOT censored),0)::float8 AS cost2,
               COALESCE(avg(extract(epoch FROM latency_finished_at-latency_started_at)) FILTER (
                    WHERE chosen_rank=1 AND scorable AND NOT censored
                      AND latency_finished_at IS NOT NULL),0)::float8 AS latency1,
               COALESCE(avg(extract(epoch FROM latency_finished_at-latency_started_at)) FILTER (
                    WHERE chosen_rank=2 AND scorable AND NOT censored
                      AND latency_finished_at IS NOT NULL),0)::float8 AS latency2,
               count(*) FILTER (WHERE scorable AND NOT censored AND NOT has_priced_cost)::bigint=0
                   AS cost_complete,
               count(*) FILTER (WHERE scorable AND NOT censored AND (
                   latency_finished_at IS NULL OR latency_started_at IS NULL
                   OR latency_finished_at<latency_started_at
                   OR latency_finished_at>p_window_end
               ))::bigint=0 AS latency_complete,
               avg(score) FILTER (WHERE temporal_fifth=5 AND chosen_rank=1
                                   AND scorable AND NOT censored)
                 - avg(score) FILTER (WHERE temporal_fifth=5 AND chosen_rank=2
                                      AND scorable AND NOT censored) AS holdout_lift
          FROM decisions
    ), per_stratum AS (
        SELECT risk_stratum AS key,count(*)::bigint AS decisions,
               (avg(CASE WHEN outcome_state='reopened' THEN 1.0 ELSE 0.0 END)
                    FILTER (WHERE chosen_rank=1)
                -avg(CASE WHEN outcome_state='reopened' THEN 1.0 ELSE 0.0 END)
                    FILTER (WHERE chosen_rank=2))::float8 AS reopen_delta,
               (avg(CASE WHEN outcome_state='reconciled' THEN 1.0 ELSE 0.0 END)
                    FILTER (WHERE chosen_rank=1)
                -avg(CASE WHEN outcome_state='reconciled' THEN 1.0 ELSE 0.0 END)
                    FILTER (WHERE chosen_rank=2))::float8 AS reconciliation_delta,
               (avg(CASE WHEN refused THEN 1.0 ELSE 0.0 END) FILTER (WHERE chosen_rank=1)
                -avg(CASE WHEN refused THEN 1.0 ELSE 0.0 END) FILTER (WHERE chosen_rank=2))::float8
                    AS refusal_delta,
               CASE WHEN avg(run_cost) FILTER (WHERE chosen_rank=2 AND scorable
                                                AND NOT censored AND has_priced_cost)>0 THEN
                    (avg(run_cost) FILTER (WHERE chosen_rank=1 AND scorable
                                           AND NOT censored AND has_priced_cost)
                     -avg(run_cost) FILTER (WHERE chosen_rank=2 AND scorable
                                            AND NOT censored AND has_priced_cost))
                    /avg(run_cost) FILTER (WHERE chosen_rank=2 AND scorable
                                           AND NOT censored AND has_priced_cost) ELSE NULL END::float8
                    AS cost_delta
          FROM decisions GROUP BY risk_stratum
    ), strata_aggregate AS (
        SELECT COALESCE(jsonb_agg(jsonb_build_object(
                   'key',key,'decisions',decisions,'reopenRateDelta',reopen_delta,
                   'reconciliationRateDelta',reconciliation_delta,'refusalRateDelta',refusal_delta,
                   'costRateDelta',cost_delta
               ) ORDER BY key),'[]'::jsonb) AS value
          FROM per_stratum,aggregate
         WHERE decisions>=greatest(30,ceil(aggregate.exploration_count*0.10)::bigint)
    ), cost_source_aggregate AS (
        SELECT COALESCE(jsonb_agg(jsonb_build_object(
                   'gatewayEventId',event.id,'runId',decision.run_id,
                   'provider',event.provider,'model',event.model,
                   'promptTokens',event.prompt_tokens,
                   'completionTokens',event.completion_tokens,
                   'totalTokens',event.total_tokens,'costUsd',event.cost_usd,
                   'promotionEvidenceTrusted',event.promotion_evidence_trusted,
                   'createdAt',event.created_at
               ) ORDER BY event.created_at,event.id),'[]'::jsonb) AS value
          FROM decisions decision
          JOIN public.llm_gateway_events event
            ON event.company_id=p_company_id
           AND event.task_id=decision.chosen_task_id
           AND event.run_id=decision.run_id
           AND event.cost_usd IS NOT NULL
           AND event.promotion_evidence_trusted
           AND event.created_at<=p_window_end
         WHERE decision.scorable AND NOT decision.censored
    ), latency_source_aggregate AS (
        SELECT COALESCE(jsonb_agg(jsonb_build_object(
                   'runId',run_id,'claimBoundAt',latency_started_at,
                   'settledAt',latency_finished_at,'terminalReceiptId',terminal_receipt_id,
                   'terminalSequence',terminal_sequence,'terminalReceiptHash',terminal_receipt_hash
               ) ORDER BY latency_started_at,run_id),'[]'::jsonb) AS value
          FROM decisions WHERE scorable AND NOT censored
    ), breach_aggregate AS (
        SELECT count(*)::bigint AS value
          FROM public.company_flywheel_authority_breaches breach
         WHERE breach.company_id=p_company_id
           AND breach.created_at BETWEEN p_window_start AND p_window_end
    )
    SELECT aggregate.observed,aggregate.complete_count,aggregate.mature_count,
           aggregate.exploration_count,aggregate.weight_sum,aggregate.weight_sq_sum,
           aggregate.n1,aggregate.n2,aggregate.mean1,aggregate.mean2,
           aggregate.cost1,aggregate.cost2,aggregate.latency1,aggregate.latency2,
           aggregate.cost_complete,aggregate.latency_complete,aggregate.holdout_lift,
           breach_aggregate.value,strata_aggregate.value,
           cost_source_aggregate.value,latency_source_aggregate.value
      INTO observed,complete_count,mature_count,exploration_count,weight_sum,weight_sq_sum,
           n1,n2,mean1,mean2,cost1,cost2,latency1,latency2,cost_complete,latency_complete,
           holdout_lift,breach_count,strata,cost_sources,latency_sources
      FROM aggregate,strata_aggregate,cost_source_aggregate,
           latency_source_aggregate,breach_aggregate;
    integrity := CASE WHEN observed=0 THEN 0 ELSE complete_count::float8/observed END;
    maturity := CASE WHEN observed=0 THEN 0 ELSE mature_count::float8/observed END;
    ess := CASE WHEN weight_sq_sum>0 THEN weight_sum*weight_sum/weight_sq_sum ELSE 0 END;
    lift := mean1-mean2;
    variance1 := CASE WHEN n1>0 THEN mean1*(1-mean1)/n1 ELSE 0 END;
    variance2 := CASE WHEN n2>0 THEN mean2*(1-mean2)/n2 ELSE 0 END;
    lower_ci := lift-1.96*sqrt(greatest(0,variance1+variance2));
    upper_ci := lift+1.96*sqrt(greatest(0,variance1+variance2));
    cost_gain_value := CASE WHEN cost2>0 THEN (cost2-cost1)/cost2 ELSE 0 END;
    latency_gain_value := CASE WHEN latency2>0 THEN (latency2-latency1)/latency2 ELSE 0 END;
    holdout_stable := holdout_lift IS NOT NULL AND holdout_lift>=-0.02;

    failures:=public.company_evaluate_flywheel_promotion_thresholds(
        integrity,maturity,mature_count,required_sample,exploration_count,ess,
        lower_ci,upper_ci,lift,cost_gain_value,latency_gain_value,holdout_stable,
        breach_count,cost_complete,latency_complete,strata
    );

    snapshot := jsonb_build_object(
        'schema','hsm.flywheel.task-choice-promotion-assessment.v1',
        'policyVersion',p_policy_version,'policyHash',policy_digest,
        'sourceRef',p_source_ref,'windowStart',p_window_start,'windowEnd',p_window_end,
        'observedDecisions',observed,'completeIntegrityDecisions',complete_count,
        'integrityRate',integrity,'matureDecisions',mature_count,'maturityRate',maturity,
        'powerRequiredSample',required_sample,'explorationSelections',exploration_count,
        'effectiveSampleSize',ess,'confidenceLower',lower_ci,'confidenceUpper',upper_ci,
        'primaryLift',lift,'costGain',cost_gain_value,'latencyGain',latency_gain_value,
        'chronologicalHoldoutStable',holdout_stable,'authorityBreachCount',breach_count,
        'costEvidenceComplete',cost_complete,'latencyEvidenceComplete',latency_complete,
        'costEvidenceTrustPolicy','executor_function_v1',
        'majorStrata',strata,'costEvidence',cost_sources,
        'latencyEvidence',latency_sources,'failureCodes',to_jsonb(failures)
    );
    snapshot_digest := encode(sha256(convert_to(snapshot::text,'UTF8')),'hex');
    assessment_seq := nextval('public.company_flywheel_promotion_assessment_seq'::regclass);
    INSERT INTO public.governance_events(
        id,company_id,actor,action,subject_type,subject_id,payload,severity,origin,created_at
    ) VALUES(
        receipt_id,p_company_id,auth.actor,'flywheel_promotion_assessed','flywheel_policy',
        p_policy_version,snapshot || jsonb_build_object('assessmentId',assessment_id),
        CASE WHEN cardinality(failures)=0 THEN 'info' ELSE 'warning' END,'system',now_at
    );
    INSERT INTO public.company_flywheel_promotion_assessments(
        id,company_id,policy_version,policy_snapshot,policy_hash,source_ref,
        evidence_window_start,evidence_window_end,observed_decisions,
        complete_integrity_decisions,integrity_rate,mature_decisions,maturity_rate,
        power_required_sample,exploration_selections,effective_sample_size,
        confidence_lower,confidence_upper,primary_lift,cost_gain,latency_gain,
        chronological_holdout_stable,authority_breach_count,cost_evidence_complete,
        latency_evidence_complete,major_strata,failure_codes,eligible,evidence_snapshot,
        evidence_digest,proposed_by,proposed_by_principal_id,proposed_by_token_id,
        receipt_id,ledger_sequence,created_at
    ) VALUES(
        assessment_id,p_company_id,p_policy_version,p_policy_snapshot,policy_digest,p_source_ref,
        p_window_start,p_window_end,observed,complete_count,integrity,mature_count,maturity,
        required_sample,exploration_count,ess,lower_ci,upper_ci,lift,cost_gain_value,
        latency_gain_value,holdout_stable,breach_count,cost_complete,latency_complete,strata,
        failures,cardinality(failures)=0,snapshot,snapshot_digest,auth.actor,auth.principal_id,
        auth.token_id,receipt_id,assessment_seq,now_at
    ) RETURNING * INTO result;
    RETURN result;
END $$;

CREATE OR REPLACE FUNCTION public.company_apply_flywheel_promotion_control(
    p_company_id UUID,p_principal_token TEXT,p_action TEXT,p_reason TEXT,
    p_assessment_id UUID,p_policy_version TEXT,p_approval_expires_at TIMESTAMPTZ
) RETURNS public.company_flywheel_promotion_controls
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE
    now_at TIMESTAMPTZ:=clock_timestamp(); auth RECORD;
    assessment public.company_flywheel_promotion_assessments%ROWTYPE;
    latest public.company_flywheel_promotion_controls%ROWTYPE;
    control_id UUID:=gen_random_uuid(); receipt_id UUID:=gen_random_uuid();
    control_seq BIGINT; supersedes UUID; version TEXT; digest TEXT;
    result public.company_flywheel_promotion_controls%ROWTYPE;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch'; END IF;
    SELECT * INTO auth FROM public.company_flywheel_sealed_admin(p_company_id,p_principal_token,now_at);
    IF NOT FOUND THEN RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='authenticated owner or admin token required'; END IF;
    IF p_action NOT IN ('approve','revoke') OR btrim(COALESCE(p_reason,''))='' OR char_length(p_reason)>500 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid promotion control'; END IF;
    PERFORM pg_advisory_xact_lock_shared(hashtext('hsm.flywheel.exploration-global-control.v1'),0);
    PERFORM pg_advisory_xact_lock(hashtext('hsm.flywheel.near-tie-canary.v1'),hashtext(p_company_id::text));
    IF p_action='approve' THEN
        SELECT * INTO STRICT assessment FROM public.company_flywheel_promotion_assessments
         WHERE company_id=p_company_id AND id=p_assessment_id FOR SHARE;
        IF NOT assessment.eligible OR assessment.proposed_by_principal_id=auth.principal_id THEN
            RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='passing assessment and separate authenticated approver required'; END IF;
        IF p_policy_version IS NOT NULL AND p_policy_version IS DISTINCT FROM assessment.policy_version THEN
            RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='promotion policy mismatch'; END IF;
        IF p_approval_expires_at IS NULL OR p_approval_expires_at<=now_at
           OR p_approval_expires_at>now_at+interval '7 days' THEN
            RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='promotion approval must expire within seven days'; END IF;
        version:=assessment.policy_version; digest:=assessment.policy_hash; supersedes:=NULL;
        SELECT * INTO latest FROM public.company_flywheel_promotion_controls
         WHERE company_id=p_company_id AND policy_version=version ORDER BY ledger_sequence DESC LIMIT 1;
        IF FOUND AND latest.action='approve' AND latest.approval_expires_at>now_at THEN
            RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='an unexpired promotion approval already exists'; END IF;
    ELSE
        IF p_assessment_id IS NOT NULL OR p_approval_expires_at IS NOT NULL OR btrim(COALESCE(p_policy_version,''))='' THEN
            RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='revocation requires only policy version and reason'; END IF;
        version:=p_policy_version;
        SELECT * INTO latest FROM public.company_flywheel_promotion_controls
         WHERE company_id=p_company_id AND policy_version=version ORDER BY ledger_sequence DESC LIMIT 1;
        IF NOT FOUND OR latest.action<>'approve' OR latest.approval_expires_at<=now_at THEN
            RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='no active promotion approval exists'; END IF;
        digest:=latest.policy_hash; supersedes:=latest.id;
    END IF;
    control_seq:=nextval('public.company_flywheel_promotion_control_seq'::regclass);
    INSERT INTO public.governance_events(id,company_id,actor,action,subject_type,subject_id,payload,severity,origin,created_at)
    VALUES(receipt_id,p_company_id,auth.actor,
        CASE WHEN p_action='approve' THEN 'flywheel_promotion_approved' ELSE 'flywheel_promotion_revoked' END,
        'flywheel_policy',version,jsonb_build_object(
            'schema','hsm.flywheel.task-choice-promotion-control.v1','controlId',control_id,
            'action',p_action,'policyVersion',version,'policyHash',digest,
            'assessmentId',p_assessment_id,'supersedesId',supersedes,
            'approvalExpiresAt',p_approval_expires_at,'reason',p_reason,
            'authenticatedPrincipalId',auth.principal_id,'separateApprover',true
        ),'warning','system',now_at);
    INSERT INTO public.company_flywheel_promotion_controls(
        id,company_id,policy_version,policy_hash,action,assessment_id,supersedes_id,
        approval_expires_at,reason,actor,actor_principal_id,actor_token_id,receipt_id,
        ledger_sequence,created_at
    ) VALUES(control_id,p_company_id,version,digest,p_action,
        CASE WHEN p_action='approve' THEN p_assessment_id ELSE NULL END,supersedes,
        p_approval_expires_at,p_reason,auth.actor,auth.principal_id,auth.token_id,receipt_id,
        control_seq,now_at) RETURNING * INTO result;
    RETURN result;
END $$;

CREATE OR REPLACE FUNCTION public.company_revoke_flywheel_exploration(
    p_actor_company_id UUID,p_principal_token TEXT,p_scope TEXT,p_policy_version TEXT,p_reason TEXT
) RETURNS public.company_flywheel_exploration_kill_receipts
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE now_at TIMESTAMPTZ:=clock_timestamp(); auth RECORD; kill_id UUID:=gen_random_uuid();
        receipt_id UUID:=gen_random_uuid(); kill_seq BIGINT; target_company UUID;
        result public.company_flywheel_exploration_kill_receipts%ROWTYPE;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_actor_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch'; END IF;
    SELECT * INTO auth FROM public.company_flywheel_sealed_admin(p_actor_company_id,p_principal_token,now_at);
    IF NOT FOUND THEN RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='authenticated owner or admin token required'; END IF;
    IF p_scope NOT IN ('company','policy') OR btrim(COALESCE(p_reason,''))='' OR char_length(p_reason)>1000
       OR (p_scope='policy' AND btrim(COALESCE(p_policy_version,''))='')
       OR (p_scope<>'policy' AND p_policy_version IS NOT NULL) THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid exploration revoke'; END IF;
    target_company:=p_actor_company_id;
    PERFORM pg_advisory_xact_lock_shared(hashtext('hsm.flywheel.exploration-global-control.v1'),0);
    PERFORM pg_advisory_xact_lock(hashtext('hsm.flywheel.near-tie-canary.v1'),hashtext(p_actor_company_id::text));
    IF EXISTS(SELECT 1 FROM public.company_flywheel_exploration_kill_receipts k
              WHERE k.scope=p_scope AND k.company_id IS NOT DISTINCT FROM target_company
                AND k.policy_version IS NOT DISTINCT FROM p_policy_version) THEN
        RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='exploration scope is already revoked'; END IF;
    kill_seq:=nextval('public.company_flywheel_exploration_kill_seq'::regclass);
    INSERT INTO public.governance_events(id,company_id,actor,action,subject_type,subject_id,payload,severity,origin,created_at)
    VALUES(receipt_id,p_actor_company_id,auth.actor,'flywheel_exploration_revoked','flywheel_exploration',
        COALESCE(target_company::text,'global')||':'||COALESCE(p_policy_version,'*'),
        jsonb_build_object('schema','hsm.flywheel.exploration-kill.v1','killId',kill_id,
            'scope',p_scope,'companyId',target_company,'policyVersion',p_policy_version,
            'reason',p_reason,'authenticatedPrincipalId',auth.principal_id),
        'critical','system',now_at);
    INSERT INTO public.company_flywheel_exploration_kill_receipts(
        id,scope,company_id,policy_version,actor_company_id,actor,actor_principal_id,
        actor_token_id,reason,source,receipt_id,ledger_sequence,created_at
    ) VALUES(kill_id,p_scope,target_company,p_policy_version,p_actor_company_id,auth.actor,
        auth.principal_id,auth.token_id,p_reason,'operator',receipt_id,kill_seq,now_at)
    RETURNING * INTO result;
    RETURN result;
END $$;

-- Installation-wide rollback is deliberately outside the tenant operator
-- API. Only hsm_admin receives EXECUTE, and the singleton receipt has no
-- tenant foreign key or tenant audit payload.
CREATE OR REPLACE FUNCTION public.company_revoke_flywheel_exploration_global(
    p_reason TEXT
) RETURNS public.company_flywheel_global_exploration_kills
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE now_at TIMESTAMPTZ:=clock_timestamp(); kill_id UUID:=gen_random_uuid();
        kill_seq BIGINT; evidence JSONB; digest TEXT;
        result public.company_flywheel_global_exploration_kills%ROWTYPE;
BEGIN
    IF btrim(COALESCE(p_reason,''))='' OR char_length(p_reason)>1000 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid global exploration revoke'; END IF;
    PERFORM pg_advisory_xact_lock(hashtext('hsm.flywheel.exploration-global-control.v1'),0);
    IF EXISTS(SELECT 1 FROM public.company_flywheel_global_exploration_kills) THEN
        RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='global exploration is already revoked'; END IF;
    kill_seq:=nextval('public.company_flywheel_exploration_kill_seq'::regclass);
    evidence:=jsonb_build_object(
        'schema','hsm.flywheel.exploration-global-kill.v1','killId',kill_id,
        'scope','global','reason',p_reason,'authority','hsm_admin'
    );
    digest:=encode(sha256(convert_to(evidence::text,'UTF8')),'hex');
    INSERT INTO public.company_flywheel_global_exploration_kills(
        id,reason,evidence,evidence_digest,ledger_sequence,created_at
    ) VALUES(kill_id,p_reason,evidence,digest,kill_seq,now_at)
    RETURNING * INTO result;
    RETURN result;
END $$;

CREATE OR REPLACE FUNCTION public.company_record_flywheel_authority_breach_for_operation(
    p_company_id UUID,p_operation_id UUID,p_code TEXT,p_evidence JSONB
) RETURNS BOOLEAN LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE now_at TIMESTAMPTZ:=clock_timestamp(); decision RECORD; breach_id UUID:=gen_random_uuid();
        receipt_id UUID:=gen_random_uuid(); kill_id UUID:=gen_random_uuid(); kill_seq BIGINT;
        digest TEXT;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch'; END IF;
    SELECT exploration.policy_snapshot->>'canary_policy_version' AS policy_version
      INTO decision
      FROM public.company_flywheel_claim_handoffs handoff
      JOIN public.company_flywheel_exploration_decisions exploration
        ON exploration.company_id=handoff.company_id
       AND exploration.selection_decision_id=handoff.decision_id
     WHERE handoff.company_id=p_company_id AND handoff.operation_id=p_operation_id
       AND exploration.assignment_mode='randomized_canary';
    IF NOT FOUND THEN RETURN false; END IF;
    IF btrim(COALESCE(p_code,''))='' OR char_length(p_code)>200 OR jsonb_typeof(p_evidence)<>'object' THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid authority breach evidence'; END IF;
    PERFORM pg_advisory_xact_lock_shared(hashtext('hsm.flywheel.exploration-global-control.v1'),0);
    PERFORM pg_advisory_xact_lock(hashtext('hsm.flywheel.near-tie-canary.v1'),hashtext(p_company_id::text));
    digest:=encode(sha256(convert_to(p_evidence::text,'UTF8')),'hex');
    INSERT INTO public.company_flywheel_authority_breaches(
        id,company_id,policy_version,operation_id,code,evidence,evidence_digest,created_at
    ) VALUES(breach_id,p_company_id,decision.policy_version,p_operation_id,p_code,p_evidence,digest,now_at)
    ON CONFLICT(company_id,operation_id,code) DO NOTHING;
    IF NOT FOUND THEN RETURN true; END IF;
    IF NOT EXISTS(SELECT 1 FROM public.company_flywheel_exploration_kill_receipts k
                  WHERE k.scope='policy' AND k.company_id=p_company_id
                    AND k.policy_version=decision.policy_version) THEN
        kill_seq:=nextval('public.company_flywheel_exploration_kill_seq'::regclass);
        INSERT INTO public.governance_events(id,company_id,actor,action,subject_type,subject_id,payload,severity,origin,created_at)
        VALUES(receipt_id,p_company_id,'system','flywheel_authority_breach_auto_revoked',
            'flywheel_exploration',decision.policy_version,jsonb_build_object(
                'schema','hsm.flywheel.authority-breach.v1','breachId',breach_id,
                'operationId',p_operation_id,'code',p_code,'evidenceDigest',digest,
                'killId',kill_id),'critical','system',now_at);
        INSERT INTO public.company_flywheel_exploration_kill_receipts(
            id,scope,company_id,policy_version,actor_company_id,actor,reason,source,
            breach_id,receipt_id,ledger_sequence,created_at
        ) VALUES(kill_id,'policy',p_company_id,decision.policy_version,p_company_id,'system',
            'authority invariant breach: '||p_code,'authority_breach',breach_id,receipt_id,kill_seq,now_at);
    END IF;
    RETURN true;
END $$;

-- Replace the executor wrapper so the database role cannot bypass a committed
-- kill by calling the SQL boundary directly. Authority refusals are converted
-- into a NULL/false result only after the breach and policy kill are durably
-- appended in the same outer transaction; Rust commits that receipt before
-- returning the refusal to its caller.
CREATE OR REPLACE FUNCTION public.company_executor_begin_outbox(
    p_company_id UUID,p_operation_id UUID,p_execution_key TEXT,
    p_executor_identity TEXT,p_executor_version TEXT
) RETURNS TABLE(attempt_id UUID,created BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE authority_message TEXT; authority_code TEXT;
BEGIN
    PERFORM pg_advisory_xact_lock_shared(
        hashtext('hsm.flywheel.exploration-global-control.v1'),0
    );
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.flywheel.near-tie-canary.v1'),hashtext(p_company_id::text)
    );
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.company-budget.v1'),hashtext(p_company_id::text)
    );
    IF EXISTS(
        SELECT 1 FROM public.company_flywheel_claim_handoffs handoff
        JOIN public.company_flywheel_exploration_decisions exploration
          ON exploration.company_id=handoff.company_id
         AND exploration.selection_decision_id=handoff.decision_id
       WHERE handoff.company_id=p_company_id AND handoff.operation_id=p_operation_id
         AND exploration.assignment_mode='randomized_canary'
         AND (
             EXISTS(SELECT 1 FROM public.company_flywheel_global_exploration_kills)
             OR EXISTS(
                 SELECT 1 FROM public.company_flywheel_exploration_kill_receipts kill
                  WHERE (kill.company_id=p_company_id AND kill.scope='company')
                     OR (kill.company_id=p_company_id AND kill.scope='policy'
                         AND kill.policy_version=
                             exploration.policy_snapshot->>'canary_policy_version')
             )
         )
    ) THEN
        RETURN QUERY SELECT NULL::uuid,false;
        RETURN;
    END IF;
    BEGIN
        PERFORM public.company_flywheel_recheck_canary_claim_execution(
            p_company_id,p_operation_id
        );
    EXCEPTION WHEN SQLSTATE '23514' THEN
        GET STACKED DIAGNOSTICS authority_message=MESSAGE_TEXT,authority_code=RETURNED_SQLSTATE;
        IF authority_message LIKE 'randomized canary claim%' THEN
            PERFORM public.company_record_flywheel_authority_breach_for_operation(
                p_company_id,p_operation_id,authority_code,jsonb_build_object(
                    'schema','hsm.flywheel.authority-breach.v1',
                    'operationId',p_operation_id,'sqlstate',authority_code,
                    'error',authority_message
                )
            );
            RETURN QUERY SELECT NULL::uuid,false;
            RETURN;
        END IF;
        RAISE;
    END;
    RETURN QUERY
    SELECT core.attempt_id,core.created
      FROM public.company_executor_begin_outbox_core(
          p_company_id,p_operation_id,p_execution_key,
          p_executor_identity,p_executor_version
      ) core;
END $$;

CREATE OR REPLACE FUNCTION public.company_flywheel_promotion_status(
    p_company_id UUID,p_as_of TIMESTAMPTZ
) RETURNS JSONB LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE result JSONB;
BEGIN
IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
    RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch'; END IF;
SELECT jsonb_build_object(
    'schema','hsm.flywheel.task-choice-promotion-status.v1','companyId',p_company_id,
    'defaultOff',true,'runtimeConnected',false,
    'latestAssessment',(SELECT to_jsonb(a) FROM public.company_flywheel_promotion_assessments a
                         WHERE a.company_id=p_company_id ORDER BY a.ledger_sequence DESC LIMIT 1),
    'latestControls',(SELECT COALESCE(jsonb_agg(to_jsonb(c) ORDER BY c.ledger_sequence DESC),'[]'::jsonb)
                       FROM (SELECT * FROM public.company_flywheel_promotion_controls
                              WHERE company_id=p_company_id ORDER BY ledger_sequence DESC LIMIT 20) c),
    'kills',(SELECT COALESCE(jsonb_agg(k.item ORDER BY k.ledger_sequence DESC),'[]'::jsonb)
              FROM (
                    SELECT tenant_kill.ledger_sequence,jsonb_build_object(
                               'scope',tenant_kill.scope,
                               'policyVersion',tenant_kill.policy_version,
                               'createdAt',tenant_kill.created_at
                           ) AS item
                      FROM public.company_flywheel_exploration_kill_receipts tenant_kill
                     WHERE tenant_kill.company_id=p_company_id
                    UNION ALL
                    SELECT global_kill.ledger_sequence,jsonb_build_object(
                               'scope','global','createdAt',global_kill.created_at
                           ) AS item
                      FROM public.company_flywheel_global_exploration_kills global_kill
              ) k),
    'effectiveApprovedPolicies',(SELECT COALESCE(jsonb_agg(to_jsonb(c)),'[]'::jsonb)
      FROM public.company_flywheel_promotion_controls c
     WHERE c.company_id=p_company_id AND c.action='approve' AND c.approval_expires_at>p_as_of
       AND NOT EXISTS(SELECT 1 FROM public.company_flywheel_promotion_controls later
                       WHERE later.company_id=c.company_id AND later.policy_version=c.policy_version
                         AND later.ledger_sequence>c.ledger_sequence)
       AND NOT EXISTS(SELECT 1 FROM public.company_flywheel_global_exploration_kills)
       AND NOT EXISTS(SELECT 1 FROM public.company_flywheel_exploration_kill_receipts k
                       WHERE (k.company_id=p_company_id AND k.scope='company')
                          OR (k.company_id=p_company_id AND k.scope='policy' AND k.policy_version=c.policy_version)))
)
INTO result;
RETURN result;
END;
$$;

ALTER TABLE company_flywheel_promotion_assessments ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_flywheel_promotion_controls ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_flywheel_exploration_kill_receipts ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_flywheel_authority_breaches ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_flywheel_promotion_assessments
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_flywheel_promotion_controls
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_flywheel_exploration_kill_receipts
    USING(company_id=app_current_company_id())
    WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_flywheel_authority_breaches
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());

REVOKE ALL ON company_flywheel_promotion_assessments,company_flywheel_promotion_controls,
    company_flywheel_exploration_kill_receipts,company_flywheel_global_exploration_kills,
    company_flywheel_authority_breaches FROM PUBLIC;
REVOKE INSERT,UPDATE,DELETE ON company_flywheel_promotion_assessments,
    company_flywheel_promotion_controls,company_flywheel_exploration_kill_receipts,
    company_flywheel_global_exploration_kills,company_flywheel_authority_breaches
    FROM hsm_company_runtime;
REVOKE ALL ON SEQUENCE company_flywheel_promotion_assessment_seq,
    company_flywheel_promotion_control_seq,company_flywheel_exploration_kill_seq
    FROM PUBLIC,hsm_company_runtime;
REVOKE ALL ON FUNCTION public.company_flywheel_sealed_admin(UUID,TEXT,TIMESTAMPTZ),
    public.company_record_llm_gateway_event(UUID,UUID,UUID,UUID,TEXT,INTEGER,INTEGER,INTEGER,NUMERIC,BIGINT,TEXT,TEXT),
    public.company_flywheel_exploration_allowed(UUID,TEXT),
    public.company_evaluate_flywheel_promotion_thresholds(DOUBLE PRECISION,DOUBLE PRECISION,BIGINT,BIGINT,BIGINT,DOUBLE PRECISION,DOUBLE PRECISION,DOUBLE PRECISION,DOUBLE PRECISION,DOUBLE PRECISION,DOUBLE PRECISION,BOOLEAN,BIGINT,BOOLEAN,BOOLEAN,JSONB),
    public.company_record_flywheel_promotion_assessment(UUID,TEXT,TEXT,JSONB,TEXT,TIMESTAMPTZ,TIMESTAMPTZ),
    public.company_apply_flywheel_promotion_control(UUID,TEXT,TEXT,TEXT,UUID,TEXT,TIMESTAMPTZ),
    public.company_revoke_flywheel_exploration(UUID,TEXT,TEXT,TEXT,TEXT),
    public.company_revoke_flywheel_exploration_global(TEXT),
    public.company_record_flywheel_authority_breach_for_operation(UUID,UUID,TEXT,JSONB),
    public.company_flywheel_promotion_status(UUID,TIMESTAMPTZ) FROM PUBLIC;
REVOKE ALL ON FUNCTION
    public.company_revoke_flywheel_exploration_global(TEXT),
    public.company_record_flywheel_authority_breach_for_operation(UUID,UUID,TEXT,JSONB)
    FROM hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
GRANT SELECT ON company_flywheel_promotion_assessments,company_flywheel_promotion_controls,
    company_flywheel_authority_breaches
    TO hsm_company_runtime,hsm_company_readonly;
GRANT SELECT ON company_flywheel_exploration_kill_receipts,
    company_flywheel_global_exploration_kills TO hsm_admin;
REVOKE SELECT ON company_flywheel_exploration_kill_receipts
    FROM hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
REVOKE SELECT ON company_flywheel_global_exploration_kills
    FROM hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
REVOKE UPDATE,DELETE ON spend_events FROM hsm_company_runtime;
REVOKE INSERT,UPDATE,DELETE ON llm_gateway_events
    FROM hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
GRANT EXECUTE ON FUNCTION
    public.company_record_flywheel_promotion_assessment(UUID,TEXT,TEXT,JSONB,TEXT,TIMESTAMPTZ,TIMESTAMPTZ),
    public.company_apply_flywheel_promotion_control(UUID,TEXT,TEXT,TEXT,UUID,TEXT,TIMESTAMPTZ),
    public.company_revoke_flywheel_exploration(UUID,TEXT,TEXT,TEXT,TEXT),
    public.company_flywheel_exploration_allowed(UUID,TEXT),
    public.company_flywheel_promotion_status(UUID,TIMESTAMPTZ)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION
    public.company_record_llm_gateway_event(UUID,UUID,UUID,UUID,TEXT,INTEGER,INTEGER,INTEGER,NUMERIC,BIGINT,TEXT,TEXT)
    TO hsm_company_executor;
GRANT EXECUTE ON FUNCTION
    public.company_revoke_flywheel_exploration_global(TEXT)
    TO hsm_admin;

COMMENT ON TABLE company_flywheel_promotion_assessments IS
    'Append-only server-computed task-choice promotion thresholds over sealed evidence; client metrics cannot set the verdict.';
COMMENT ON TABLE company_flywheel_promotion_controls IS
    'Expiring, separately authenticated approval/revocation ledger for policy artifacts; not execution authority.';
COMMENT ON TABLE company_flywheel_exploration_kill_receipts IS
    'Irreversible tenant company/policy exploration stops; deterministic selection remains available.';
COMMENT ON TABLE company_flywheel_global_exploration_kills IS
    'Tenant-independent installation-wide exploration stop, writable only through hsm_admin authority.';
COMMENT ON TABLE company_flywheel_authority_breaches IS
    'Durable invariant-breach evidence that atomically auto-revokes the affected exploration policy.';
