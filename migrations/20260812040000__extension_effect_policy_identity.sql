-- Bind every newly prepared universal-extension effect operation to the exact
-- host-composed policy input, extension advice set, and effective result that
-- authorized it. Existing rows predate this contract and remain explicitly
-- all-NULL; the insert guard refuses new unbound or partially bound rows.

-- Byte-for-byte companion to hsm_api_contract::extension::canonical_json_bytes:
-- recursively sort object keys, retain array order, and emit compact JSON.
-- Keeping this implementation in the governed migration lets database guards
-- prove Rust-generated SHA-256 evidence instead of trusting supplied strings.
CREATE OR REPLACE FUNCTION public.company_extension_canonical_json(p_value JSONB)
RETURNS TEXT
LANGUAGE plpgsql
IMMUTABLE
STRICT
SET search_path=pg_catalog,public
AS $$
DECLARE
    canonical TEXT;
BEGIN
    CASE jsonb_typeof(p_value)
        WHEN 'object' THEN
            SELECT '{' || COALESCE(string_agg(
                       to_jsonb(entry.key)::TEXT || ':' ||
                       public.company_extension_canonical_json(entry.value),
                       ',' ORDER BY entry.key COLLATE "C"
                   ),'') || '}'
              INTO canonical
              FROM jsonb_each(p_value) entry;
        WHEN 'array' THEN
            SELECT '[' || COALESCE(string_agg(
                       public.company_extension_canonical_json(entry.value),
                       ',' ORDER BY entry.ordinality
                   ),'') || ']'
              INTO canonical
              FROM jsonb_array_elements(p_value) WITH ORDINALITY entry(value,ordinality);
        ELSE
            canonical := p_value::TEXT;
    END CASE;
    RETURN canonical;
END;
$$;

CREATE TABLE public.company_extension_effect_policies (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    capability TEXT NOT NULL,
    effect TEXT NOT NULL,
    decision TEXT NOT NULL,
    state_version BIGINT NOT NULL DEFAULT 1,
    policy_digest TEXT NOT NULL,
    latest_receipt_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, capability, effect),
    CONSTRAINT extension_effect_policy_receipt_fk
        FOREIGN KEY (company_id, latest_receipt_id)
        REFERENCES public.governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT extension_effect_policy_shape_chk CHECK (
        capability ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        AND effect IN ('pure','read_only','local_artifact','database_mutation',
                       'workspace_mutation','external_mutation','financial_effect',
                       'communication_effect','identity_or_permission_change',
                       'destructive_effect')
        AND decision IN ('allow','require_human_approval','deny')
        AND state_version >= 1
        AND policy_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
    )
);

CREATE TABLE public.company_extension_effect_policy_events (
    event_id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    capability TEXT NOT NULL,
    effect TEXT NOT NULL,
    sequence BIGINT NOT NULL,
    decision TEXT NOT NULL,
    policy_digest TEXT NOT NULL,
    receipt_id UUID NOT NULL,
    actor TEXT NOT NULL,
    reason TEXT NOT NULL,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, capability, effect, sequence),
    CONSTRAINT extension_effect_policy_event_projection_fk
        FOREIGN KEY (company_id, capability, effect)
        REFERENCES public.company_extension_effect_policies(company_id, capability, effect)
        DEFERRABLE INITIALLY DEFERRED,
    CONSTRAINT extension_effect_policy_event_receipt_fk
        FOREIGN KEY (company_id, receipt_id)
        REFERENCES public.governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT extension_effect_policy_event_shape_chk CHECK (
        sequence >= 1
        AND decision IN ('allow','require_human_approval','deny')
        AND policy_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND char_length(btrim(actor)) BETWEEN 1 AND 256
        AND char_length(btrim(reason)) BETWEEN 1 AND 2048
    )
);

-- Capability-token identity and authority bindings are immutable. Runtime may
-- perform the one supported mutation: a single false -> true revocation that
-- supplies revoked_at. This closes grant/audience/expiry/rollout rewrites.
CREATE OR REPLACE FUNCTION public.company_extension_capability_token_guard()
RETURNS TRIGGER LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='DELETE' THEN
        RAISE EXCEPTION 'extension capability tokens cannot be deleted';
    ELSIF TG_OP='UPDATE' THEN
        IF ROW(NEW.token_id,NEW.company_id,NEW.extension_row_id,NEW.principal_id,
               NEW.task_id,NEW.run_id,NEW.extension_id,NEW.extension_version,
               NEW.grants,NEW.audience,NEW.issued_at,NEW.expires_at,
               NEW.generation_epoch,NEW.delegable,NEW.created_at,NEW.rollout_id,
               NEW.rollout_state_version,NEW.provider_resolution_receipt_id)
           IS DISTINCT FROM
           ROW(OLD.token_id,OLD.company_id,OLD.extension_row_id,OLD.principal_id,
               OLD.task_id,OLD.run_id,OLD.extension_id,OLD.extension_version,
               OLD.grants,OLD.audience,OLD.issued_at,OLD.expires_at,
               OLD.generation_epoch,OLD.delegable,OLD.created_at,OLD.rollout_id,
               OLD.rollout_state_version,OLD.provider_resolution_receipt_id)
           OR OLD.revoked
           OR NOT NEW.revoked
           OR OLD.revoked_at IS NOT NULL
           OR NEW.revoked_at IS NULL THEN
            RAISE EXCEPTION 'extension capability token authority is immutable; only one-shot revocation is allowed';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_company_extension_capability_token_guard
    ON public.company_extension_capability_tokens;
CREATE TRIGGER trg_company_extension_capability_token_guard
BEFORE UPDATE OR DELETE ON public.company_extension_capability_tokens
FOR EACH ROW EXECUTE FUNCTION public.company_extension_capability_token_guard();

CREATE OR REPLACE FUNCTION public.company_extension_effect_policy_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'tenant extension effect policies cannot be deleted';
    ELSIF TG_OP = 'UPDATE' THEN
        IF ROW(NEW.company_id,NEW.capability,NEW.effect,NEW.created_at)
           IS DISTINCT FROM
           ROW(OLD.company_id,OLD.capability,OLD.effect,OLD.created_at) THEN
            RAISE EXCEPTION 'tenant extension effect policy identity is immutable';
        END IF;
        IF NEW.state_version <> OLD.state_version + 1 THEN
            RAISE EXCEPTION 'tenant extension effect policy version must advance exactly once';
        END IF;
        IF NEW.latest_receipt_id = OLD.latest_receipt_id THEN
            RAISE EXCEPTION 'tenant extension effect policy update requires a new receipt';
        END IF;
    ELSIF NEW.state_version <> 1 THEN
        RAISE EXCEPTION 'tenant extension effect policy must begin at version 1';
    END IF;

    IF NOT EXISTS (
        SELECT 1
          FROM public.governance_events_stored receipt
         WHERE receipt.id=NEW.latest_receipt_id
           AND receipt.company_id=NEW.company_id
           AND receipt.origin='system'
           AND receipt.action='authored_extension_effect_policy_recorded'
           AND receipt.subject_type='company_extension_effect_policy'
           AND receipt.subject_id=NEW.capability || ':' || NEW.effect
           AND receipt.payload ->> 'capability'=NEW.capability
           AND receipt.payload ->> 'effect'=NEW.effect
           AND receipt.payload ->> 'decision'=NEW.decision
           AND receipt.payload ->> 'state_version'=NEW.state_version::text
           AND receipt.payload ->> 'policy_digest'=NEW.policy_digest
    ) THEN
        RAISE EXCEPTION 'tenant extension effect policy requires its exact system receipt';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_extension_effect_policy_guard
BEFORE INSERT OR UPDATE OR DELETE ON public.company_extension_effect_policies
FOR EACH ROW EXECUTE FUNCTION public.company_extension_effect_policy_guard();

CREATE OR REPLACE FUNCTION public.company_extension_effect_policy_event_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'tenant extension effect policy events are append-only';
    END IF;
    PERFORM 1 FROM public.company_extension_effect_policies policy
     WHERE policy.company_id=NEW.company_id
       AND policy.capability=NEW.capability AND policy.effect=NEW.effect
     FOR UPDATE;
    IF NEW.sequence <> COALESCE((
        SELECT max(event.sequence)+1
          FROM public.company_extension_effect_policy_events event
         WHERE event.company_id=NEW.company_id
           AND event.capability=NEW.capability
           AND event.effect=NEW.effect
    ),1) THEN
        RAISE EXCEPTION 'tenant extension effect policy event sequence must be contiguous';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.governance_events_stored receipt
         WHERE receipt.id=NEW.receipt_id AND receipt.company_id=NEW.company_id
           AND receipt.origin='system'
           AND receipt.action='authored_extension_effect_policy_recorded'
           AND receipt.actor=NEW.actor
           AND receipt.subject_type='company_extension_effect_policy'
           AND receipt.subject_id=NEW.capability || ':' || NEW.effect
           AND receipt.payload ->> 'capability'=NEW.capability
           AND receipt.payload ->> 'effect'=NEW.effect
           AND receipt.payload ->> 'decision'=NEW.decision
           AND receipt.payload ->> 'state_version'=NEW.sequence::text
           AND receipt.payload ->> 'policy_digest'=NEW.policy_digest
           AND receipt.payload ->> 'reason'=NEW.reason
    ) THEN
        RAISE EXCEPTION 'tenant extension effect policy event requires its exact system receipt';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_extension_effect_policy_event_guard
BEFORE INSERT OR UPDATE OR DELETE ON public.company_extension_effect_policy_events
FOR EACH ROW EXECUTE FUNCTION public.company_extension_effect_policy_event_guard();

CREATE OR REPLACE FUNCTION public.company_extension_effect_policy_requires_event()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_extension_effect_policy_events event
         WHERE event.company_id=NEW.company_id
           AND event.capability=NEW.capability
           AND event.effect=NEW.effect
           AND event.sequence=NEW.state_version
           AND event.decision=NEW.decision
           AND event.policy_digest=NEW.policy_digest
           AND event.receipt_id=NEW.latest_receipt_id
    ) THEN
        RAISE EXCEPTION 'tenant extension effect policy projection has no exact event';
    END IF;
    RETURN NULL;
END;
$$;

CREATE CONSTRAINT TRIGGER trg_company_extension_effect_policy_requires_event
AFTER INSERT OR UPDATE ON public.company_extension_effect_policies
DEFERRABLE INITIALLY DEFERRED
FOR EACH ROW EXECUTE FUNCTION public.company_extension_effect_policy_requires_event();

ALTER TABLE public.company_extension_effect_operations
    ADD COLUMN policy_input_digest TEXT,
    ADD COLUMN policy_advice_digest TEXT,
    ADD COLUMN policy_result_digest TEXT,
    ADD COLUMN effective_policy_decision TEXT,
    ADD COLUMN authority_token_id UUID,
    ADD COLUMN policy_challenge_id UUID,
    ADD COLUMN policy_authorization_id UUID;

ALTER TABLE public.company_extension_effect_operations
    ADD CONSTRAINT company_extension_effect_operation_authority_token_fk
        FOREIGN KEY (authority_token_id, company_id)
        REFERENCES public.company_extension_capability_tokens(token_id, company_id)
        ON DELETE RESTRICT;

-- Added after the challenge table below to keep legacy operations valid while
-- requiring every newly policy-bound operation to retain its consumed fence.

ALTER TABLE public.company_extension_effect_operations
    ADD CONSTRAINT company_extension_effect_operation_policy_identity_chk CHECK (
        (policy_input_digest IS NULL
         AND policy_advice_digest IS NULL
         AND policy_result_digest IS NULL
         AND effective_policy_decision IS NULL
         AND authority_token_id IS NULL
         AND policy_challenge_id IS NULL
         AND policy_authorization_id IS NULL)
        OR
        (policy_input_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
         AND policy_advice_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
         AND policy_result_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
         AND effective_policy_decision = 'allow'
         AND authority_token_id IS NOT NULL
         AND policy_challenge_id IS NOT NULL
         AND policy_authorization_id IS NOT NULL)
    );

-- The host first records the exact immutable policy input and a short-lived
-- challenge. An effect prepare must consume that row atomically. Challenge
-- rows are evidence and replay fences, not caller-provided authorization.
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_webauthn_ceremonies_id_company
    ON public.company_webauthn_ceremonies(id,company_id);

