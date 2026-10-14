-- Host-owned universal extension telemetry.
--
-- These rows are observations, not extension-authored arbitrary events and not
-- promotion evidence. The host binds every append to a current run-scoped
-- durable capability token. Raw context, prompts, trajectories, verifier
-- bodies, credentials, and secrets have no column; proprietary evidence is
-- referenced only by SHA-256 digest.

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_extension_tokens_telemetry_scope
    ON company_extension_capability_tokens (token_id, company_id);

CREATE TABLE company_extension_telemetry_heads (
    company_id        UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    invocation_id     UUID NOT NULL,
    attempt           BIGINT NOT NULL,
    token_id          UUID NOT NULL,
    extension_row_id  UUID NOT NULL,
    principal_id      UUID NOT NULL,
    task_id           UUID,
    run_id            UUID NOT NULL,
    extension_id      TEXT NOT NULL,
    extension_version TEXT NOT NULL,
    capability        TEXT NOT NULL,
    effect            TEXT NOT NULL,
    last_sequence     BIGINT NOT NULL,
    lifecycle_state   TEXT NOT NULL,
    terminal_status   TEXT,
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, invocation_id, attempt),
    CONSTRAINT company_extension_telemetry_head_token_fk
        FOREIGN KEY (token_id, company_id)
        REFERENCES company_extension_capability_tokens (token_id, company_id)
        ON DELETE RESTRICT,
    CONSTRAINT company_extension_telemetry_head_attempt_chk CHECK (
        attempt BETWEEN 1 AND 9007199254740991
        AND last_sequence BETWEEN 1 AND 9007199254740991
    ),
    CONSTRAINT company_extension_telemetry_head_state_chk CHECK (
        lifecycle_state IN ('active', 'suspended', 'terminal')
        AND ((lifecycle_state = 'terminal') = (terminal_status IS NOT NULL))
        AND (terminal_status IS NULL OR terminal_status IN (
            'succeeded', 'failed', 'cancelled', 'reconciliation_required'
        ))
    )
);

CREATE TABLE company_extension_telemetry (
    event_id                    UUID PRIMARY KEY,
    company_id                  UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    task_id                     UUID,
    run_id                      UUID NOT NULL,
    invocation_id               UUID NOT NULL,
    token_id                    UUID NOT NULL,
    extension_row_id            UUID NOT NULL,
    principal_id                UUID NOT NULL,
    token_generation_epoch      BIGINT NOT NULL,
    extension_id                TEXT NOT NULL,
    extension_version           TEXT NOT NULL,
    sequence                    BIGINT NOT NULL,
    attempt                     BIGINT NOT NULL,
    event_type                  TEXT NOT NULL,
    capability                  TEXT NOT NULL,
    effect                      TEXT NOT NULL,
    routing_mode                TEXT NOT NULL,
    occurred_at                 TIMESTAMPTZ NOT NULL,
    latency_micros              BIGINT NOT NULL,
    cost_microunits             BIGINT NOT NULL,
    retry_count                 BIGINT NOT NULL,
    human_intervention_count    BIGINT NOT NULL,
    terminal_status             TEXT NOT NULL,
    quality_millis              INTEGER,
    verifier_status             TEXT NOT NULL,
    failure_code                TEXT,
    context_digest              TEXT NOT NULL,
    trajectory_digest           TEXT NOT NULL,
    correction_digest           TEXT,
    verifier_evidence_digest    TEXT,
    evidence_authority          TEXT NOT NULL DEFAULT 'observed',
    source_receipt_id           UUID,
    promotion_eligible          BOOLEAN NOT NULL DEFAULT FALSE,
    recorded_at                 TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_extension_telemetry_token_fk
        FOREIGN KEY (token_id, company_id)
        REFERENCES company_extension_capability_tokens (token_id, company_id)
        ON DELETE RESTRICT,
    CONSTRAINT company_extension_telemetry_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_telemetry_task_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES tasks(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_telemetry_run_fk
        FOREIGN KEY (company_id, run_id)
        REFERENCES agent_runs_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_telemetry_source_receipt_fk
        FOREIGN KEY (company_id, source_receipt_id)
        REFERENCES governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_telemetry_identity_chk CHECK (
        char_length(extension_id) BETWEEN 1 AND 256
        AND extension_id ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        AND char_length(extension_version) BETWEEN 1 AND 256
        AND extension_version ~ '^[!-~]+$'
        AND char_length(capability) BETWEEN 1 AND 256
        AND capability ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        AND (failure_code IS NULL OR (
            char_length(failure_code) BETWEEN 1 AND 256
            AND failure_code ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        ))
    ),
    CONSTRAINT company_extension_telemetry_sequence_chk CHECK (
        sequence BETWEEN 1 AND 9007199254740991
        AND attempt BETWEEN 1 AND 9007199254740991
        AND token_generation_epoch >= 0
    ),
    CONSTRAINT company_extension_telemetry_economics_chk CHECK (
        latency_micros BETWEEN 0 AND 9007199254740991
        AND cost_microunits BETWEEN 0 AND 9007199254740991
        AND retry_count BETWEEN 0 AND 9007199254740991
        AND human_intervention_count BETWEEN 0 AND 9007199254740991
        AND (quality_millis IS NULL OR quality_millis BETWEEN 0 AND 1000)
    ),
    CONSTRAINT company_extension_telemetry_event_chk CHECK (event_type IN (
        'invocation_started', 'capability_requested', 'capability_admitted',
        'capability_denied', 'external_call_started', 'external_call_completed',
        'artifact_produced', 'invocation_suspended', 'invocation_resumed',
        'invocation_cancelled', 'invocation_completed', 'invocation_failed',
        'verification_completed'
    )),
    CONSTRAINT company_extension_telemetry_effect_chk CHECK (effect IN (
        'pure', 'read_only', 'local_artifact', 'database_mutation',
        'workspace_mutation', 'external_mutation', 'financial_effect',
        'communication_effect', 'identity_or_permission_change',
        'destructive_effect'
    )),
    CONSTRAINT company_extension_telemetry_routing_chk CHECK (routing_mode IN (
        'model', 'tool', 'retrieval', 'fine_tune', 'test_time_compute',
        'workflow', 'hybrid'
    )),
    CONSTRAINT company_extension_telemetry_terminal_chk CHECK (terminal_status IN (
        'non_terminal', 'succeeded', 'failed', 'cancelled',
        'reconciliation_required'
    )),
    CONSTRAINT company_extension_telemetry_verifier_chk CHECK (verifier_status IN (
        'not_run', 'pending', 'passed', 'failed', 'inconclusive'
    )),
    CONSTRAINT company_extension_telemetry_digest_chk CHECK (
        context_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND trajectory_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND (correction_digest IS NULL
             OR correction_digest ~ '^sha256:[A-Fa-f0-9]{64}$')
        AND (verifier_evidence_digest IS NULL
             OR verifier_evidence_digest ~ '^sha256:[A-Fa-f0-9]{64}$')
    ),
    CONSTRAINT company_extension_telemetry_terminal_shape_chk CHECK (
        (event_type = 'invocation_completed' AND terminal_status = 'succeeded')
        OR (event_type = 'invocation_failed'
            AND terminal_status IN ('failed', 'reconciliation_required'))
        OR (event_type = 'invocation_cancelled' AND terminal_status = 'cancelled')
        OR (event_type = 'verification_completed'
            AND terminal_status IN ('succeeded', 'failed', 'reconciliation_required'))
        OR (event_type NOT IN (
                'invocation_completed', 'invocation_failed',
                'invocation_cancelled', 'verification_completed'
            ) AND terminal_status = 'non_terminal')
    ),
    CONSTRAINT company_extension_telemetry_failure_shape_chk CHECK (
        ((event_type = 'capability_denied'
          OR terminal_status IN ('failed', 'cancelled', 'reconciliation_required'))
         AND failure_code IS NOT NULL)
        OR ((event_type <> 'capability_denied'
             AND terminal_status NOT IN ('failed', 'cancelled', 'reconciliation_required'))
            AND failure_code IS NULL)
    ),
    CONSTRAINT company_extension_telemetry_verifier_shape_chk CHECK (
        ((verifier_status IN ('passed', 'failed', 'inconclusive'))
         = (verifier_evidence_digest IS NOT NULL))
        AND (event_type <> 'verification_completed'
             OR verifier_status IN ('passed', 'failed', 'inconclusive'))
    ),
    -- This first slice is deliberately observation-only. Cost, quality, and
    -- verifier values cannot enter promotion/evaluation until a later host
    -- instrumenter binds them to authoritative settlement/verifier receipts.
    CONSTRAINT company_extension_telemetry_authority_chk CHECK (
        evidence_authority = 'observed'
        AND source_receipt_id IS NULL
        AND promotion_eligible = FALSE
    ),
    CONSTRAINT uq_company_extension_telemetry_sequence
        UNIQUE (company_id, invocation_id, attempt, sequence)
);

CREATE INDEX idx_company_extension_telemetry_run
    ON company_extension_telemetry(company_id, run_id, invocation_id, attempt, sequence);

CREATE INDEX idx_company_extension_telemetry_pareto
    ON company_extension_telemetry(
        company_id, promotion_eligible, capability, terminal_status,
        verifier_status, occurred_at DESC
    );

CREATE OR REPLACE FUNCTION company_append_extension_telemetry()
RETURNS TRIGGER
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    stored_token RECORD;
    authority RECORD;
    head RECORD;
    previous_attempt RECORD;
    next_state TEXT;
    next_terminal TEXT;
BEGIN
    -- Serialize against kill-switch insert/update/delete. Token revocation and
    -- trust transitions serialize through the row locks below.
    LOCK TABLE public.company_extension_kill_switches IN SHARE MODE;

    SELECT token.extension_row_id, token.principal_id, token.task_id,
           token.run_id, token.extension_id, token.extension_version,
           token.grants, token.expires_at, token.generation_epoch, token.revoked
           ,token.rollout_id,token.rollout_state_version,
           token.provider_resolution_receipt_id
      INTO stored_token
      FROM public.company_extension_capability_tokens token
     WHERE token.token_id = NEW.token_id
       AND token.company_id = NEW.company_id
     FOR SHARE;
    IF NOT FOUND
       OR stored_token.revoked
       OR stored_token.expires_at <= clock_timestamp()
       OR stored_token.run_id IS NULL
       OR stored_token.extension_row_id IS DISTINCT FROM NEW.extension_row_id
       OR stored_token.principal_id IS DISTINCT FROM NEW.principal_id
       OR stored_token.task_id IS DISTINCT FROM NEW.task_id
       OR stored_token.run_id IS DISTINCT FROM NEW.run_id
       OR stored_token.extension_id IS DISTINCT FROM NEW.extension_id
       OR stored_token.extension_version IS DISTINCT FROM NEW.extension_version
       OR stored_token.generation_epoch IS DISTINCT FROM NEW.token_generation_epoch
       OR NOT EXISTS (
           SELECT 1 FROM jsonb_array_elements(stored_token.grants) grant_row
            WHERE grant_row ->> 'capability' = NEW.capability
              AND grant_row ->> 'effect' = NEW.effect
       ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension telemetry token authority is stale or mismatched';
    END IF;
    IF (stored_token.rollout_id IS NULL)
       <> (stored_token.rollout_state_version IS NULL)
       OR (stored_token.rollout_id IS NULL)
          <> (stored_token.provider_resolution_receipt_id IS NULL) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension telemetry token rollout binding is incomplete';
    END IF;

    SELECT extension.status, extension.generation_epoch,
           extension.granted_capabilities, extension.manifest
      INTO authority
      FROM public.company_extensions extension
     WHERE extension.id = NEW.extension_row_id
       AND extension.company_id = NEW.company_id
       AND extension.extension_id = NEW.extension_id
       AND extension.version = NEW.extension_version
     FOR SHARE;
    IF NOT FOUND OR authority.status <> 'trusted'
       OR authority.generation_epoch IS DISTINCT FROM NEW.token_generation_epoch
       OR NOT (authority.granted_capabilities ? NEW.capability)
       OR NOT EXISTS (
           SELECT 1
             FROM jsonb_array_elements(
                 COALESCE(authority.manifest #> '{spec,capabilities}', '[]'::jsonb)
             ) manifest_capability
            WHERE manifest_capability ->> 'id' = NEW.capability
              AND manifest_capability ->> 'effect' = NEW.effect
       )
       OR EXISTS (
           SELECT 1
             FROM jsonb_array_elements(stored_token.grants) token_grant
            WHERE NOT (authority.granted_capabilities ? (token_grant ->> 'capability'))
               OR NOT EXISTS (
                   SELECT 1
                     FROM jsonb_array_elements(
                         COALESCE(authority.manifest #> '{spec,capabilities}', '[]'::jsonb)
                     ) manifest_capability
                    WHERE manifest_capability ->> 'id' = token_grant ->> 'capability'
                      AND manifest_capability ->> 'effect' = token_grant ->> 'effect'
               )
       ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension telemetry requires current trusted extension authority';
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.company_extension_kill_switches kill
         WHERE kill.active AND (
            kill.scope = 'global'
            OR (kill.scope = 'company' AND kill.company_id = NEW.company_id)
            OR (kill.scope = 'extension' AND kill.company_id = NEW.company_id
                AND kill.extension_id = NEW.extension_id)
            OR (kill.scope = 'version' AND kill.company_id = NEW.company_id
                AND kill.extension_id = NEW.extension_id
                AND kill.version = NEW.extension_version)
            OR (kill.scope = 'run' AND kill.company_id = NEW.company_id
                AND kill.run_id = NEW.run_id)
         )
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension telemetry is vetoed by an active kill switch';
    END IF;
    IF stored_token.rollout_id IS NOT NULL THEN
        IF NOT EXISTS (
            SELECT 1
              FROM public.company_extension_tenant_rollouts rollout
              JOIN public.governance_events_stored receipt
                ON receipt.company_id = rollout.company_id
               AND receipt.id = stored_token.provider_resolution_receipt_id
             WHERE rollout.company_id = NEW.company_id
               AND rollout.rollout_id = stored_token.rollout_id
               AND rollout.extension_row_id = NEW.extension_row_id
               AND rollout.state_version = stored_token.rollout_state_version
               AND rollout.admitted_generation_epoch = NEW.token_generation_epoch
               AND rollout.conformance_expires_at > clock_timestamp()
               AND rollout.status IN ('active','canary')
               AND (rollout.status <> 'canary'
                    OR (rollout.canary_started_at <= clock_timestamp()
                        AND rollout.canary_ends_at > clock_timestamp()))
               AND receipt.origin = 'system'
               AND receipt.action = 'extension_provider_resolution'
               AND receipt.subject_type = 'extension_capability'
               AND receipt.payload #>> '{resolution,selected,extensionId}' = NEW.extension_id
               AND receipt.payload #>> '{resolution,selected,extensionVersion}' = NEW.extension_version
               AND EXISTS (
                   SELECT 1
                     FROM jsonb_array_elements(
                         COALESCE(receipt.payload -> 'authoritativeProjections','[]'::jsonb)
                     ) projection
                    WHERE projection ->> 'rolloutId' = rollout.rollout_id::text
                      AND projection ->> 'rolloutStateVersion' = rollout.state_version::text
                      AND projection ->> 'extensionRowId' = NEW.extension_row_id::text
               )
        ) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension telemetry provider authority is stale or mismatched';
        END IF;
    END IF;

    SELECT * INTO head
      FROM public.company_extension_telemetry_heads current_head
     WHERE current_head.company_id = NEW.company_id
       AND current_head.invocation_id = NEW.invocation_id
       AND current_head.attempt = NEW.attempt
     FOR UPDATE;

    next_terminal := NULLIF(NEW.terminal_status, 'non_terminal');
    next_state := CASE
        WHEN next_terminal IS NOT NULL THEN 'terminal'
        WHEN NEW.event_type = 'invocation_suspended' THEN 'suspended'
        ELSE 'active'
    END;

    IF NOT FOUND THEN
        IF NEW.sequence <> 1 OR NEW.event_type <> 'invocation_started'
           OR next_state <> 'active' THEN
            RAISE EXCEPTION 'extension telemetry attempt must begin with sequence 1 invocation_started';
        END IF;
        IF NEW.attempt > 1 THEN
            SELECT * INTO previous_attempt
              FROM public.company_extension_telemetry_heads prior
             WHERE prior.company_id = NEW.company_id
               AND prior.invocation_id = NEW.invocation_id
               AND prior.attempt = NEW.attempt - 1
             FOR SHARE;
            IF NOT FOUND
               OR previous_attempt.terminal_status NOT IN ('failed', 'cancelled')
               OR previous_attempt.token_id IS DISTINCT FROM NEW.token_id
               OR previous_attempt.extension_row_id IS DISTINCT FROM NEW.extension_row_id
               OR previous_attempt.run_id IS DISTINCT FROM NEW.run_id
               OR previous_attempt.capability IS DISTINCT FROM NEW.capability
               OR previous_attempt.effect IS DISTINCT FROM NEW.effect THEN
                RAISE EXCEPTION 'extension telemetry retry lacks one exact retryable prior attempt';
            END IF;
        ELSIF EXISTS (
            SELECT 1 FROM public.company_extension_telemetry_heads prior
             WHERE prior.company_id = NEW.company_id
               AND prior.invocation_id = NEW.invocation_id
        ) THEN
            RAISE EXCEPTION 'extension telemetry invocation already has an attempt';
        END IF;
        INSERT INTO public.company_extension_telemetry_heads (
            company_id, invocation_id, attempt, token_id, extension_row_id,
            principal_id, task_id, run_id, extension_id, extension_version,
            capability, effect, last_sequence, lifecycle_state, terminal_status
        ) VALUES (
            NEW.company_id, NEW.invocation_id, NEW.attempt, NEW.token_id,
            NEW.extension_row_id, NEW.principal_id, NEW.task_id, NEW.run_id,
            NEW.extension_id, NEW.extension_version, NEW.capability, NEW.effect,
            NEW.sequence, next_state, next_terminal
        );
    ELSE
        IF ROW(head.token_id, head.extension_row_id, head.principal_id, head.task_id,
               head.run_id, head.extension_id, head.extension_version,
               head.capability, head.effect)
           IS DISTINCT FROM
           ROW(NEW.token_id, NEW.extension_row_id, NEW.principal_id, NEW.task_id,
               NEW.run_id, NEW.extension_id, NEW.extension_version,
               NEW.capability, NEW.effect) THEN
            RAISE EXCEPTION 'extension telemetry attempt identity is immutable';
        END IF;
        IF head.lifecycle_state = 'terminal' THEN
            RAISE EXCEPTION 'extension telemetry cannot append after terminal outcome';
        END IF;
        IF NEW.sequence <> head.last_sequence + 1 THEN
            RAISE EXCEPTION 'extension telemetry sequence must advance contiguously';
        END IF;
        IF NEW.event_type = 'invocation_started'
           OR (head.lifecycle_state = 'active' AND NEW.event_type = 'invocation_resumed')
           OR (head.lifecycle_state = 'suspended'
               AND NEW.event_type NOT IN (
                   'invocation_resumed', 'invocation_cancelled', 'invocation_failed'
               )) THEN
            RAISE EXCEPTION 'illegal extension telemetry lifecycle transition';
        END IF;
        UPDATE public.company_extension_telemetry_heads
           SET last_sequence = NEW.sequence,
               lifecycle_state = next_state,
               terminal_status = next_terminal,
               updated_at = clock_timestamp()
         WHERE company_id = NEW.company_id
           AND invocation_id = NEW.invocation_id
           AND attempt = NEW.attempt;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_append_extension_telemetry
    BEFORE INSERT ON company_extension_telemetry
    FOR EACH ROW EXECUTE FUNCTION company_append_extension_telemetry();

-- Only the trusted host runtime can call this projection function. It derives
-- durable token/extension/principal/generation provenance in the trigger and
-- keeps the underlying table's INSERT privilege unavailable to runtime.
CREATE OR REPLACE FUNCTION company_record_extension_telemetry(
    p_event_id UUID,p_company_id UUID,p_task_id UUID,p_run_id UUID,
    p_invocation_id UUID,p_token_id UUID,p_extension_row_id UUID,
    p_principal_id UUID,p_token_generation_epoch BIGINT,p_extension_id TEXT,
    p_extension_version TEXT,p_sequence BIGINT,p_attempt BIGINT,
    p_event_type TEXT,p_capability TEXT,p_effect TEXT,p_routing_mode TEXT,
    p_occurred_at TIMESTAMPTZ,p_latency_micros BIGINT,p_cost_microunits BIGINT,
    p_retry_count BIGINT,p_human_intervention_count BIGINT,p_terminal_status TEXT,
    p_quality_millis INTEGER,p_verifier_status TEXT,p_failure_code TEXT,
    p_context_digest TEXT,p_trajectory_digest TEXT,p_correction_digest TEXT,
    p_verifier_evidence_digest TEXT
) RETURNS TIMESTAMPTZ
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    stored_at TIMESTAMPTZ;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension telemetry requires exact host tenant context';
    END IF;
    INSERT INTO public.company_extension_telemetry (
        event_id,company_id,task_id,run_id,invocation_id,token_id,
        extension_row_id,principal_id,token_generation_epoch,extension_id,
        extension_version,sequence,attempt,event_type,capability,effect,
        routing_mode,occurred_at,latency_micros,cost_microunits,retry_count,
        human_intervention_count,terminal_status,quality_millis,verifier_status,
        failure_code,context_digest,trajectory_digest,correction_digest,
        verifier_evidence_digest
    ) VALUES (
        p_event_id,p_company_id,p_task_id,p_run_id,p_invocation_id,p_token_id,
        p_extension_row_id,p_principal_id,p_token_generation_epoch,p_extension_id,
        p_extension_version,p_sequence,p_attempt,p_event_type,p_capability,p_effect,
        p_routing_mode,p_occurred_at,p_latency_micros,p_cost_microunits,p_retry_count,
        p_human_intervention_count,p_terminal_status,p_quality_millis,p_verifier_status,
        p_failure_code,p_context_digest,p_trajectory_digest,p_correction_digest,
        p_verifier_evidence_digest
    ) RETURNING recorded_at INTO stored_at;
    RETURN stored_at;
END;
$$;

CREATE OR REPLACE FUNCTION company_extension_telemetry_append_only_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'extension telemetry is append-only';
END;
$$;

CREATE TRIGGER trg_company_extension_telemetry_append_only
    BEFORE UPDATE OR DELETE ON company_extension_telemetry
    FOR EACH ROW EXECUTE FUNCTION company_extension_telemetry_append_only_guard();

ALTER TABLE company_extension_telemetry ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_extension_telemetry_heads ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_extension_telemetry
    USING (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_extension_telemetry_heads
    USING (company_id = app_current_company_id());

REVOKE ALL ON company_extension_telemetry FROM PUBLIC;
REVOKE ALL ON company_extension_telemetry_heads FROM PUBLIC;
GRANT SELECT ON company_extension_telemetry TO hsm_company_runtime;
GRANT SELECT ON company_extension_telemetry_heads TO hsm_company_runtime;
REVOKE INSERT ON company_extension_telemetry FROM hsm_company_runtime;
REVOKE INSERT, UPDATE, DELETE ON company_extension_telemetry_heads FROM hsm_company_runtime;
GRANT SELECT ON company_extension_telemetry TO hsm_admin;
GRANT SELECT ON company_extension_telemetry_heads TO hsm_admin;
REVOKE INSERT, UPDATE, DELETE ON company_extension_telemetry FROM hsm_admin;
REVOKE INSERT, UPDATE, DELETE ON company_extension_telemetry_heads FROM hsm_admin;
REVOKE ALL ON FUNCTION company_append_extension_telemetry() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_record_extension_telemetry(
    UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID,BIGINT,TEXT,TEXT,BIGINT,BIGINT,
    TEXT,TEXT,TEXT,TEXT,TIMESTAMPTZ,BIGINT,BIGINT,BIGINT,BIGINT,TEXT,
    INTEGER,TEXT,TEXT,TEXT,TEXT,TEXT,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_extension_telemetry_append_only_guard() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_record_extension_telemetry(
    UUID,UUID,UUID,UUID,UUID,UUID,UUID,UUID,BIGINT,TEXT,TEXT,BIGINT,BIGINT,
    TEXT,TEXT,TEXT,TEXT,TIMESTAMPTZ,BIGINT,BIGINT,BIGINT,BIGINT,TEXT,
    INTEGER,TEXT,TEXT,TEXT,TEXT,TEXT,TEXT
) TO hsm_company_runtime;