CREATE TABLE public.company_extension_effect_policy_challenges (
    challenge_id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    authority_token_id UUID NOT NULL,
    extension_row_id UUID NOT NULL,
    principal_id UUID NOT NULL,
    task_id UUID,
    run_id UUID,
    invocation_id UUID NOT NULL,
    operation_id UUID NOT NULL,
    extension_id TEXT NOT NULL,
    extension_version TEXT NOT NULL,
    capability TEXT NOT NULL,
    effect TEXT NOT NULL,
    resource_scope JSONB NOT NULL,
    idempotency_key TEXT NOT NULL,
    input_digest TEXT NOT NULL,
    prepared_effect JSONB NOT NULL,
    effect_envelope JSONB NOT NULL,
    policy_input JSONB NOT NULL,
    policy_input_digest TEXT NOT NULL,
    tenant_policy_state_version BIGINT NOT NULL,
    tenant_policy_digest TEXT NOT NULL,
    task_authority_digest TEXT,
    task_authority_state TEXT,
    task_authority_requires_human BOOLEAN,
    task_authority_updated_at TIMESTAMPTZ,
    core_decision TEXT NOT NULL,
    tenant_decision TEXT NOT NULL,
    extension_requirement TEXT NOT NULL,
    task_decision TEXT NOT NULL,
    policy_advice JSONB,
    policy_advice_digest TEXT,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    consumed_at TIMESTAMPTZ,
    invalidated_at TIMESTAMPTZ,
    invalidation_reason TEXT,
    CONSTRAINT extension_effect_policy_challenge_token_fk
        FOREIGN KEY (authority_token_id,company_id)
        REFERENCES public.company_extension_capability_tokens(token_id,company_id)
        ON DELETE RESTRICT,
    CONSTRAINT extension_effect_policy_challenge_extension_fk
        FOREIGN KEY (extension_row_id,company_id)
        REFERENCES public.company_extensions(id,company_id) ON DELETE RESTRICT,
    CONSTRAINT extension_effect_policy_challenge_task_fk
        FOREIGN KEY (company_id,task_id)
        REFERENCES public.tasks(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT extension_effect_policy_challenge_run_fk
        FOREIGN KEY (company_id,run_id)
        REFERENCES public.agent_runs_stored(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT extension_effect_policy_challenge_exact_identity_uniq
        UNIQUE (challenge_id,company_id,operation_id),
    CONSTRAINT extension_effect_policy_challenge_shape_chk CHECK (
        jsonb_typeof(resource_scope)='object'
        AND jsonb_typeof(prepared_effect)='object'
        AND jsonb_typeof(effect_envelope)='object'
        AND jsonb_typeof(policy_input)='object'
        AND policy_input_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND tenant_policy_state_version >= 1
        AND tenant_policy_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND (
            (task_id IS NULL
             AND task_authority_digest IS NULL
             AND task_authority_state IS NULL
             AND task_authority_requires_human IS NULL
             AND task_authority_updated_at IS NULL)
            OR
            (task_id IS NOT NULL
             AND task_authority_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
             AND task_authority_state IS NOT NULL
             AND task_authority_requires_human IS NOT NULL
             AND task_authority_updated_at IS NOT NULL)
        )
        AND input_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND core_decision IN ('allow','require_human_approval','deny')
        AND tenant_decision IN ('allow','require_human_approval','deny')
        AND extension_requirement IN ('allow','require_human_approval','deny')
        AND task_decision IN ('allow','require_human_approval','deny')
        AND ((policy_advice IS NULL AND policy_advice_digest IS NULL)
             OR (jsonb_typeof(policy_advice)='array'
                 AND policy_advice_digest ~ '^sha256:[A-Fa-f0-9]{64}$'))
        AND expires_at > created_at
        AND ((invalidated_at IS NULL AND invalidation_reason IS NULL)
             OR (invalidated_at IS NOT NULL
                 AND char_length(btrim(invalidation_reason)) BETWEEN 1 AND 256))
    )
);

CREATE UNIQUE INDEX extension_effect_policy_challenge_one_active_idx
    ON public.company_extension_effect_policy_challenges(company_id,operation_id)
    WHERE consumed_at IS NULL AND invalidated_at IS NULL;

CREATE TABLE public.company_extension_effect_human_approvals (
    approval_id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    challenge_id UUID NOT NULL,
    operation_id UUID NOT NULL,
    effect_principal_id UUID NOT NULL,
    policy_input_digest TEXT NOT NULL,
    policy_advice_digest TEXT NOT NULL,
    principal TEXT NOT NULL,
    decision TEXT NOT NULL,
    webauthn_key_id TEXT NOT NULL,
    webauthn_credential_id TEXT NOT NULL,
    webauthn_counter BIGINT NOT NULL,
    webauthn_ceremony_id UUID NOT NULL,
    webauthn_payload_digest TEXT NOT NULL,
    webauthn_response JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    consumed_at TIMESTAMPTZ,
    CONSTRAINT extension_effect_human_approval_challenge_fk
        FOREIGN KEY (challenge_id)
        REFERENCES public.company_extension_effect_policy_challenges(challenge_id)
        ON DELETE RESTRICT,
    CONSTRAINT extension_effect_human_approval_ceremony_fk
        FOREIGN KEY (webauthn_ceremony_id,company_id)
        REFERENCES public.company_webauthn_ceremonies(id,company_id) ON DELETE RESTRICT,
    CONSTRAINT extension_effect_human_approval_once_uniq
        UNIQUE (company_id,challenge_id),
    CONSTRAINT extension_effect_human_approval_exact_identity_uniq
        UNIQUE (approval_id,company_id,challenge_id),
    CONSTRAINT extension_effect_human_approval_shape_chk CHECK (
        decision IN ('approved','denied')
        AND char_length(btrim(principal)) BETWEEN 1 AND 256
        AND policy_input_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND policy_advice_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND webauthn_counter >= 0
        AND webauthn_payload_digest ~ '^[A-Fa-f0-9]{64}$'
        AND jsonb_typeof(webauthn_response)='object'
    )
);

-- Only the executor lane may issue this final, digest-complete allow. Runtime
-- can consume it once but cannot provide or amend any composed policy field.
CREATE TABLE public.company_extension_effect_policy_authorizations (
    authorization_id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    challenge_id UUID NOT NULL,
    authority_token_id UUID NOT NULL,
    extension_row_id UUID NOT NULL,
    principal_id UUID NOT NULL,
    task_id UUID,
    run_id UUID,
    invocation_id UUID NOT NULL,
    operation_id UUID NOT NULL,
    extension_id TEXT NOT NULL,
    extension_version TEXT NOT NULL,
    capability TEXT NOT NULL,
    effect TEXT NOT NULL,
    resource_scope JSONB NOT NULL,
    idempotency_key TEXT NOT NULL,
    input_digest TEXT NOT NULL,
    prepared_effect JSONB NOT NULL,
    effect_envelope JSONB NOT NULL,
    policy_input_digest TEXT NOT NULL,
    tenant_policy_state_version BIGINT NOT NULL,
    tenant_policy_digest TEXT NOT NULL,
    task_authority_digest TEXT,
    task_authority_state TEXT,
    task_authority_requires_human BOOLEAN,
    task_authority_updated_at TIMESTAMPTZ,
    policy_advice JSONB NOT NULL,
    policy_advice_digest TEXT NOT NULL,
    policy_result JSONB NOT NULL,
    policy_result_digest TEXT NOT NULL,
    human_decision TEXT NOT NULL,
    human_approval_id UUID,
    decision TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    consumed_at TIMESTAMPTZ,
    invalidated_at TIMESTAMPTZ,
    invalidation_reason TEXT,
    CONSTRAINT extension_effect_policy_authorization_challenge_fk
        FOREIGN KEY (challenge_id,company_id,operation_id)
        REFERENCES public.company_extension_effect_policy_challenges(
            challenge_id,company_id,operation_id
        )
        ON DELETE RESTRICT,
    CONSTRAINT extension_effect_policy_authorization_token_fk
        FOREIGN KEY (authority_token_id,company_id)
        REFERENCES public.company_extension_capability_tokens(token_id,company_id)
        ON DELETE RESTRICT,
    CONSTRAINT extension_effect_policy_authorization_extension_fk
        FOREIGN KEY (extension_row_id,company_id)
        REFERENCES public.company_extensions(id,company_id) ON DELETE RESTRICT,
    CONSTRAINT extension_effect_policy_authorization_approval_fk
        FOREIGN KEY (human_approval_id,company_id,challenge_id)
        REFERENCES public.company_extension_effect_human_approvals(
            approval_id,company_id,challenge_id
        )
        ON DELETE RESTRICT,
    CONSTRAINT extension_effect_policy_authorization_exact_identity_uniq
        UNIQUE (authorization_id,company_id,operation_id),
    CONSTRAINT extension_effect_policy_authorization_shape_chk CHECK (
        jsonb_typeof(resource_scope)='object'
        AND jsonb_typeof(prepared_effect)='object'
        AND jsonb_typeof(effect_envelope)='object'
        AND jsonb_typeof(policy_advice)='array'
        AND jsonb_typeof(policy_result)='object'
        AND input_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND policy_input_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND tenant_policy_state_version >= 1
        AND tenant_policy_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND (
            (task_id IS NULL
             AND task_authority_digest IS NULL
             AND task_authority_state IS NULL
             AND task_authority_requires_human IS NULL
             AND task_authority_updated_at IS NULL)
            OR
            (task_id IS NOT NULL
             AND task_authority_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
             AND task_authority_state IS NOT NULL
             AND task_authority_requires_human IS NOT NULL
             AND task_authority_updated_at IS NOT NULL)
        )
        AND policy_advice_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND policy_result_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND human_decision IN ('not_required','approved')
        AND decision='allow'
        AND ((human_decision='not_required' AND human_approval_id IS NULL)
             OR (human_decision='approved' AND human_approval_id IS NOT NULL))
        AND expires_at>created_at
        AND ((invalidated_at IS NULL AND invalidation_reason IS NULL)
             OR (invalidated_at IS NOT NULL
                 AND char_length(btrim(invalidation_reason)) BETWEEN 1 AND 256))
    )
);

CREATE UNIQUE INDEX extension_effect_policy_authorization_one_unconsumed_idx
    ON public.company_extension_effect_policy_authorizations(company_id,operation_id)
    WHERE consumed_at IS NULL AND invalidated_at IS NULL;

ALTER TABLE public.company_extension_effect_human_approvals
    ADD CONSTRAINT extension_effect_human_approval_exact_challenge_fk
        FOREIGN KEY (challenge_id,company_id,operation_id)
        REFERENCES public.company_extension_effect_policy_challenges(
            challenge_id,company_id,operation_id
        ) ON DELETE RESTRICT;

ALTER TABLE public.company_extension_effect_operations
    ADD CONSTRAINT company_extension_effect_operation_policy_challenge_fk
        FOREIGN KEY (policy_challenge_id,company_id,operation_id)
        REFERENCES public.company_extension_effect_policy_challenges(
            challenge_id,company_id,operation_id
        )
        ON DELETE RESTRICT;

ALTER TABLE public.company_extension_effect_operations
    ADD CONSTRAINT company_extension_effect_operation_policy_authorization_fk
        FOREIGN KEY (policy_authorization_id,company_id,operation_id)
        REFERENCES public.company_extension_effect_policy_authorizations(
            authorization_id,company_id,operation_id
        )
        ON DELETE RESTRICT;

CREATE OR REPLACE FUNCTION public.company_extension_effect_challenge_guard()
RETURNS TRIGGER LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
DECLARE
    observed_at TIMESTAMPTZ := clock_timestamp();
    current_tenant_decision TEXT;
    current_tenant_state_version BIGINT;
    current_tenant_policy_digest TEXT;
    current_extension_requirement TEXT;
    current_task_decision TEXT;
    current_task_state TEXT;
    current_task_requires_human BOOLEAN;
    current_task_updated_at TIMESTAMPTZ;
    current_task_digest TEXT;
    current_core_decision TEXT;
    expected_policy_input JSONB;
    expected_policy_input_digest TEXT;
BEGIN
    IF TG_OP='DELETE' THEN
        RAISE EXCEPTION 'extension effect policy challenges cannot be deleted';
    ELSIF TG_OP='UPDATE' THEN
        IF ROW(NEW.challenge_id,NEW.company_id,NEW.authority_token_id,
               NEW.extension_row_id,NEW.principal_id,NEW.task_id,NEW.run_id,
               NEW.invocation_id,NEW.operation_id,NEW.extension_id,
               NEW.extension_version,NEW.capability,NEW.effect,NEW.resource_scope,
               NEW.idempotency_key,NEW.input_digest,NEW.prepared_effect,
               NEW.effect_envelope,NEW.policy_input,NEW.policy_input_digest,
               NEW.tenant_policy_state_version,NEW.tenant_policy_digest,
               NEW.task_authority_digest,NEW.task_authority_state,
               NEW.task_authority_requires_human,NEW.task_authority_updated_at,
               NEW.core_decision,NEW.tenant_decision,NEW.extension_requirement,
               NEW.task_decision,NEW.expires_at,NEW.created_at)
           IS DISTINCT FROM
           ROW(OLD.challenge_id,OLD.company_id,OLD.authority_token_id,
               OLD.extension_row_id,OLD.principal_id,OLD.task_id,OLD.run_id,
               OLD.invocation_id,OLD.operation_id,OLD.extension_id,
               OLD.extension_version,OLD.capability,OLD.effect,OLD.resource_scope,
               OLD.idempotency_key,OLD.input_digest,OLD.prepared_effect,
               OLD.effect_envelope,OLD.policy_input,OLD.policy_input_digest,
               OLD.tenant_policy_state_version,OLD.tenant_policy_digest,
               OLD.task_authority_digest,OLD.task_authority_state,
               OLD.task_authority_requires_human,OLD.task_authority_updated_at,
               OLD.core_decision,OLD.tenant_decision,OLD.extension_requirement,
               OLD.task_decision,OLD.expires_at,OLD.created_at)
           OR OLD.consumed_at IS NOT NULL
           OR OLD.invalidated_at IS NOT NULL THEN
            RAISE EXCEPTION 'extension effect policy challenge identity is immutable';
        END IF;
        IF NOT (
            (OLD.policy_advice IS NULL
             AND OLD.policy_advice_digest IS NULL
             AND NEW.policy_advice IS NOT NULL
             AND NEW.policy_advice_digest IS NOT NULL
             AND NEW.consumed_at IS NOT DISTINCT FROM OLD.consumed_at
             AND NEW.invalidated_at IS NOT DISTINCT FROM OLD.invalidated_at
             AND NEW.invalidation_reason IS NOT DISTINCT FROM OLD.invalidation_reason)
            OR
            (OLD.policy_advice IS NOT NULL
             AND NEW.policy_advice IS NOT DISTINCT FROM OLD.policy_advice
             AND NEW.policy_advice_digest IS NOT DISTINCT FROM OLD.policy_advice_digest
             AND OLD.consumed_at IS NULL
             AND NEW.consumed_at IS NOT NULL
             AND NEW.invalidated_at IS NULL
             AND NEW.invalidation_reason IS NULL)
            OR
            (NEW.policy_advice IS NOT DISTINCT FROM OLD.policy_advice
             AND NEW.policy_advice_digest IS NOT DISTINCT FROM OLD.policy_advice_digest
             AND NEW.consumed_at IS NULL
             AND OLD.invalidated_at IS NULL
             AND NEW.invalidated_at IS NOT NULL
             AND NEW.invalidation_reason IS NOT NULL)
        ) THEN
            RAISE EXCEPTION 'extension effect policy challenge transition is invalid';
        END IF;
        RETURN NEW;
    END IF;

    IF NOT (
        pg_has_role(session_user,'hsm_company_executor','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge requires host executor';
    END IF;
    IF public.app_current_company_id() IS DISTINCT FROM NEW.company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF NEW.policy_advice IS NOT NULL OR NEW.policy_advice_digest IS NOT NULL
       OR NEW.consumed_at IS NOT NULL OR NEW.invalidated_at IS NOT NULL THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='new extension effect policy challenge must be unbound and active';
    END IF;
    IF NEW.expires_at<=observed_at OR NEW.expires_at>observed_at+interval '5 minutes' THEN
        RAISE EXCEPTION USING ERRCODE='22023',
            MESSAGE='extension effect policy challenge expiry is invalid';
    END IF;
    IF jsonb_typeof(NEW.effect_envelope)<>'object'
       OR NOT NEW.effect_envelope ?& ARRAY[
           'schema','extensionId','extensionVersion','companyId','invocationId',
           'operationId','capability','effect','resource','state',
           'idempotencyKey','inputDigest','preparedEffect','verification',
           'failure','occurredAt'
       ]
       OR NEW.effect_envelope->>'schema'<>'hsm.extension.effect.v1'
       OR (NEW.effect_envelope->>'companyId')::UUID<>NEW.company_id
       OR (NEW.effect_envelope->>'invocationId')::UUID<>NEW.invocation_id
       OR (NEW.effect_envelope->>'operationId')::UUID<>NEW.operation_id
       OR NEW.effect_envelope->>'extensionId'<>NEW.extension_id
       OR NEW.effect_envelope->>'extensionVersion'<>NEW.extension_version
       OR NEW.effect_envelope->>'capability'<>NEW.capability
       OR NEW.effect_envelope->>'effect'<>NEW.effect
       OR NEW.effect_envelope->'resource'<>NEW.resource_scope
       OR NEW.effect_envelope->>'state'<>'prepared'
       OR NEW.effect_envelope->>'idempotencyKey'<>NEW.idempotency_key
       OR NEW.effect_envelope->>'inputDigest'<>NEW.input_digest
       OR NEW.effect_envelope->'preparedEffect'<>NEW.prepared_effect
       OR NULLIF(NEW.effect_envelope->>'taskId','')::UUID IS DISTINCT FROM NEW.task_id
       OR NULLIF(NEW.effect_envelope->>'runId','')::UUID IS DISTINCT FROM NEW.run_id
       OR NEW.effect_envelope ? 'externalReference'
       OR NEW.effect_envelope->'verification'<>'{}'::JSONB
       OR NEW.effect_envelope->'failure'<>'{}'::JSONB
       OR (SELECT count(*) FROM jsonb_object_keys(NEW.effect_envelope))
          <> 16 + (CASE WHEN NEW.task_id IS NULL THEN 0 ELSE 1 END)
                + (CASE WHEN NEW.run_id IS NULL THEN 0 ELSE 1 END) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect challenge envelope is not exact';
    END IF;
    PERFORM (NEW.effect_envelope->>'occurredAt')::TIMESTAMPTZ;
    IF NOT public.company_extension_effect_authority_valid(
        NEW.company_id,NEW.authority_token_id,NEW.extension_row_id,
        NEW.principal_id,NEW.task_id,NEW.run_id,NEW.extension_id,
        NEW.extension_version,NEW.capability,NEW.effect,NEW.resource_scope
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge authority is stale or mismatched';
    END IF;

    SELECT policy.decision,policy.state_version,policy.policy_digest
      INTO current_tenant_decision,current_tenant_state_version,
           current_tenant_policy_digest
      FROM public.company_extension_effect_policies policy
     WHERE policy.company_id=NEW.company_id
       AND policy.capability=NEW.capability AND policy.effect=NEW.effect
     FOR SHARE;
    IF NOT FOUND OR current_tenant_policy_digest IS DISTINCT FROM
       'sha256:' || encode(digest(convert_to(
           public.company_extension_canonical_json(jsonb_build_object(
               'schema','hsm.company_os.extension_effect_policy.v1',
               'companyId',NEW.company_id,'capability',NEW.capability,
               'effect',NEW.effect,'decision',current_tenant_decision
           )),'UTF8'),'sha256'),'hex') THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect tenant policy projection is invalid';
    END IF;
    SELECT CASE COALESCE(extension.manifest#>>'{spec,governance,humanApproval}',
                         'policy_controlled')
               WHEN 'always' THEN 'require_human_approval'
               WHEN 'never' THEN 'allow'
               WHEN 'policy_controlled' THEN 'allow'
               ELSE 'deny' END
      INTO current_extension_requirement
      FROM public.company_extensions extension
     WHERE extension.id=NEW.extension_row_id AND extension.company_id=NEW.company_id
       AND extension.status='trusted'
     FOR SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect trusted manifest authority is missing';
    END IF;
    IF NEW.task_id IS NULL THEN
        current_task_decision := 'allow';
    ELSE
        SELECT CASE
                   WHEN task.state IN ('open','in_progress') AND task.requires_human
                       THEN 'require_human_approval'
                   WHEN task.state IN ('open','in_progress') AND NOT task.requires_human
                       THEN 'allow'
                   WHEN task.state IN ('blocked','waiting_admin')
                       THEN 'require_human_approval'
                   ELSE 'deny' END,
               task.state,task.requires_human,task.updated_at
          INTO current_task_decision,current_task_state,
               current_task_requires_human,current_task_updated_at
          FROM public.tasks task
         WHERE task.company_id=NEW.company_id AND task.id=NEW.task_id
         FOR SHARE;
        IF NOT FOUND THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect task authority is missing';
        END IF;
        current_task_digest := 'sha256:' || encode(digest(convert_to(
            public.company_extension_canonical_json(jsonb_build_object(
                'taskId',NEW.task_id,'state',current_task_state,
                'requiresHuman',current_task_requires_human,
                'updatedAtMicros',
                    (extract(epoch FROM current_task_updated_at)*1000000)::BIGINT
            )),'UTF8'),'sha256'),'hex');
    END IF;
    current_core_decision := CASE NEW.effect
        WHEN 'financial_effect' THEN 'require_human_approval'
        WHEN 'identity_or_permission_change' THEN 'require_human_approval'
        WHEN 'destructive_effect' THEN 'require_human_approval'
        ELSE 'allow' END;
    expected_policy_input := jsonb_strip_nulls(jsonb_build_object(
        'schema','hsm.extension.policy_input.v1','companyId',NEW.company_id,
        'taskId',NEW.task_id,'runId',NEW.run_id,'invocationId',NEW.invocation_id,
        'operationId',NEW.operation_id,'extensionId',NEW.extension_id,
        'extensionVersion',NEW.extension_version,'capability',NEW.capability,
        'effect',NEW.effect,'resource',NEW.resource_scope,
        'idempotencyKeyDigest','sha256:' || encode(digest(convert_to(
            public.company_extension_canonical_json(to_jsonb(NEW.idempotency_key)),
            'UTF8'),'sha256'),'hex'),
        'effectInputDigest',NEW.input_digest,
        'preparedEffectDigest','sha256:' || encode(digest(convert_to(
            public.company_extension_canonical_json(NEW.prepared_effect),
            'UTF8'),'sha256'),'hex'),
        'effectEnvelopeDigest','sha256:' || encode(digest(convert_to(
            public.company_extension_canonical_json(NEW.effect_envelope),
            'UTF8'),'sha256'),'hex'),
        'tenantPolicyStateVersion',current_tenant_state_version,
        'tenantPolicyDigest',current_tenant_policy_digest,
        'taskAuthorityDigest',current_task_digest,
        'coreDecision',current_core_decision,
        'tenantDecision',current_tenant_decision,
        'extensionRequirement',current_extension_requirement,
        'taskDecision',current_task_decision
    ));
    expected_policy_input_digest := 'sha256:' || encode(digest(convert_to(
        public.company_extension_canonical_json(expected_policy_input),
        'UTF8'),'sha256'),'hex');
    IF NEW.policy_input IS DISTINCT FROM expected_policy_input
       OR NEW.policy_input_digest IS DISTINCT FROM expected_policy_input_digest
       OR NEW.tenant_policy_state_version IS DISTINCT FROM current_tenant_state_version
       OR NEW.tenant_policy_digest IS DISTINCT FROM current_tenant_policy_digest
       OR NEW.task_authority_digest IS DISTINCT FROM current_task_digest
       OR NEW.task_authority_state IS DISTINCT FROM current_task_state
       OR NEW.task_authority_requires_human IS DISTINCT FROM current_task_requires_human
       OR NEW.task_authority_updated_at IS DISTINCT FROM current_task_updated_at
       OR NEW.core_decision IS DISTINCT FROM current_core_decision
       OR NEW.tenant_decision IS DISTINCT FROM current_tenant_decision
       OR NEW.extension_requirement IS DISTINCT FROM current_extension_requirement
       OR NEW.task_decision IS DISTINCT FROM current_task_decision THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge input is not authoritative';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_extension_effect_challenge_guard
BEFORE INSERT OR UPDATE OR DELETE ON public.company_extension_effect_policy_challenges
FOR EACH ROW EXECUTE FUNCTION public.company_extension_effect_challenge_guard();

-- Advice is a constrained, one-shot restriction. The executor supplies only
-- the candidate array; this definer validates every field against the locked,
-- database-owned challenge, sorts identities/reason codes, computes the
-- canonical digest, and performs the only permitted challenge advice update.
CREATE OR REPLACE FUNCTION public.company_bind_extension_effect_policy_advice(
    p_company_id UUID,
    p_challenge_id UUID,
    p_policy_advice JSONB
) RETURNS TABLE(policy_advice JSONB,policy_advice_digest TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    challenge public.company_extension_effect_policy_challenges%ROWTYPE;
    canonical_advice JSONB;
    canonical_digest TEXT;
    item JSONB;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_executor','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy advice binding requires host executor';
    END IF;
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF jsonb_typeof(p_policy_advice)<>'array'
       OR jsonb_array_length(p_policy_advice)>64 THEN
        RAISE EXCEPTION USING ERRCODE='22023',
            MESSAGE='extension effect policy advice is malformed or too large';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended(
        p_company_id::TEXT || chr(31) || p_challenge_id::TEXT, 0
    ));
    SELECT challenge_row.* INTO challenge
      FROM public.company_extension_effect_policy_challenges challenge_row
     WHERE challenge_row.company_id=p_company_id
       AND challenge_row.challenge_id=p_challenge_id
       AND challenge_row.consumed_at IS NULL
       AND challenge_row.invalidated_at IS NULL
       AND challenge_row.expires_at>clock_timestamp()
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='policy challenge is missing, expired, consumed, or mismatched';
    END IF;
    FOR item IN SELECT value FROM jsonb_array_elements(p_policy_advice) LOOP
        IF jsonb_typeof(item)<>'object'
           OR (SELECT count(*) FROM jsonb_object_keys(item))<>6
           OR NOT item ?& ARRAY[
               'schema','policyExtensionId','policyExtensionVersion',
               'inputDigest','decision','reasonCodes'
           ]
           OR item->>'schema'<>'hsm.extension.policy_advice.v1'
           OR item->>'policyExtensionId'<>challenge.extension_id
           OR item->>'policyExtensionVersion'<>challenge.extension_version
           OR item->>'inputDigest'<>challenge.policy_input_digest
           OR item->>'decision' NOT IN ('abstain','require_human_approval','deny')
           OR jsonb_typeof(item->'reasonCodes')<>'array'
           OR jsonb_array_length(item->'reasonCodes')>32
           OR (item->>'decision'='abstain' AND jsonb_array_length(item->'reasonCodes')<>0)
           OR (item->>'decision'<>'abstain' AND jsonb_array_length(item->'reasonCodes')=0)
           OR EXISTS (
               SELECT 1 FROM jsonb_array_elements(item->'reasonCodes') reason
                WHERE jsonb_typeof(reason)<>'string'
                   OR reason#>>'{}' !~ '^[A-Za-z0-9][A-Za-z0-9._:/-]{0,255}$'
           )
           OR (SELECT count(*) FROM jsonb_array_elements(item->'reasonCodes'))
              <> (SELECT count(DISTINCT lower(reason#>>'{}'))
                    FROM jsonb_array_elements(item->'reasonCodes') reason) THEN
            RAISE EXCEPTION USING ERRCODE='22023',
                MESSAGE='extension effect policy advice item is invalid';
        END IF;
    END LOOP;
    IF (SELECT count(*) FROM jsonb_array_elements(p_policy_advice))
       <> (SELECT count(DISTINCT lower(advice->>'policyExtensionId') || chr(31) ||
                              lower(advice->>'policyExtensionVersion'))
             FROM jsonb_array_elements(p_policy_advice) advice) THEN
        RAISE EXCEPTION USING ERRCODE='22023',
            MESSAGE='extension effect policy advice contains duplicate identities';
    END IF;
    SELECT COALESCE(jsonb_agg(
               jsonb_set(advice,'{reasonCodes}',COALESCE((
                   SELECT jsonb_agg(reason ORDER BY reason#>>'{}' COLLATE "C")
                     FROM jsonb_array_elements(advice->'reasonCodes') reason
               ),'[]'::JSONB))
               ORDER BY advice->>'policyExtensionId' COLLATE "C",
                        advice->>'policyExtensionVersion' COLLATE "C"
           ),'[]'::JSONB)
      INTO canonical_advice
      FROM jsonb_array_elements(p_policy_advice) advice;
    canonical_digest := 'sha256:' || encode(digest(convert_to(
        public.company_extension_canonical_json(canonical_advice),
        'UTF8'),'sha256'),'hex');
    IF challenge.policy_advice IS NOT NULL THEN
        IF challenge.policy_advice IS DISTINCT FROM canonical_advice
           OR challenge.policy_advice_digest IS DISTINCT FROM canonical_digest THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='policy challenge is already bound to different advice';
        END IF;
    ELSE
        UPDATE public.company_extension_effect_policy_challenges
           SET policy_advice=canonical_advice,policy_advice_digest=canonical_digest
         WHERE company_extension_effect_policy_challenges.challenge_id=p_challenge_id;
    END IF;
    RETURN QUERY SELECT canonical_advice,canonical_digest;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_extension_effect_compose_policy_result(
    p_company_id UUID,
    p_challenge_id UUID,
    p_human_decision TEXT
) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER STABLE
SET search_path=pg_catalog,public
AS $$
DECLARE
    challenge public.company_extension_effect_policy_challenges%ROWTYPE;
    decision TEXT;
    contributors JSONB := '[]'::JSONB;
    reason_codes JSONB := '[]'::JSONB;
BEGIN
    IF p_human_decision NOT IN ('not_required','pending','approved','denied') THEN
        RAISE EXCEPTION USING ERRCODE='22023',
            MESSAGE='extension effect human policy decision is invalid';
    END IF;
    SELECT challenge_row.* INTO challenge
      FROM public.company_extension_effect_policy_challenges challenge_row
     WHERE challenge_row.company_id=p_company_id
       AND challenge_row.challenge_id=p_challenge_id
       AND challenge_row.policy_advice IS NOT NULL
       AND challenge_row.policy_advice_digest IS NOT NULL;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy result requires bound challenge advice';
    END IF;
    SELECT COALESCE(jsonb_agg(contributor ORDER BY source_order), '[]'::JSONB)
      INTO contributors
      FROM (
          SELECT source_order,to_jsonb(contributor) AS contributor
            FROM (VALUES
                (1,'core',challenge.core_decision),
                (2,'tenant',challenge.tenant_decision),
                (3,'extension',challenge.extension_requirement),
                (4,'task',challenge.task_decision)
            ) authoritative(source_order,contributor,source_decision)
           WHERE source_decision<>'allow'
          UNION ALL
          SELECT 10+advice.ordinality::INTEGER,
                 to_jsonb('policy:' || advice.value->>'policyExtensionId' || '@' ||
                          advice.value->>'policyExtensionVersion')
            FROM jsonb_array_elements(challenge.policy_advice)
                 WITH ORDINALITY advice(value,ordinality)
          UNION ALL
          SELECT 1000000,to_jsonb('human'::TEXT)
           WHERE p_human_decision<>'not_required'
      ) sources;
    SELECT COALESCE(jsonb_agg(to_jsonb(reason) ORDER BY reason COLLATE "C"),'[]'::JSONB)
      INTO reason_codes
      FROM (
          SELECT DISTINCT reason.value#>>'{}' AS reason
            FROM jsonb_array_elements(challenge.policy_advice) advice,
                 jsonb_array_elements(advice->'reasonCodes') reason
      ) reasons;
    decision := CASE
        WHEN challenge.core_decision='deny'
          OR challenge.tenant_decision='deny'
          OR challenge.extension_requirement='deny'
          OR challenge.task_decision='deny'
          OR EXISTS (SELECT 1 FROM jsonb_array_elements(challenge.policy_advice) advice
                      WHERE advice->>'decision'='deny')
          OR p_human_decision='denied' THEN 'deny'
        WHEN (challenge.core_decision='require_human_approval'
          OR challenge.tenant_decision='require_human_approval'
          OR challenge.extension_requirement='require_human_approval'
          OR challenge.task_decision='require_human_approval'
          OR EXISTS (SELECT 1 FROM jsonb_array_elements(challenge.policy_advice) advice
                      WHERE advice->>'decision'='require_human_approval'))
          AND p_human_decision<>'approved' THEN 'require_human_approval'
        ELSE 'allow' END;
    RETURN jsonb_build_object(
        'schema','hsm.extension.policy_result.v1','decision',decision,
        'humanDecision',p_human_decision,'inputDigest',challenge.policy_input_digest,
        'adviceDigest',challenge.policy_advice_digest,
        'contributors',contributors,'reasonCodes',reason_codes
    );
END;
$$;

CREATE OR REPLACE FUNCTION public.company_extension_effect_human_approval_guard()
RETURNS TRIGGER LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='INSERT' THEN
        IF NOT (
            pg_has_role(session_user,'hsm_company_executor','MEMBER')
            OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
            OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                        WHERE rolname=session_user AND rolsuper)
        ) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect human approval requires host executor';
        END IF;
        IF NOT EXISTS (
            SELECT 1
              FROM public.company_extension_effect_policy_challenges challenge
              JOIN public.company_webauthn_ceremonies ceremony
                ON ceremony.id=NEW.webauthn_ceremony_id
               AND ceremony.company_id=NEW.company_id
              JOIN public.company_webauthn_credentials credential
                ON credential.company_id=ceremony.company_id
               AND credential.principal=ceremony.principal
               AND credential.credential_id=NEW.webauthn_credential_id
              JOIN public.company_signing_keys signing_key
                ON signing_key.id=credential.signing_key_id
               AND signing_key.company_id=credential.company_id
             WHERE challenge.challenge_id=NEW.challenge_id
               AND challenge.company_id=NEW.company_id
               AND challenge.operation_id=NEW.operation_id
               AND challenge.principal_id=NEW.effect_principal_id
               AND challenge.policy_input_digest=NEW.policy_input_digest
               AND challenge.policy_advice_digest=NEW.policy_advice_digest
               AND challenge.consumed_at IS NULL
               AND challenge.invalidated_at IS NULL
               AND challenge.expires_at>clock_timestamp()
               AND ceremony.kind='authentication'
               AND ceremony.principal=NEW.principal
               AND ceremony.payload_digest=NEW.webauthn_payload_digest
               AND ceremony.payload_digest=encode(digest(convert_to(
                   public.company_extension_canonical_json(jsonb_build_object(
                       'action','extension_effect_decided',
                       'challenge_id',NEW.challenge_id,
                       'decision',NEW.decision,
                       'operation_id',NEW.operation_id,
                       'policy_advice_digest',NEW.policy_advice_digest,
                       'policy_input_digest',NEW.policy_input_digest,
                       'principal_id',NEW.effect_principal_id,
                       'schema','hsm.company_os.human_approval.extension_effect.v1'
                   )),'UTF8'),'sha256'),'hex')
               AND ceremony.consumed_at IS NOT NULL
               AND ceremony.consumed_at<=ceremony.expires_at
               AND credential.counter=NEW.webauthn_counter
               AND signing_key.key_id=NEW.webauthn_key_id
               AND signing_key.principal_kind='human'
               AND signing_key.algorithm='es256'
               AND signing_key.verification_scheme='webauthn'
               AND signing_key.status='active' AND NOT signing_key.compromised
               AND signing_key.not_before<=clock_timestamp()
               AND (signing_key.expires_at IS NULL
                    OR signing_key.expires_at>clock_timestamp())
        ) THEN
            RAISE EXCEPTION USING ERRCODE='23503',
                MESSAGE='extension effect approval evidence is stale, revoked, or mismatched';
        END IF;
    ELSIF TG_OP='DELETE' THEN
        RAISE EXCEPTION 'extension effect human approvals cannot be deleted';
    ELSIF TG_OP='UPDATE' THEN
        IF ROW(NEW.approval_id,NEW.company_id,NEW.challenge_id,NEW.operation_id,
               NEW.effect_principal_id,NEW.policy_input_digest,
               NEW.policy_advice_digest,NEW.principal,NEW.decision,NEW.webauthn_key_id,
               NEW.webauthn_credential_id,NEW.webauthn_counter,
               NEW.webauthn_ceremony_id,NEW.webauthn_payload_digest,
               NEW.webauthn_response,NEW.created_at)
           IS DISTINCT FROM
           ROW(OLD.approval_id,OLD.company_id,OLD.challenge_id,OLD.operation_id,
               OLD.effect_principal_id,OLD.policy_input_digest,
               OLD.policy_advice_digest,OLD.principal,OLD.decision,OLD.webauthn_key_id,
               OLD.webauthn_credential_id,OLD.webauthn_counter,
               OLD.webauthn_ceremony_id,OLD.webauthn_payload_digest,
               OLD.webauthn_response,OLD.created_at)
           OR OLD.consumed_at IS NOT NULL
           OR NEW.consumed_at IS NULL THEN
            RAISE EXCEPTION 'extension effect human approval identity is immutable';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_extension_effect_human_approval_guard
BEFORE INSERT OR UPDATE OR DELETE ON public.company_extension_effect_human_approvals
FOR EACH ROW EXECUTE FUNCTION public.company_extension_effect_human_approval_guard();

CREATE OR REPLACE FUNCTION public.company_extension_effect_policy_authorization_guard()
RETURNS TRIGGER LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
DECLARE
    advice_digest TEXT;
    result_digest TEXT;
    expected_result JSONB;
    approval_required BOOLEAN;
BEGIN
    IF TG_OP='DELETE' THEN
        RAISE EXCEPTION 'extension effect policy authorizations cannot be deleted';
    ELSIF TG_OP='INSERT' THEN
        IF NOT (
            pg_has_role(session_user,'hsm_company_executor','MEMBER')
            OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
            OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                        WHERE rolname=session_user AND rolsuper)
        ) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect policy authorization requires host executor';
        END IF;
        IF NEW.policy_result->>'schema'<>'hsm.extension.policy_result.v1'
           OR NEW.policy_result->>'decision'<>'allow'
           OR NEW.policy_result->>'humanDecision'<>NEW.human_decision
           OR NEW.policy_result->>'inputDigest'<>NEW.policy_input_digest
           OR NEW.policy_result->>'adviceDigest'<>NEW.policy_advice_digest THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect policy authorization result is not exact';
        END IF;
        SELECT 'sha256:' || encode(digest(convert_to(
                   public.company_extension_canonical_json(
                       COALESCE(jsonb_agg(advice ORDER BY
                           advice->>'policyExtensionId',
                           advice->>'policyExtensionVersion'), '[]'::JSONB)
                   ),'UTF8'
               ),'sha256'),'hex')
          INTO advice_digest
          FROM jsonb_array_elements(NEW.policy_advice) advice;
        SELECT 'sha256:' || encode(digest(convert_to(
                   public.company_extension_canonical_json(NEW.policy_result),'UTF8'
               ),'sha256'),'hex')
          INTO result_digest;
        expected_result := public.company_extension_effect_compose_policy_result(
            NEW.company_id,NEW.challenge_id,NEW.human_decision
        );
        IF advice_digest IS DISTINCT FROM NEW.policy_advice_digest
           OR result_digest IS DISTINCT FROM NEW.policy_result_digest
           OR NEW.policy_result IS DISTINCT FROM expected_result THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect policy authorization digests are not exact';
        END IF;
        SELECT challenge.core_decision='require_human_approval'
               OR challenge.tenant_decision='require_human_approval'
               OR challenge.extension_requirement='require_human_approval'
               OR challenge.task_decision='require_human_approval'
               OR EXISTS (
                   SELECT 1 FROM jsonb_array_elements(NEW.policy_advice) advice
                    WHERE advice->>'decision'='require_human_approval'
               )
          INTO approval_required
          FROM public.company_extension_effect_policy_challenges challenge
         WHERE challenge.challenge_id=NEW.challenge_id
           AND challenge.company_id=NEW.company_id
           AND challenge.operation_id=NEW.operation_id;
        IF approval_required IS NULL THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect policy authorization challenge is missing';
        END IF;
        IF approval_required IS TRUE
           AND (NEW.human_decision<>'approved' OR NEW.human_approval_id IS NULL) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect policy authorization requires exact human approval';
        END IF;
        IF NOT EXISTS (
            SELECT 1
              FROM public.company_extension_effect_policy_challenges challenge
             WHERE challenge.challenge_id=NEW.challenge_id
               AND challenge.company_id=NEW.company_id
               AND challenge.operation_id=NEW.operation_id
               AND challenge.authority_token_id=NEW.authority_token_id
               AND challenge.extension_row_id=NEW.extension_row_id
               AND challenge.principal_id=NEW.principal_id
               AND challenge.task_id IS NOT DISTINCT FROM NEW.task_id
               AND challenge.run_id IS NOT DISTINCT FROM NEW.run_id
               AND challenge.invocation_id=NEW.invocation_id
               AND challenge.extension_id=NEW.extension_id
               AND challenge.extension_version=NEW.extension_version
               AND challenge.capability=NEW.capability
               AND challenge.effect=NEW.effect
               AND challenge.resource_scope=NEW.resource_scope
               AND challenge.idempotency_key=NEW.idempotency_key
               AND challenge.input_digest=NEW.input_digest
               AND challenge.prepared_effect=NEW.prepared_effect
               AND challenge.effect_envelope=NEW.effect_envelope
               AND challenge.policy_input_digest=NEW.policy_input_digest
               AND challenge.tenant_policy_state_version=NEW.tenant_policy_state_version
               AND challenge.tenant_policy_digest=NEW.tenant_policy_digest
               AND challenge.task_authority_digest IS NOT DISTINCT FROM NEW.task_authority_digest
               AND challenge.task_authority_state IS NOT DISTINCT FROM NEW.task_authority_state
               AND challenge.task_authority_requires_human IS NOT DISTINCT FROM NEW.task_authority_requires_human
               AND challenge.task_authority_updated_at IS NOT DISTINCT FROM NEW.task_authority_updated_at
               AND challenge.policy_advice=NEW.policy_advice
               AND challenge.policy_advice_digest=NEW.policy_advice_digest
               AND challenge.consumed_at IS NULL
               AND challenge.invalidated_at IS NULL
               AND challenge.expires_at>clock_timestamp()
               AND (NEW.human_approval_id IS NULL OR EXISTS (
                   SELECT 1
                     FROM public.company_extension_effect_human_approvals approval
                    WHERE approval.approval_id=NEW.human_approval_id
                      AND approval.company_id=NEW.company_id
                      AND approval.challenge_id=NEW.challenge_id
                      AND approval.operation_id=NEW.operation_id
                      AND approval.effect_principal_id=NEW.principal_id
                      AND approval.policy_input_digest=NEW.policy_input_digest
                      AND approval.policy_advice_digest=NEW.policy_advice_digest
                      AND approval.decision='approved'
                      AND approval.consumed_at IS NULL
               ))
        ) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect policy authorization is not bound to its exact active challenge and approval';
        END IF;
    ELSIF TG_OP='UPDATE' THEN
        IF ROW(NEW.authorization_id,NEW.company_id,NEW.challenge_id,
               NEW.authority_token_id,NEW.extension_row_id,NEW.principal_id,
               NEW.task_id,NEW.run_id,NEW.invocation_id,NEW.operation_id,
               NEW.extension_id,NEW.extension_version,NEW.capability,NEW.effect,
               NEW.resource_scope,NEW.idempotency_key,NEW.input_digest,
               NEW.prepared_effect,NEW.effect_envelope,NEW.policy_input_digest,
               NEW.tenant_policy_state_version,NEW.tenant_policy_digest,
               NEW.task_authority_digest,NEW.task_authority_state,
               NEW.task_authority_requires_human,NEW.task_authority_updated_at,
               NEW.policy_advice,NEW.policy_advice_digest,NEW.policy_result,
               NEW.policy_result_digest,NEW.human_decision,NEW.human_approval_id,
               NEW.decision,NEW.expires_at,NEW.created_at)
           IS DISTINCT FROM
           ROW(OLD.authorization_id,OLD.company_id,OLD.challenge_id,
               OLD.authority_token_id,OLD.extension_row_id,OLD.principal_id,
               OLD.task_id,OLD.run_id,OLD.invocation_id,OLD.operation_id,
               OLD.extension_id,OLD.extension_version,OLD.capability,OLD.effect,
               OLD.resource_scope,OLD.idempotency_key,OLD.input_digest,
               OLD.prepared_effect,OLD.effect_envelope,OLD.policy_input_digest,
               OLD.tenant_policy_state_version,OLD.tenant_policy_digest,
               OLD.task_authority_digest,OLD.task_authority_state,
               OLD.task_authority_requires_human,OLD.task_authority_updated_at,
               OLD.policy_advice,OLD.policy_advice_digest,OLD.policy_result,
               OLD.policy_result_digest,OLD.human_decision,OLD.human_approval_id,
               OLD.decision,OLD.expires_at,OLD.created_at)
           OR OLD.consumed_at IS NOT NULL
           OR OLD.invalidated_at IS NOT NULL
           OR NOT (
               (NEW.consumed_at IS NOT NULL
                AND NEW.invalidated_at IS NULL
                AND NEW.invalidation_reason IS NULL)
               OR (NEW.consumed_at IS NULL
                   AND NEW.invalidated_at IS NOT NULL
                   AND NEW.invalidation_reason IS NOT NULL)
           ) THEN
            RAISE EXCEPTION 'extension effect policy authorization identity is immutable';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_extension_effect_policy_authorization_guard
BEFORE INSERT OR UPDATE OR DELETE ON public.company_extension_effect_policy_authorizations
FOR EACH ROW EXECUTE FUNCTION public.company_extension_effect_policy_authorization_guard();

CREATE OR REPLACE FUNCTION public.company_extension_effect_authority_valid(
    p_company_id UUID,
    p_token_id UUID,
    p_extension_row_id UUID,
    p_principal_id UUID,
    p_task_id UUID,
    p_run_id UUID,
    p_extension_id TEXT,
    p_extension_version TEXT,
    p_capability TEXT,
    p_effect TEXT,
    p_resource JSONB
) RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE stored_token RECORD; authority RECORD;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RETURN FALSE;
    END IF;
    -- Serialize against new kill switches while token/trust/rollout rows are
    -- locked below. This is the same mutable-authority fence used by telemetry.
    LOCK TABLE public.company_extension_kill_switches IN SHARE MODE;
    SELECT token.extension_row_id,token.principal_id,token.task_id,token.run_id,
           token.extension_id,token.extension_version,token.grants,
           token.expires_at,token.generation_epoch,token.revoked,
           token.rollout_id,token.rollout_state_version,
           token.provider_resolution_receipt_id
      INTO stored_token
      FROM public.company_extension_capability_tokens token
     WHERE token.token_id=p_token_id AND token.company_id=p_company_id
     FOR SHARE;
    IF NOT FOUND OR stored_token.revoked OR stored_token.expires_at<=clock_timestamp()
       OR stored_token.extension_row_id IS DISTINCT FROM p_extension_row_id
       OR stored_token.principal_id IS DISTINCT FROM p_principal_id
       OR stored_token.task_id IS DISTINCT FROM p_task_id
       OR stored_token.run_id IS DISTINCT FROM p_run_id
       OR stored_token.extension_id IS DISTINCT FROM p_extension_id
       OR stored_token.extension_version IS DISTINCT FROM p_extension_version
       OR NOT EXISTS (
           SELECT 1 FROM jsonb_array_elements(stored_token.grants) grant_row
            WHERE grant_row->>'capability'=p_capability
              AND grant_row->>'effect'=p_effect
              AND EXISTS (
                  SELECT 1 FROM jsonb_array_elements(grant_row->'resources') granted
                   WHERE granted=p_resource
                      OR (granted->>'scope'='tenant'
                          AND p_resource->>'scope'='exact'
                          AND granted->>'resourceType'=p_resource->>'resourceType')
              )
       ) THEN RETURN FALSE; END IF;

    SELECT extension.status,extension.generation_epoch,
           extension.granted_capabilities,extension.manifest
      INTO authority
      FROM public.company_extensions extension
     WHERE extension.id=p_extension_row_id AND extension.company_id=p_company_id
       AND extension.extension_id=p_extension_id
       AND extension.version=p_extension_version
     FOR SHARE;
    IF NOT FOUND OR authority.status<>'trusted'
       OR authority.generation_epoch IS DISTINCT FROM stored_token.generation_epoch
       OR NOT (authority.granted_capabilities ? p_capability)
       OR NOT EXISTS (
           SELECT 1 FROM jsonb_array_elements(
               COALESCE(authority.manifest#>'{spec,capabilities}','[]'::jsonb)
           ) manifest_capability
            WHERE manifest_capability->>'id'=p_capability
              AND manifest_capability->>'effect'=p_effect
       ) THEN RETURN FALSE; END IF;
    IF p_task_id IS NOT NULL THEN
        PERFORM 1 FROM public.tasks task
         WHERE task.company_id=p_company_id AND task.id=p_task_id
           AND task.state IN ('open','in_progress')
         FOR SHARE;
        IF NOT FOUND THEN RETURN FALSE; END IF;
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.company_extension_kill_switches kill
         WHERE kill.active AND (
            kill.scope='global'
            OR (kill.scope='company' AND kill.company_id=p_company_id)
            OR (kill.scope='extension' AND kill.company_id=p_company_id
                AND kill.extension_id=p_extension_id)
            OR (kill.scope='version' AND kill.company_id=p_company_id
                AND kill.extension_id=p_extension_id AND kill.version=p_extension_version)
            OR (kill.scope='run' AND kill.company_id=p_company_id AND kill.run_id=p_run_id)
         )
    ) THEN RETURN FALSE; END IF;
    IF stored_token.rollout_id IS NOT NULL THEN
        PERFORM 1
          FROM public.company_extension_tenant_rollouts rollout
          JOIN public.governance_events_stored receipt
            ON receipt.company_id=rollout.company_id
           AND receipt.id=stored_token.provider_resolution_receipt_id
         WHERE rollout.company_id=p_company_id
           AND rollout.rollout_id=stored_token.rollout_id
           AND rollout.extension_row_id=p_extension_row_id
           AND rollout.state_version=stored_token.rollout_state_version
           AND rollout.admitted_generation_epoch=stored_token.generation_epoch
           AND rollout.conformance_expires_at>clock_timestamp()
           AND rollout.status IN ('active','canary')
           AND (rollout.status<>'canary'
                OR (rollout.canary_started_at<=clock_timestamp()
                    AND rollout.canary_ends_at>clock_timestamp()))
           AND receipt.origin='system'
           AND receipt.action='extension_provider_resolution'
           AND receipt.subject_type='extension_capability'
           AND receipt.payload#>>'{resolution,selected,extensionId}'=p_extension_id
           AND receipt.payload#>>'{resolution,selected,extensionVersion}'=p_extension_version
           AND receipt.payload#>>'{request,capability}'=p_capability
           AND receipt.payload#>>'{request,effect}'=p_effect
           AND receipt.payload#>'{request,resource}'=p_resource
           AND EXISTS (
               SELECT 1 FROM jsonb_array_elements(
                   COALESCE(receipt.payload->'authoritativeProjections','[]'::jsonb)
               ) projection
                WHERE projection->>'rolloutId'=rollout.rollout_id::text
                  AND projection->>'rolloutStateVersion'=rollout.state_version::text
                  AND projection->>'extensionRowId'=p_extension_row_id::text
           )
         FOR SHARE OF rollout;
        IF NOT FOUND THEN RETURN FALSE; END IF;
    END IF;
    RETURN TRUE;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_create_extension_effect_policy_challenge(
    p_challenge JSONB,
    p_effect_envelope JSONB,
    p_policy_input JSONB
) RETURNS TABLE(challenge_id UUID,expires_at TIMESTAMPTZ)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    challenge_company_id UUID := (p_challenge->>'companyId')::UUID;
    challenge_token_id UUID := (p_challenge->>'authorityTokenId')::UUID;
    challenge_extension_row_id UUID := (p_challenge->>'extensionRowId')::UUID;
    challenge_principal_id UUID := (p_challenge->>'principalId')::UUID;
    challenge_task_id UUID := NULLIF(p_challenge->>'taskId','')::UUID;
    challenge_run_id UUID := NULLIF(p_challenge->>'runId','')::UUID;
    challenge_expiry TIMESTAMPTZ := LEAST(
        (p_challenge->>'expiresAt')::TIMESTAMPTZ,
        clock_timestamp()+interval '5 minutes'
    );
    existing_challenge RECORD;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_executor','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge requires host executor';
    END IF;
    IF public.app_current_company_id() IS DISTINCT FROM challenge_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF NOT public.company_extension_effect_authority_valid(
        challenge_company_id,challenge_token_id,challenge_extension_row_id,
        challenge_principal_id,challenge_task_id,challenge_run_id,
        p_challenge->>'extensionId',p_challenge->>'extensionVersion',
        p_challenge->>'capability',p_challenge->>'effect',p_challenge->'resource'
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge authority is stale or mismatched';
    END IF;

    -- One operation has at most one live challenge. The transaction-scoped
    -- lock makes identical concurrent previews converge on the same row and
    -- lets an expired row be invalidated before its replacement is inserted.
    PERFORM pg_advisory_xact_lock(hashtextextended(
        challenge_company_id::TEXT || chr(31) || (p_challenge->>'operationId'), 0
    ));
    SELECT challenge.* INTO existing_challenge
      FROM public.company_extension_effect_policy_challenges challenge
     WHERE challenge.company_id=challenge_company_id
       AND challenge.operation_id=(p_challenge->>'operationId')::UUID
       AND challenge.consumed_at IS NULL
       AND challenge.invalidated_at IS NULL
     ORDER BY challenge.created_at DESC
     LIMIT 1
     FOR UPDATE;
    IF FOUND AND existing_challenge.expires_at>clock_timestamp() THEN
        IF existing_challenge.authority_token_id IS DISTINCT FROM challenge_token_id
           OR existing_challenge.extension_row_id IS DISTINCT FROM challenge_extension_row_id
           OR existing_challenge.principal_id IS DISTINCT FROM challenge_principal_id
           OR existing_challenge.task_id IS DISTINCT FROM challenge_task_id
           OR existing_challenge.run_id IS DISTINCT FROM challenge_run_id
           OR existing_challenge.effect_envelope IS DISTINCT FROM p_effect_envelope
           OR existing_challenge.policy_input IS DISTINCT FROM p_policy_input THEN
            RAISE EXCEPTION USING ERRCODE='23505',
                MESSAGE='extension effect operation is already bound to a different live policy challenge';
        END IF;
        RETURN QUERY SELECT existing_challenge.challenge_id,existing_challenge.expires_at;
        RETURN;
    ELSIF FOUND THEN
        UPDATE public.company_extension_effect_policy_challenges
           SET invalidated_at=clock_timestamp(),
               invalidation_reason='expired_before_authorization'
         WHERE company_extension_effect_policy_challenges.challenge_id=
               existing_challenge.challenge_id;
    END IF;

    RETURN QUERY
    INSERT INTO public.company_extension_effect_policy_challenges (
        challenge_id,company_id,authority_token_id,extension_row_id,principal_id,
        task_id,run_id,invocation_id,operation_id,extension_id,extension_version,
        capability,effect,resource_scope,idempotency_key,input_digest,
        prepared_effect,effect_envelope,policy_input,policy_input_digest,
        tenant_policy_state_version,tenant_policy_digest,task_authority_digest,
        task_authority_state,task_authority_requires_human,task_authority_updated_at,
        core_decision,tenant_decision,extension_requirement,task_decision,expires_at
    ) VALUES (
        (p_challenge->>'challengeId')::UUID,challenge_company_id,challenge_token_id,
        challenge_extension_row_id,challenge_principal_id,challenge_task_id,
        challenge_run_id,(p_challenge->>'invocationId')::UUID,
        (p_challenge->>'operationId')::UUID,p_challenge->>'extensionId',
        p_challenge->>'extensionVersion',p_challenge->>'capability',
        p_challenge->>'effect',p_challenge->'resource',
        p_challenge->>'idempotencyKey',p_challenge->>'inputDigest',
        p_challenge->'preparedEffect',p_effect_envelope,p_policy_input,
        p_challenge->>'policyInputDigest',
        (p_challenge->>'tenantPolicyStateVersion')::BIGINT,
        p_challenge->>'tenantPolicyDigest',p_challenge->>'taskAuthorityDigest',
        p_challenge->>'taskAuthorityState',
        NULLIF(p_challenge->>'taskAuthorityRequiresHuman','')::BOOLEAN,
        NULLIF(p_challenge->>'taskAuthorityUpdatedAt','')::TIMESTAMPTZ,
        p_challenge->>'coreDecision',
        p_challenge->>'tenantDecision',p_challenge->>'extensionRequirement',
        p_challenge->>'taskDecision',challenge_expiry
    )
    RETURNING company_extension_effect_policy_challenges.challenge_id,
              company_extension_effect_policy_challenges.expires_at;
END;
$$;

-- Final authorizations are emitted only by this executor-only definer. The
-- caller supplies the pure composed result, while the routine copies every
-- effect identity field from the locked challenge and lets the table guard
-- independently verify exact digests and approval requirements.
CREATE OR REPLACE FUNCTION public.company_issue_extension_effect_policy_authorization(
    p_company_id UUID,
    p_challenge_id UUID,
    p_policy_advice JSONB,
    p_policy_advice_digest TEXT,
    p_policy_result JSONB,
    p_policy_result_digest TEXT,
    p_human_decision TEXT,
    p_human_approval_id UUID,
    p_expires_at TIMESTAMPTZ
) RETURNS TABLE(authorization_id UUID,expires_at TIMESTAMPTZ)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    challenge public.company_extension_effect_policy_challenges%ROWTYPE;
    existing public.company_extension_effect_policy_authorizations%ROWTYPE;
    issued_at TIMESTAMPTZ := clock_timestamp();
    expected_result JSONB;
    expected_result_digest TEXT;
    approval public.company_extension_effect_human_approvals%ROWTYPE;
    current_tenant_decision TEXT;
    current_tenant_state_version BIGINT;
    current_tenant_policy_digest TEXT;
    current_extension_requirement TEXT;
    current_task_decision TEXT;
    current_task_state TEXT;
    current_task_requires_human BOOLEAN;
    current_task_updated_at TIMESTAMPTZ;
    current_core_decision TEXT;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_executor','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy authorization requires host executor';
    END IF;
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF jsonb_typeof(p_policy_advice)<>'array'
       OR jsonb_typeof(p_policy_result)<>'object'
       OR p_human_decision NOT IN ('not_required','approved') THEN
        RAISE EXCEPTION USING ERRCODE='22023',
            MESSAGE='extension effect policy authorization input is malformed';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended(
        p_company_id::TEXT || chr(31) || p_challenge_id::TEXT, 0
    ));
    SELECT challenge_row.* INTO challenge
      FROM public.company_extension_effect_policy_challenges challenge_row
     WHERE challenge_row.company_id=p_company_id
       AND challenge_row.challenge_id=p_challenge_id
       AND challenge_row.policy_advice=p_policy_advice
       AND challenge_row.policy_advice_digest=p_policy_advice_digest
       AND challenge_row.consumed_at IS NULL
       AND challenge_row.invalidated_at IS NULL
       AND challenge_row.expires_at>issued_at
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge is missing, expired, consumed, or mismatched';
    END IF;
    IF NOT public.company_extension_effect_authority_valid(
        challenge.company_id,challenge.authority_token_id,challenge.extension_row_id,
        challenge.principal_id,challenge.task_id,challenge.run_id,
        challenge.extension_id,challenge.extension_version,challenge.capability,
        challenge.effect,challenge.resource_scope
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect authority changed before final authorization';
    END IF;
    SELECT policy.decision,policy.state_version,policy.policy_digest
      INTO current_tenant_decision,current_tenant_state_version,
           current_tenant_policy_digest
      FROM public.company_extension_effect_policies policy
     WHERE policy.company_id=challenge.company_id
       AND policy.capability=challenge.capability AND policy.effect=challenge.effect
     FOR SHARE;
    SELECT CASE COALESCE(extension.manifest#>>'{spec,governance,humanApproval}',
                         'policy_controlled')
               WHEN 'always' THEN 'require_human_approval'
               WHEN 'never' THEN 'allow'
               WHEN 'policy_controlled' THEN 'allow'
               ELSE 'deny' END
      INTO current_extension_requirement
      FROM public.company_extensions extension
     WHERE extension.id=challenge.extension_row_id
       AND extension.company_id=challenge.company_id
       AND extension.status='trusted'
     FOR SHARE;
    IF challenge.task_id IS NULL THEN
        current_task_decision := 'allow';
    ELSE
        SELECT CASE
                   WHEN task.state IN ('open','in_progress') AND task.requires_human
                       THEN 'require_human_approval'
                   WHEN task.state IN ('open','in_progress') AND NOT task.requires_human
                       THEN 'allow'
                   WHEN task.state IN ('blocked','waiting_admin')
                       THEN 'require_human_approval'
                   ELSE 'deny' END,
               task.state,task.requires_human,task.updated_at
          INTO current_task_decision,current_task_state,
               current_task_requires_human,current_task_updated_at
          FROM public.tasks task
         WHERE task.company_id=challenge.company_id AND task.id=challenge.task_id
         FOR SHARE;
        IF NOT FOUND THEN current_task_decision := 'deny'; END IF;
    END IF;
    current_core_decision := CASE challenge.effect
        WHEN 'financial_effect' THEN 'require_human_approval'
        WHEN 'identity_or_permission_change' THEN 'require_human_approval'
        WHEN 'destructive_effect' THEN 'require_human_approval'
        ELSE 'allow' END;
    IF current_tenant_decision IS DISTINCT FROM challenge.tenant_decision
       OR current_tenant_state_version IS DISTINCT FROM challenge.tenant_policy_state_version
       OR current_tenant_policy_digest IS DISTINCT FROM challenge.tenant_policy_digest
       OR current_extension_requirement IS DISTINCT FROM challenge.extension_requirement
       OR current_task_decision IS DISTINCT FROM challenge.task_decision
       OR current_task_state IS DISTINCT FROM challenge.task_authority_state
       OR current_task_requires_human IS DISTINCT FROM challenge.task_authority_requires_human
       OR current_task_updated_at IS DISTINCT FROM challenge.task_authority_updated_at
       OR current_core_decision IS DISTINCT FROM challenge.core_decision THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect authoritative policy changed after challenge';
    END IF;
    IF p_human_approval_id IS NOT NULL THEN
        SELECT approval_row.* INTO approval
          FROM public.company_extension_effect_human_approvals approval_row
         WHERE approval_row.approval_id=p_human_approval_id
           AND approval_row.company_id=p_company_id
           AND approval_row.challenge_id=p_challenge_id
           AND approval_row.operation_id=challenge.operation_id
           AND approval_row.effect_principal_id=challenge.principal_id
           AND approval_row.policy_input_digest=challenge.policy_input_digest
           AND approval_row.policy_advice_digest=challenge.policy_advice_digest
           AND approval_row.consumed_at IS NULL
         FOR UPDATE;
        IF NOT FOUND OR approval.decision<>'approved' OR p_human_decision<>'approved' THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect final authorization approval is invalid';
        END IF;
    ELSIF p_human_decision<>'not_required' THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect final authorization human decision is invalid';
    END IF;
    IF (
        challenge.core_decision='require_human_approval'
        OR challenge.tenant_decision='require_human_approval'
        OR challenge.extension_requirement='require_human_approval'
        OR challenge.task_decision='require_human_approval'
        OR EXISTS (SELECT 1 FROM jsonb_array_elements(challenge.policy_advice) advice
                    WHERE advice->>'decision'='require_human_approval')
    ) AND p_human_approval_id IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect final authorization requires exact human approval';
    END IF;
    expected_result := public.company_extension_effect_compose_policy_result(
        p_company_id,p_challenge_id,p_human_decision
    );
    expected_result_digest := 'sha256:' || encode(digest(convert_to(
        public.company_extension_canonical_json(expected_result),'UTF8'
    ),'sha256'),'hex');
    IF expected_result->>'decision'<>'allow'
       OR p_policy_result IS DISTINCT FROM expected_result
       OR p_policy_result_digest IS DISTINCT FROM expected_result_digest THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect final authorization result is not authoritative';
    END IF;
    SELECT authorization_row.* INTO existing
      FROM public.company_extension_effect_policy_authorizations authorization_row
     WHERE authorization_row.company_id=p_company_id
       AND authorization_row.operation_id=challenge.operation_id
       AND authorization_row.consumed_at IS NULL
       AND authorization_row.invalidated_at IS NULL
     ORDER BY authorization_row.created_at DESC
     LIMIT 1
     FOR UPDATE;
    IF FOUND AND existing.expires_at>issued_at THEN
        IF existing.challenge_id IS DISTINCT FROM p_challenge_id
           OR existing.policy_advice_digest IS DISTINCT FROM p_policy_advice_digest
           OR existing.policy_result_digest IS DISTINCT FROM p_policy_result_digest
           OR existing.human_approval_id IS DISTINCT FROM p_human_approval_id THEN
            RAISE EXCEPTION USING ERRCODE='23505',
                MESSAGE='operation already has a different live final policy authorization';
        END IF;
        RETURN QUERY SELECT existing.authorization_id,existing.expires_at;
        RETURN;
    ELSIF FOUND THEN
        UPDATE public.company_extension_effect_policy_authorizations
           SET invalidated_at=issued_at,
               invalidation_reason='expired_before_consumption'
         WHERE company_extension_effect_policy_authorizations.authorization_id=
               existing.authorization_id
           AND consumed_at IS NULL AND invalidated_at IS NULL;
    END IF;
    RETURN QUERY
    INSERT INTO public.company_extension_effect_policy_authorizations(
        company_id,challenge_id,authority_token_id,extension_row_id,principal_id,
        task_id,run_id,invocation_id,operation_id,extension_id,extension_version,
        capability,effect,resource_scope,idempotency_key,input_digest,prepared_effect,
        effect_envelope,policy_input_digest,tenant_policy_state_version,
        tenant_policy_digest,task_authority_digest,task_authority_state,
        task_authority_requires_human,task_authority_updated_at,policy_advice,
        policy_advice_digest,policy_result,policy_result_digest,human_decision,
        human_approval_id,decision,expires_at
    ) VALUES (
        challenge.company_id,challenge.challenge_id,challenge.authority_token_id,
        challenge.extension_row_id,challenge.principal_id,challenge.task_id,
        challenge.run_id,challenge.invocation_id,challenge.operation_id,
        challenge.extension_id,challenge.extension_version,challenge.capability,
        challenge.effect,challenge.resource_scope,challenge.idempotency_key,
        challenge.input_digest,challenge.prepared_effect,challenge.effect_envelope,
        challenge.policy_input_digest,challenge.tenant_policy_state_version,
        challenge.tenant_policy_digest,challenge.task_authority_digest,
        challenge.task_authority_state,challenge.task_authority_requires_human,
        challenge.task_authority_updated_at,p_policy_advice,p_policy_advice_digest,
        p_policy_result,p_policy_result_digest,p_human_decision,p_human_approval_id,
        'allow',LEAST(p_expires_at,challenge.expires_at,issued_at+interval '2 minutes')
    ) RETURNING
        company_extension_effect_policy_authorizations.authorization_id,
        company_extension_effect_policy_authorizations.expires_at;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_consume_extension_effect_policy_authorization(
    p_authorization_id UUID,
    p_consumed_at TIMESTAMPTZ
) RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    authorization_company_id UUID;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_runtime','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy authorization consumption requires host runtime';
    END IF;
    SELECT company_id INTO authorization_company_id
      FROM public.company_extension_effect_policy_authorizations
     WHERE authorization_id=p_authorization_id
     FOR UPDATE;
    IF NOT FOUND
       OR public.app_current_company_id() IS DISTINCT FROM authorization_company_id THEN
        RETURN FALSE;
    END IF;
    UPDATE public.company_extension_effect_policy_authorizations
       SET consumed_at=p_consumed_at
     WHERE authorization_id=p_authorization_id
       AND consumed_at IS NULL AND invalidated_at IS NULL;
    RETURN FOUND;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_consume_extension_effect_policy_challenge(
    p_challenge_id UUID,
    p_consumed_at TIMESTAMPTZ
) RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    challenge_company_id UUID;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_runtime','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge consumption requires host runtime';
    END IF;
    SELECT company_id INTO challenge_company_id
      FROM public.company_extension_effect_policy_challenges
     WHERE challenge_id=p_challenge_id
     FOR UPDATE;
    IF NOT FOUND OR public.app_current_company_id() IS DISTINCT FROM challenge_company_id THEN
        RETURN FALSE;
    END IF;
    UPDATE public.company_extension_effect_policy_challenges
       SET consumed_at=p_consumed_at
     WHERE challenge_id=p_challenge_id
       AND consumed_at IS NULL AND invalidated_at IS NULL;
    RETURN FOUND;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_consume_extension_effect_human_approval(
    p_approval_id UUID,
    p_consumed_at TIMESTAMPTZ
) RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    approval_company_id UUID;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_runtime','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect human approval consumption requires host runtime';
    END IF;
    SELECT company_id INTO approval_company_id
      FROM public.company_extension_effect_human_approvals
     WHERE approval_id=p_approval_id
     FOR UPDATE;
    IF NOT FOUND OR public.app_current_company_id() IS DISTINCT FROM approval_company_id THEN
        RETURN FALSE;
    END IF;
    UPDATE public.company_extension_effect_human_approvals
       SET consumed_at=p_consumed_at
     WHERE approval_id=p_approval_id AND consumed_at IS NULL;
    RETURN FOUND;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_extension_effect_operation_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    expected_action TEXT;
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'extension effect operations cannot be deleted';
    ELSIF TG_OP = 'INSERT' THEN
        IF NEW.state <> 'prepared' OR NEW.state_version <> 1 THEN
            RAISE EXCEPTION 'extension effect operation must begin prepared at version 1';
        END IF;
        IF NEW.policy_input_digest IS NULL
           OR NEW.policy_advice_digest IS NULL
           OR NEW.policy_result_digest IS NULL
           OR NEW.effective_policy_decision <> 'allow'
           OR NEW.authority_token_id IS NULL
           OR NEW.policy_challenge_id IS NULL
           OR NEW.policy_authorization_id IS NULL THEN
            RAISE EXCEPTION 'new extension effect operation requires complete policy identity';
        END IF;
    ELSE
        IF ROW(
            NEW.operation_id, NEW.company_id, NEW.extension_row_id,
            NEW.extension_id, NEW.extension_version, NEW.principal_id,
            NEW.task_id, NEW.run_id, NEW.invocation_id, NEW.capability,
            NEW.effect, NEW.idempotency_key, NEW.input_digest,
            NEW.policy_input_digest, NEW.policy_advice_digest,
            NEW.policy_result_digest, NEW.effective_policy_decision, NEW.authority_token_id,
            NEW.policy_challenge_id, NEW.policy_authorization_id,
            NEW.resource_scope, NEW.prepared_effect, NEW.prepared_at
        ) IS DISTINCT FROM ROW(
            OLD.operation_id, OLD.company_id, OLD.extension_row_id,
            OLD.extension_id, OLD.extension_version, OLD.principal_id,
            OLD.task_id, OLD.run_id, OLD.invocation_id, OLD.capability,
            OLD.effect, OLD.idempotency_key, OLD.input_digest,
            OLD.policy_input_digest, OLD.policy_advice_digest,
            OLD.policy_result_digest, OLD.effective_policy_decision, OLD.authority_token_id,
            OLD.policy_challenge_id, OLD.policy_authorization_id,
            OLD.resource_scope, OLD.prepared_effect, OLD.prepared_at
        ) THEN
            RAISE EXCEPTION 'extension effect operation identity is immutable';
        END IF;
        IF OLD.policy_input_digest IS NULL
           AND NEW.state NOT IN ('reconciliation_required','failed') THEN
            RAISE EXCEPTION 'legacy unbound extension effect may only reconcile or fail';
        END IF;
        IF NEW.state_version <> OLD.state_version + 1 THEN
            RAISE EXCEPTION 'extension effect state version must advance exactly once';
        END IF;
        IF NEW.latest_receipt_id = OLD.latest_receipt_id THEN
            RAISE EXCEPTION 'extension effect transition requires a new receipt';
        END IF;
        IF NOT (
            (OLD.state = 'prepared' AND NEW.state IN (
                'committed', 'reconciliation_required', 'failed'))
            OR (OLD.state = 'committed' AND NEW.state IN (
                'verified', 'reconciliation_required', 'failed'))
            OR (OLD.state = 'reconciliation_required' AND NEW.state IN (
                'committed', 'verified', 'failed'))
        ) THEN
            RAISE EXCEPTION 'invalid extension effect transition % -> %',
                OLD.state, NEW.state;
        END IF;
    END IF;

    -- The receipt is evidence, not authority. Re-resolve the durable token,
    -- trusted manifest, tenant policy, task gate, kill switches, and exact
    -- resource grant for every insert/transition so a caller cannot forge an
    -- `extension_host` receipt and matching digest strings.
    IF NEW.authority_token_id IS NOT NULL THEN
        IF NOT public.company_extension_effect_authority_valid(
            NEW.company_id,NEW.authority_token_id,NEW.extension_row_id,
            NEW.principal_id,NEW.task_id,NEW.run_id,NEW.extension_id,
            NEW.extension_version,NEW.capability,NEW.effect,NEW.resource_scope
        ) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect durable authority is stale or mismatched';
        END IF;
        IF NEW.policy_challenge_id IS NOT NULL AND NOT EXISTS (
            SELECT 1 FROM public.company_extension_effect_policy_challenges challenge
             WHERE challenge.challenge_id=NEW.policy_challenge_id
               AND challenge.company_id=NEW.company_id
               AND challenge.authority_token_id=NEW.authority_token_id
               AND challenge.extension_row_id=NEW.extension_row_id
               AND challenge.principal_id=NEW.principal_id
               AND challenge.task_id IS NOT DISTINCT FROM NEW.task_id
               AND challenge.run_id IS NOT DISTINCT FROM NEW.run_id
               AND challenge.invocation_id=NEW.invocation_id
               AND challenge.operation_id=NEW.operation_id
               AND challenge.extension_id=NEW.extension_id
               AND challenge.extension_version=NEW.extension_version
               AND challenge.capability=NEW.capability
               AND challenge.effect=NEW.effect
               AND challenge.resource_scope=NEW.resource_scope
               AND challenge.idempotency_key=NEW.idempotency_key
               AND challenge.input_digest=NEW.input_digest
               AND challenge.prepared_effect=NEW.prepared_effect
               AND challenge.policy_input_digest=NEW.policy_input_digest
               AND challenge.consumed_at IS NOT NULL
        ) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect requires its exact consumed policy challenge';
        END IF;
        IF NEW.policy_authorization_id IS NOT NULL AND NOT EXISTS (
            SELECT 1 FROM public.company_extension_effect_policy_authorizations AS authorization_row
             WHERE authorization_row.authorization_id=NEW.policy_authorization_id
               AND authorization_row.company_id=NEW.company_id
               AND authorization_row.challenge_id=NEW.policy_challenge_id
               AND authorization_row.authority_token_id=NEW.authority_token_id
               AND authorization_row.extension_row_id=NEW.extension_row_id
               AND authorization_row.principal_id=NEW.principal_id
               AND authorization_row.task_id IS NOT DISTINCT FROM NEW.task_id
               AND authorization_row.run_id IS NOT DISTINCT FROM NEW.run_id
               AND authorization_row.invocation_id=NEW.invocation_id
               AND authorization_row.operation_id=NEW.operation_id
               AND authorization_row.extension_id=NEW.extension_id
               AND authorization_row.extension_version=NEW.extension_version
               AND authorization_row.capability=NEW.capability
               AND authorization_row.effect=NEW.effect
               AND authorization_row.resource_scope=NEW.resource_scope
               AND authorization_row.idempotency_key=NEW.idempotency_key
               AND authorization_row.input_digest=NEW.input_digest
               AND authorization_row.prepared_effect=NEW.prepared_effect
               AND authorization_row.policy_input_digest=NEW.policy_input_digest
               AND authorization_row.policy_advice_digest=NEW.policy_advice_digest
               AND authorization_row.policy_result_digest=NEW.policy_result_digest
               AND authorization_row.decision=NEW.effective_policy_decision
               AND authorization_row.consumed_at IS NOT NULL
        ) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='extension effect requires its exact consumed final policy authorization';
        END IF;
    END IF;

    expected_action := CASE NEW.state
        WHEN 'prepared' THEN 'authored_extension_effect_prepared'
        WHEN 'committed' THEN 'authored_extension_effect_committed'
        WHEN 'verified' THEN 'authored_extension_effect_verified'
        WHEN 'reconciliation_required' THEN
            'authored_extension_effect_reconciliation_required'
        WHEN 'failed' THEN 'authored_extension_effect_failed'
    END;
    IF NOT EXISTS (
        SELECT 1
          FROM public.governance_events_stored receipt
         WHERE receipt.id = NEW.latest_receipt_id
           AND receipt.company_id = NEW.company_id
           AND receipt.actor = 'extension_host'
           AND receipt.origin = 'system'
           AND receipt.action = expected_action
           AND receipt.subject_type = 'company_extension_effect'
           AND receipt.subject_id = NEW.operation_id::text
           AND receipt.payload ->> 'operation_id' = NEW.operation_id::text
           AND receipt.payload ->> 'extension_id' = NEW.extension_id
           AND receipt.payload ->> 'extension_version' = NEW.extension_version
           AND receipt.payload ->> 'state' = NEW.state
           AND receipt.payload ->> 'capability' = NEW.capability
           AND receipt.payload ->> 'effect' = NEW.effect
           AND receipt.payload ->> 'state_version' = NEW.state_version::text
           AND receipt.payload ->> 'input_digest' = NEW.input_digest
           AND (
               (NEW.authority_token_id IS NULL AND NOT receipt.payload ? 'token_id')
               OR receipt.payload ->> 'token_id'=NEW.authority_token_id::text
           )
           AND (
               (NEW.policy_input_digest IS NULL
                AND NOT receipt.payload ? 'policy_input_digest'
                AND NOT receipt.payload ? 'policy_advice_digest'
                AND NOT receipt.payload ? 'policy_result_digest'
                AND NOT receipt.payload ? 'policy_decision')
               OR
               (receipt.payload ->> 'policy_input_digest' = NEW.policy_input_digest
                AND receipt.payload ->> 'policy_advice_digest' = NEW.policy_advice_digest
                AND receipt.payload ->> 'policy_result_digest' = NEW.policy_result_digest
                AND receipt.payload ->> 'policy_decision' = NEW.effective_policy_decision)
           )
    ) THEN
        RAISE EXCEPTION 'extension effect transition requires its matching system receipt';
    END IF;
    RETURN NEW;
END;
$$;

REVOKE ALL ON FUNCTION public.company_extension_effect_operation_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_extension_effect_policy_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_extension_effect_policy_event_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_extension_effect_policy_requires_event() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_extension_canonical_json(JSONB) FROM PUBLIC;

ALTER TABLE public.company_extension_effect_policies ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_policy_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_policy_challenges ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_human_approvals ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_policy_authorizations ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_operations ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_policies FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_policy_events FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_policy_challenges FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_human_approvals FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_policy_authorizations FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_operations FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_extension_effect_events FORCE ROW LEVEL SECURITY;

CREATE POLICY company_isolation ON public.company_extension_effect_policies
USING (company_id = public.app_current_company_id())
WITH CHECK (company_id = public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_extension_effect_policy_events
USING (company_id = public.app_current_company_id())
WITH CHECK (company_id = public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_extension_effect_policy_challenges
USING (company_id = public.app_current_company_id())
WITH CHECK (company_id = public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_extension_effect_human_approvals
USING (company_id = public.app_current_company_id())
WITH CHECK (company_id = public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_extension_effect_policy_authorizations
USING (company_id = public.app_current_company_id())
WITH CHECK (company_id = public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_extension_effect_operations
USING (company_id = public.app_current_company_id())
WITH CHECK (company_id = public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_extension_effect_events
USING (company_id = public.app_current_company_id())
WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_extension_effect_policies,
              public.company_extension_effect_policy_events,
              public.company_extension_effect_policy_challenges,
              public.company_extension_effect_human_approvals,
              public.company_extension_effect_policy_authorizations FROM PUBLIC;
GRANT SELECT ON public.company_extension_effect_policies,
                public.company_extension_effect_policy_events,
                public.company_extension_effect_policy_authorizations TO hsm_company_runtime;
GRANT ALL ON public.company_extension_effect_policies,
             public.company_extension_effect_policy_events,
             public.company_extension_effect_policy_challenges,
             public.company_extension_effect_human_approvals,
             public.company_extension_effect_policy_authorizations TO hsm_admin;
GRANT SELECT ON public.company_extension_effect_policies TO hsm_company_executor;
GRANT SELECT ON public.company_extension_effect_policy_challenges
    TO hsm_company_executor;
GRANT SELECT,INSERT ON public.company_extension_effect_human_approvals TO hsm_company_executor;
GRANT SELECT ON public.company_extension_effect_policy_authorizations
    TO hsm_company_executor;

-- Effect ledgers are never a caller-owned projection. Runtime may inspect
-- them through RLS, but the host-only write path must cross the guarded
-- migration-owner routine boundary rather than direct table DML.
REVOKE INSERT,UPDATE,DELETE ON public.company_extension_effect_operations,
                               public.company_extension_effect_events
    FROM hsm_company_runtime;
GRANT SELECT ON public.company_extension_effect_operations,
                public.company_extension_effect_events TO hsm_company_runtime;

CREATE OR REPLACE FUNCTION public.company_prepare_extension_effect(
    p_operation JSONB,
    p_effect_envelope JSONB
) RETURNS TABLE(
    prepared_at TIMESTAMPTZ,
    committed_at TIMESTAMPTZ,
    terminal_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ
)
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    operation_company_id UUID := (p_operation->>'companyId')::UUID;
    operation_authorization_id UUID := (p_operation->>'policyAuthorizationId')::UUID;
    operation_challenge_id UUID;
    policy_authorization RECORD;
    challenge RECORD;
    current_tenant_decision TEXT;
    current_tenant_state_version BIGINT;
    current_tenant_policy_digest TEXT;
    current_extension_requirement TEXT;
    current_task_decision TEXT;
    current_task_state TEXT;
    current_task_requires_human BOOLEAN;
    current_task_updated_at TIMESTAMPTZ;
    current_core_decision TEXT;
    consumed_at TIMESTAMPTZ;
    prepared_row public.company_extension_effect_operations%ROWTYPE;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_runtime','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect prepare requires the Company OS host runtime';
    END IF;
    IF public.app_current_company_id() IS DISTINCT FROM operation_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect prepare requires exact host tenant context';
    END IF;
    SELECT authorization_row.* INTO policy_authorization
      FROM public.company_extension_effect_policy_authorizations authorization_row
     WHERE authorization_row.authorization_id=operation_authorization_id
       AND authorization_row.company_id=operation_company_id
       AND authorization_row.authority_token_id=(p_operation->>'authorityTokenId')::UUID
       AND authorization_row.extension_row_id=(p_operation->>'extensionRowId')::UUID
       AND authorization_row.principal_id=(p_operation->>'principalId')::UUID
       AND authorization_row.task_id IS NOT DISTINCT FROM NULLIF(p_operation->>'taskId','')::UUID
       AND authorization_row.run_id IS NOT DISTINCT FROM NULLIF(p_operation->>'runId','')::UUID
       AND authorization_row.invocation_id=(p_operation->>'invocationId')::UUID
       AND authorization_row.operation_id=(p_operation->>'operationId')::UUID
       AND authorization_row.extension_id=p_operation->>'extensionId'
       AND authorization_row.extension_version=p_operation->>'extensionVersion'
       AND authorization_row.capability=p_operation->>'capability'
       AND authorization_row.effect=p_operation->>'effect'
       AND authorization_row.resource_scope=p_operation->'resource'
       AND authorization_row.idempotency_key=p_operation->>'idempotencyKey'
       AND authorization_row.input_digest=p_operation->>'inputDigest'
       AND authorization_row.prepared_effect=p_operation->'preparedEffect'
       AND authorization_row.effect_envelope=p_effect_envelope
       AND authorization_row.decision='allow'
       AND authorization_row.consumed_at IS NULL
       AND authorization_row.invalidated_at IS NULL
       AND authorization_row.expires_at>clock_timestamp()
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect final policy authorization is missing, expired, consumed, or mismatched';
    END IF;
    operation_challenge_id := policy_authorization.challenge_id;
    SELECT challenge_row.* INTO challenge
      FROM public.company_extension_effect_policy_challenges challenge_row
     WHERE challenge_row.challenge_id=policy_authorization.challenge_id
       AND challenge_row.company_id=policy_authorization.company_id
       AND challenge_row.policy_input_digest=policy_authorization.policy_input_digest
       AND challenge_row.policy_advice_digest=policy_authorization.policy_advice_digest
       AND challenge_row.consumed_at IS NULL
       AND challenge_row.invalidated_at IS NULL
       AND challenge_row.expires_at>clock_timestamp()
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy challenge is missing, expired, consumed, or mismatched';
    END IF;
    IF NOT public.company_extension_effect_authority_valid(
        challenge.company_id,challenge.authority_token_id,challenge.extension_row_id,
        challenge.principal_id,challenge.task_id,challenge.run_id,
        challenge.extension_id,challenge.extension_version,challenge.capability,
        challenge.effect,challenge.resource_scope
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect authority changed after policy challenge';
    END IF;
    SELECT policy.decision,policy.state_version,policy.policy_digest
      INTO current_tenant_decision,current_tenant_state_version,current_tenant_policy_digest
      FROM public.company_extension_effect_policies policy
     WHERE policy.company_id=challenge.company_id
       AND policy.capability=challenge.capability AND policy.effect=challenge.effect
     FOR SHARE;
    IF NOT FOUND
       OR current_tenant_decision IS DISTINCT FROM challenge.tenant_decision
       OR current_tenant_state_version IS DISTINCT FROM challenge.tenant_policy_state_version
       OR current_tenant_policy_digest IS DISTINCT FROM challenge.tenant_policy_digest THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect tenant policy changed after challenge';
    END IF;
    SELECT CASE COALESCE(extension.manifest#>>'{spec,governance,humanApproval}','policy_controlled')
               WHEN 'always' THEN 'require_human_approval' ELSE 'allow' END
      INTO current_extension_requirement
      FROM public.company_extensions extension
     WHERE extension.id=challenge.extension_row_id AND extension.company_id=challenge.company_id
     FOR SHARE;
    IF challenge.task_id IS NULL THEN
        current_task_decision := 'allow';
        current_task_state := NULL;
        current_task_requires_human := NULL;
        current_task_updated_at := NULL;
    ELSE
        SELECT CASE
                   WHEN task.state IN ('open','in_progress') AND task.requires_human
                       THEN 'require_human_approval'
                   WHEN task.state IN ('open','in_progress') AND NOT task.requires_human
                       THEN 'allow'
                   WHEN task.state IN ('blocked','waiting_admin')
                       THEN 'require_human_approval'
                   ELSE 'deny'
               END,
               task.state,task.requires_human,task.updated_at
          INTO current_task_decision,current_task_state,
               current_task_requires_human,current_task_updated_at
          FROM public.tasks task
         WHERE task.company_id=challenge.company_id AND task.id=challenge.task_id
         FOR SHARE;
        IF NOT FOUND THEN current_task_decision := 'deny'; END IF;
    END IF;
    /* legacy CASE retained in the challenge projection contract above */
    /*
    current_task_decision := CASE
        WHEN challenge.task_id IS NULL THEN 'allow'
        WHEN EXISTS (SELECT 1 FROM public.tasks task
                      WHERE task.company_id=challenge.company_id AND task.id=challenge.task_id
                        AND task.state IN ('open','in_progress') AND task.requires_human)
            THEN 'require_human_approval'
        WHEN EXISTS (SELECT 1 FROM public.tasks task
                      WHERE task.company_id=challenge.company_id AND task.id=challenge.task_id
                        AND task.state IN ('open','in_progress') AND NOT task.requires_human)
            THEN 'allow'
        ELSE 'deny' END;
    */
    current_core_decision := CASE challenge.effect
        WHEN 'financial_effect' THEN 'require_human_approval'
        WHEN 'identity_or_permission_change' THEN 'require_human_approval'
        WHEN 'destructive_effect' THEN 'require_human_approval'
        ELSE 'allow' END;
    IF current_extension_requirement IS DISTINCT FROM challenge.extension_requirement
       OR current_task_decision IS DISTINCT FROM challenge.task_decision
       OR current_task_state IS DISTINCT FROM challenge.task_authority_state
       OR current_task_requires_human IS DISTINCT FROM challenge.task_authority_requires_human
       OR current_task_updated_at IS DISTINCT FROM challenge.task_authority_updated_at
       OR current_core_decision IS DISTINCT FROM challenge.core_decision THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect authoritative policy changed after challenge';
    END IF;

    IF current_core_decision='deny'
       OR current_tenant_decision='deny'
       OR current_extension_requirement='deny'
       OR current_task_decision='deny'
       OR EXISTS (SELECT 1 FROM jsonb_array_elements(policy_authorization.policy_advice) advice
                   WHERE advice->>'decision'='deny') THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy denied execution';
    END IF;
    IF policy_authorization.policy_advice IS DISTINCT FROM challenge.policy_advice
       OR policy_authorization.policy_result->>'schema'<>'hsm.extension.policy_result.v1'
       OR policy_authorization.policy_result->>'decision'<>'allow'
       OR policy_authorization.policy_result->>'humanDecision'<>policy_authorization.human_decision
       OR policy_authorization.policy_result->>'inputDigest'<>policy_authorization.policy_input_digest
       OR policy_authorization.policy_result->>'adviceDigest'<>policy_authorization.policy_advice_digest THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect final policy result or advice is not exact';
    END IF;
    IF (current_core_decision='require_human_approval'
        OR current_tenant_decision='require_human_approval'
        OR current_extension_requirement='require_human_approval'
        OR current_task_decision='require_human_approval'
        OR EXISTS (SELECT 1 FROM jsonb_array_elements(policy_authorization.policy_advice) advice
                    WHERE advice->>'decision'='require_human_approval'))
       AND (policy_authorization.human_decision<>'approved'
            OR policy_authorization.human_approval_id IS NULL) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect requires exact approved human evidence';
    END IF;
    IF policy_authorization.human_approval_id IS NOT NULL AND NOT EXISTS (
        SELECT 1
          FROM public.company_extension_effect_human_approvals approval_row
          JOIN public.company_webauthn_ceremonies ceremony
            ON ceremony.id=approval_row.webauthn_ceremony_id
           AND ceremony.company_id=approval_row.company_id
          JOIN public.company_webauthn_credentials credential
            ON credential.company_id=ceremony.company_id
           AND credential.principal=ceremony.principal
           AND credential.credential_id=approval_row.webauthn_credential_id
          JOIN public.company_signing_keys signing_key
            ON signing_key.id=credential.signing_key_id
           AND signing_key.company_id=credential.company_id
         WHERE approval_row.approval_id=policy_authorization.human_approval_id
           AND approval_row.company_id=policy_authorization.company_id
           AND approval_row.challenge_id=policy_authorization.challenge_id
           AND approval_row.operation_id=policy_authorization.operation_id
           AND approval_row.effect_principal_id=policy_authorization.principal_id
           AND approval_row.policy_input_digest=policy_authorization.policy_input_digest
           AND approval_row.policy_advice_digest=policy_authorization.policy_advice_digest
           AND approval_row.decision='approved' AND approval_row.consumed_at IS NULL
           AND ceremony.kind='authentication'
           AND ceremony.principal=approval_row.principal
           AND ceremony.payload_digest=approval_row.webauthn_payload_digest
           AND ceremony.consumed_at IS NOT NULL
           AND ceremony.consumed_at<=ceremony.expires_at
           AND credential.counter=approval_row.webauthn_counter
           AND signing_key.key_id=approval_row.webauthn_key_id
           AND signing_key.principal_kind='human'
           AND signing_key.algorithm='es256'
           AND signing_key.verification_scheme='webauthn'
           AND signing_key.status='active' AND NOT signing_key.compromised
           AND signing_key.not_before<=clock_timestamp()
           AND (signing_key.expires_at IS NULL
                OR signing_key.expires_at>clock_timestamp())
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect approval evidence is stale, revoked, or mismatched';
    END IF;
    consumed_at := clock_timestamp();
    IF NOT public.company_consume_extension_effect_policy_authorization(
        policy_authorization.authorization_id,consumed_at
    ) THEN
        RAISE EXCEPTION 'extension effect authorization consume raced';
    END IF;
    IF NOT public.company_consume_extension_effect_policy_challenge(
        challenge.challenge_id,consumed_at
    ) THEN
        RAISE EXCEPTION 'extension effect challenge consume raced';
    END IF;
    IF policy_authorization.human_approval_id IS NOT NULL THEN
        IF NOT public.company_consume_extension_effect_human_approval(
            policy_authorization.human_approval_id,consumed_at
        ) THEN
            RAISE EXCEPTION 'extension effect approval consume raced';
        END IF;
    END IF;
    INSERT INTO public.company_extension_effect_operations (
            operation_id,company_id,extension_row_id,extension_id,extension_version,
            principal_id,task_id,run_id,invocation_id,capability,effect,resource_scope,
            idempotency_key,input_digest,policy_input_digest,policy_advice_digest,
            policy_result_digest,effective_policy_decision,authority_token_id,
            policy_challenge_id,policy_authorization_id,state,
            state_version,prepared_effect,verification,failure,latest_receipt_id,
            prepared_at,updated_at
        ) VALUES (
            (p_operation->>'operationId')::UUID,operation_company_id,
            (p_operation->>'extensionRowId')::UUID,p_operation->>'extensionId',
            p_operation->>'extensionVersion',(p_operation->>'principalId')::UUID,
            NULLIF(p_operation->>'taskId','')::UUID,
            NULLIF(p_operation->>'runId','')::UUID,
            (p_operation->>'invocationId')::UUID,p_operation->>'capability',
            p_operation->>'effect',p_operation->'resource',
            p_operation->>'idempotencyKey',p_operation->>'inputDigest',
            policy_authorization.policy_input_digest,policy_authorization.policy_advice_digest,
            policy_authorization.policy_result_digest,policy_authorization.decision,
            (p_operation->>'authorityTokenId')::UUID,operation_challenge_id,
            policy_authorization.authorization_id,'prepared',1,
            p_operation->'preparedEffect','{}'::JSONB,'{}'::JSONB,
            (p_operation->>'receiptId')::UUID,
            (p_operation->>'occurredAt')::TIMESTAMPTZ,
            (p_operation->>'occurredAt')::TIMESTAMPTZ
        )
        RETURNING * INTO prepared_row;
    INSERT INTO public.company_extension_effect_events (
            company_id,operation_id,sequence,state,effect_envelope,receipt_id,created_at
        ) VALUES (
            operation_company_id,(p_operation->>'operationId')::UUID,1,'prepared',
            p_effect_envelope,(p_operation->>'receiptId')::UUID,
            (p_operation->>'occurredAt')::TIMESTAMPTZ
        );
    RETURN QUERY SELECT prepared_row.prepared_at,prepared_row.committed_at,
                        prepared_row.terminal_at,prepared_row.updated_at;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_transition_extension_effect(
    p_transition JSONB,
    p_effect_envelope JSONB
) RETURNS TABLE(
    prepared_at TIMESTAMPTZ,
    committed_at TIMESTAMPTZ,
    terminal_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ
)
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    transition_company_id UUID := (p_transition->>'companyId')::UUID;
    next_version BIGINT := (p_transition->>'nextStateVersion')::BIGINT;
    changed BIGINT;
    transitioned_row public.company_extension_effect_operations%ROWTYPE;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_runtime','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect transition requires the Company OS host runtime';
    END IF;
    IF public.app_current_company_id() IS DISTINCT FROM transition_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect transition requires exact host tenant context';
    END IF;
    UPDATE public.company_extension_effect_operations
           SET state=p_transition->>'state',state_version=next_version,
               external_reference=NULLIF(p_transition->>'externalReference',''),
               verification=COALESCE(p_transition->'verification','{}'::JSONB),
               failure=COALESCE(p_transition->'failure','{}'::JSONB),
               latest_receipt_id=(p_transition->>'receiptId')::UUID,
               committed_at=CASE
                   WHEN p_transition->>'state' IN ('committed','verified')
                   THEN COALESCE(committed_at,(p_transition->>'occurredAt')::TIMESTAMPTZ)
                   ELSE committed_at END,
               terminal_at=CASE
                   WHEN p_transition->>'state' IN ('verified','failed')
                   THEN (p_transition->>'occurredAt')::TIMESTAMPTZ ELSE NULL END,
               updated_at=clock_timestamp()
         WHERE company_id=transition_company_id
           AND extension_row_id=(p_transition->>'extensionRowId')::UUID
           AND operation_id=(p_transition->>'operationId')::UUID
           AND state_version=(p_transition->>'expectedStateVersion')::BIGINT
        RETURNING * INTO transitioned_row;
    GET DIAGNOSTICS changed=ROW_COUNT;
    IF changed<>1 THEN
        RAISE EXCEPTION USING ERRCODE='40001',
            MESSAGE='extension effect operation changed concurrently';
    END IF;
    INSERT INTO public.company_extension_effect_events (
        company_id,operation_id,sequence,state,effect_envelope,receipt_id,created_at
    ) VALUES (
        transition_company_id,(p_transition->>'operationId')::UUID,next_version,
        p_transition->>'state',p_effect_envelope,
        (p_transition->>'receiptId')::UUID,
        (p_transition->>'occurredAt')::TIMESTAMPTZ
    );
    RETURN QUERY SELECT transitioned_row.prepared_at,transitioned_row.committed_at,
                        transitioned_row.terminal_at,transitioned_row.updated_at;
END;
$$;

REVOKE ALL ON FUNCTION public.company_prepare_extension_effect(JSONB,JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_transition_extension_effect(JSONB,JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_extension_effect_authority_valid(
    UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT,JSONB
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_create_extension_effect_policy_challenge(
    JSONB,JSONB,JSONB
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_bind_extension_effect_policy_advice(
    UUID,UUID,JSONB
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_extension_effect_compose_policy_result(
    UUID,UUID,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_issue_extension_effect_policy_authorization(
    UUID,UUID,JSONB,TEXT,JSONB,TEXT,TEXT,UUID,TIMESTAMPTZ
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_consume_extension_effect_policy_authorization(
    UUID,TIMESTAMPTZ
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_consume_extension_effect_policy_challenge(
    UUID,TIMESTAMPTZ
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_consume_extension_effect_human_approval(
    UUID,TIMESTAMPTZ
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_extension_effect_challenge_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_extension_effect_human_approval_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_extension_effect_policy_authorization_guard() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_prepare_extension_effect(JSONB,JSONB)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION public.company_transition_extension_effect(JSONB,JSONB)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION public.company_extension_effect_authority_valid(
    UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT,JSONB
) TO hsm_company_runtime,hsm_company_executor;
GRANT EXECUTE ON FUNCTION public.company_create_extension_effect_policy_challenge(
    JSONB,JSONB,JSONB
) TO hsm_company_executor;
GRANT EXECUTE ON FUNCTION public.company_bind_extension_effect_policy_advice(
    UUID,UUID,JSONB
) TO hsm_company_executor;
GRANT EXECUTE ON FUNCTION public.company_issue_extension_effect_policy_authorization(
    UUID,UUID,JSONB,TEXT,JSONB,TEXT,TEXT,UUID,TIMESTAMPTZ
) TO hsm_company_executor;
-- The consume helpers are internal to company_prepare_extension_effect. The
-- runtime role can invoke that guarded transaction but cannot burn or forge an
-- individual challenge, approval, or authorization timestamp directly.
GRANT EXECUTE ON FUNCTION public.company_extension_canonical_json(JSONB)
    TO hsm_company_executor;

GRANT SELECT,UPDATE ON public.company_webauthn_credentials,
                       public.company_webauthn_ceremonies TO hsm_company_executor;
GRANT SELECT ON public.company_signing_keys TO hsm_company_executor;

ALTER FUNCTION public.company_extension_canonical_json(JSONB)
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_extension_capability_token_guard()
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_extension_effect_policy_guard()
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_extension_effect_policy_event_guard()
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_extension_effect_policy_requires_event()
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_extension_effect_challenge_guard()
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_extension_effect_human_approval_guard()
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_extension_effect_policy_authorization_guard()
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_extension_effect_operation_guard()
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_extension_effect_authority_valid(
    UUID,UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT,JSONB
) OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_create_extension_effect_policy_challenge(
    JSONB,JSONB,JSONB
) OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_bind_extension_effect_policy_advice(
    UUID,UUID,JSONB
) OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_extension_effect_compose_policy_result(
    UUID,UUID,TEXT
) OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_issue_extension_effect_policy_authorization(
    UUID,UUID,JSONB,TEXT,JSONB,TEXT,TEXT,UUID,TIMESTAMPTZ
) OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_consume_extension_effect_policy_authorization(
    UUID,TIMESTAMPTZ
) OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_consume_extension_effect_policy_challenge(
    UUID,TIMESTAMPTZ
) OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_consume_extension_effect_human_approval(
    UUID,TIMESTAMPTZ
) OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_prepare_extension_effect(JSONB,JSONB)
    OWNER TO hsm_company_migration_owner;
ALTER FUNCTION public.company_transition_extension_effect(JSONB,JSONB)
    OWNER TO hsm_company_migration_owner;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
          FROM pg_trigger
         WHERE tgrelid = 'public.company_extension_effect_operations'::regclass
           AND tgname = 'trg_company_extension_effect_operation_guard'
           AND NOT tgisinternal
    ) THEN
        RAISE EXCEPTION 'extension effect policy identity guard is missing';
    END IF;
    IF EXISTS (
        SELECT 1
          FROM pg_catalog.pg_proc procedure
          JOIN pg_catalog.pg_namespace namespace ON namespace.oid=procedure.pronamespace
         WHERE namespace.nspname='public'
           AND procedure.proname IN (
               'company_prepare_extension_effect',
               'company_transition_extension_effect',
               'company_extension_effect_authority_valid',
               'company_create_extension_effect_policy_challenge',
               'company_bind_extension_effect_policy_advice',
               'company_extension_effect_compose_policy_result',
               'company_issue_extension_effect_policy_authorization',
               'company_consume_extension_effect_policy_authorization',
               'company_consume_extension_effect_policy_challenge',
               'company_consume_extension_effect_human_approval'
           )
           AND (NOT procedure.prosecdef
                OR procedure.proowner<>(SELECT oid FROM pg_catalog.pg_roles
                                         WHERE rolname='hsm_company_migration_owner')
                OR NOT ('search_path=pg_catalog, public'=ANY(procedure.proconfig)))
    ) THEN
        RAISE EXCEPTION 'extension effect security definer owner or search_path is unsafe';
    END IF;
END;
$$;
