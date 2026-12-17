-- A verified global platform mutation is prepared and authority-receipted
-- before child work begins. Each child effect is independently atomic with
-- its tenant receipt; terminal state is atomic with the terminal receipt.

CREATE TABLE company_verified_platform_operations (
    id UUID PRIMARY KEY,
    authority_company_id UUID NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    operation_kind TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    authority_binding_hash TEXT NOT NULL,
    authority_actor TEXT NOT NULL,
    authority_context JSONB NOT NULL,
    cutoff_at TIMESTAMPTZ NOT NULL,
    status TEXT NOT NULL DEFAULT 'prepared',
    lease_generation BIGINT NOT NULL DEFAULT 0,
    lease_expires_at TIMESTAMPTZ,
    authority_receipt_id UUID NOT NULL,
    terminal_receipt_id UUID,
    result JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    completed_at TIMESTAMPTZ,
    CONSTRAINT verified_platform_operation_kind_chk
        CHECK(operation_kind IN ('weekly_self_improvement')),
    CONSTRAINT verified_platform_operation_status_chk
        CHECK(status IN ('prepared','executing','completed','failed')),
    CONSTRAINT verified_platform_operation_idempotency_chk
        CHECK(btrim(idempotency_key)<>'' AND char_length(idempotency_key)<=256),
    CONSTRAINT verified_platform_operation_hash_chk
        CHECK(request_hash~'^[0-9a-f]{64}$' AND authority_binding_hash~'^[0-9a-f]{64}$'),
    CONSTRAINT verified_platform_operation_actor_chk CHECK(btrim(authority_actor)<>''),
    CONSTRAINT verified_platform_operation_lease_chk CHECK(
        (status='prepared' AND lease_generation=0 AND lease_expires_at IS NULL)
        OR (status='executing' AND lease_generation>0 AND lease_expires_at IS NOT NULL)
        OR (status IN ('completed','failed') AND lease_generation>0 AND lease_expires_at IS NULL)
    ),
    CONSTRAINT verified_platform_operation_terminal_chk CHECK(
        (status IN ('completed','failed') AND terminal_receipt_id IS NOT NULL AND completed_at IS NOT NULL AND result IS NOT NULL)
        OR (status NOT IN ('completed','failed') AND terminal_receipt_id IS NULL AND completed_at IS NULL AND result IS NULL)
    ),
    CONSTRAINT verified_platform_operation_authority_receipt_fk
        FOREIGN KEY(authority_company_id,authority_receipt_id)
        REFERENCES governance_events(company_id,id),
    CONSTRAINT verified_platform_operation_terminal_receipt_fk
        FOREIGN KEY(authority_company_id,terminal_receipt_id)
        REFERENCES governance_events(company_id,id),
    CONSTRAINT verified_platform_operation_idempotency_uniq
        UNIQUE(operation_kind,idempotency_key)
);

CREATE INDEX verified_platform_operation_claim_idx
    ON company_verified_platform_operations(status,lease_expires_at,created_at);

CREATE OR REPLACE FUNCTION validate_verified_platform_operation_write()
RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='INSERT' THEN
        IF NEW.status<>'prepared' OR NEW.lease_generation<>0 THEN
            RAISE EXCEPTION 'platform operation must be inserted prepared';
        END IF;
        IF NOT EXISTS(
            SELECT 1 FROM public.governance_events receipt
             WHERE receipt.company_id=NEW.authority_company_id
               AND receipt.id=NEW.authority_receipt_id
               AND receipt.action='global_weekly_nudge_prepared'
               AND receipt.subject_type='verified_platform_operation'
               AND receipt.subject_id=NEW.id::text
               AND receipt.origin='system'
               AND receipt.payload->>'operation_id'=NEW.id::text
               AND receipt.payload->>'request_hash'=NEW.request_hash
               AND receipt.payload->>'authority_binding_hash'=NEW.authority_binding_hash
               AND receipt.actor=NEW.authority_actor
               AND receipt.payload->'governance'=NEW.authority_context
               AND receipt.payload->'governance'->>'auth_mode'='platform_principal_token'
               AND receipt.payload->'governance'->'identity'->>'verified'='true'
        ) THEN
            RAISE EXCEPTION 'platform operation requires matching verified authority receipt';
        END IF;
        RETURN NEW;
    END IF;
    IF ROW(NEW.id,NEW.authority_company_id,NEW.operation_kind,NEW.idempotency_key,
           NEW.request_hash,NEW.authority_binding_hash,NEW.authority_actor,
           NEW.authority_context,NEW.cutoff_at,NEW.authority_receipt_id,NEW.created_at)
       IS DISTINCT FROM
       ROW(OLD.id,OLD.authority_company_id,OLD.operation_kind,OLD.idempotency_key,
           OLD.request_hash,OLD.authority_binding_hash,OLD.authority_actor,
           OLD.authority_context,OLD.cutoff_at,OLD.authority_receipt_id,OLD.created_at) THEN
        RAISE EXCEPTION 'platform operation immutable identity cannot change';
    END IF;
    IF OLD.status='prepared' THEN
        IF NEW.status<>'executing' OR NEW.lease_generation<>1 OR NEW.lease_expires_at IS NULL THEN
            RAISE EXCEPTION 'prepared platform operation may only enter generation 1 execution';
        END IF;
    ELSIF OLD.status='executing' AND NEW.status='executing' THEN
        IF OLD.lease_expires_at>clock_timestamp()
           OR NEW.lease_generation<>OLD.lease_generation+1
           OR NEW.lease_expires_at IS NULL THEN
            RAISE EXCEPTION 'platform operation reclaim requires an expired lease and next generation';
        END IF;
    ELSIF OLD.status='executing' AND NEW.status IN ('completed','failed') THEN
        IF NEW.lease_generation<>OLD.lease_generation OR OLD.lease_expires_at<=clock_timestamp() THEN
            RAISE EXCEPTION 'terminal platform operation update requires the live generation';
        END IF;
    ELSE
        RAISE EXCEPTION 'invalid or terminal platform operation transition % -> %',OLD.status,NEW.status;
    END IF;
    IF NOT EXISTS(
        SELECT 1 FROM public.governance_events receipt
         WHERE receipt.company_id=NEW.authority_company_id
           AND receipt.id=NEW.authority_receipt_id
           AND receipt.action='global_weekly_nudge_prepared'
           AND receipt.subject_type='verified_platform_operation'
           AND receipt.subject_id=NEW.id::text
           AND receipt.origin='system'
           AND receipt.payload->>'operation_id'=NEW.id::text
           AND receipt.payload->>'request_hash'=NEW.request_hash
           AND receipt.payload->>'authority_binding_hash'=NEW.authority_binding_hash
           AND receipt.actor=NEW.authority_actor
           AND receipt.payload->'governance'=NEW.authority_context
           AND receipt.payload->'governance'->>'auth_mode'='platform_principal_token'
           AND receipt.payload->'governance'->'identity'->>'verified'='true'
    ) THEN
        RAISE EXCEPTION 'platform operation update requires its original verified authority receipt';
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER verified_platform_operation_write_trg
BEFORE INSERT OR UPDATE ON company_verified_platform_operations
FOR EACH ROW EXECUTE FUNCTION validate_verified_platform_operation_write();

CREATE TABLE company_verified_platform_operation_effects (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    operation_id UUID NOT NULL REFERENCES company_verified_platform_operations(id) ON DELETE RESTRICT,
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    lease_generation BIGINT NOT NULL CHECK(lease_generation>0),
    effect_kind TEXT NOT NULL CHECK(effect_kind IN ('weekly_nudge','canary_rollback')),
    effect_key TEXT NOT NULL CHECK(btrim(effect_key)<>'' AND char_length(effect_key)<=512),
    subject_type TEXT NOT NULL CHECK(btrim(subject_type)<>''),
    subject_id TEXT NOT NULL CHECK(btrim(subject_id)<>''),
    receipt_id UUID NOT NULL,
    detail JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT verified_platform_operation_effect_receipt_fk
        FOREIGN KEY(company_id,receipt_id) REFERENCES governance_events(company_id,id),
    CONSTRAINT verified_platform_operation_effect_receipt_uniq UNIQUE(receipt_id),
    CONSTRAINT verified_platform_operation_effect_uniq UNIQUE(operation_id,effect_kind,effect_key)
);

CREATE OR REPLACE FUNCTION verified_platform_operation_effects_append_only()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'verified platform operation effects are append-only';
END $$;

CREATE TRIGGER verified_platform_operation_effects_append_only_trg
BEFORE UPDATE OR DELETE ON company_verified_platform_operation_effects
FOR EACH ROW EXECUTE FUNCTION verified_platform_operation_effects_append_only();

CREATE OR REPLACE FUNCTION validate_verified_platform_operation_effect_insert()
RETURNS trigger LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,public AS $$
BEGIN
    PERFORM 1 FROM public.company_verified_platform_operations operation
         WHERE operation.id=NEW.operation_id
           AND operation.status='executing'
           AND operation.lease_generation=NEW.lease_generation
           AND operation.lease_expires_at>clock_timestamp()
         FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'platform effect requires the live operation generation';
    END IF;
    IF NOT EXISTS(
        SELECT 1
          FROM public.governance_events receipt
          JOIN public.company_verified_platform_operations operation
            ON operation.id=NEW.operation_id
         WHERE receipt.company_id=NEW.company_id AND receipt.id=NEW.receipt_id
           AND receipt.origin='system'
           AND receipt.actor=operation.authority_actor
           AND receipt.payload->'governance'=operation.authority_context
           AND receipt.subject_type=NEW.subject_type
           AND receipt.subject_id=NEW.subject_id
           AND receipt.action=CASE NEW.effect_kind
                 WHEN 'weekly_nudge' THEN 'self_improvement_weekly_nudge'
                 WHEN 'canary_rollback' THEN 'self_improvement_canary_rollback'
               END
           AND receipt.payload->>'operation_id'=NEW.operation_id::text
           AND (receipt.payload->>'lease_generation')::bigint=NEW.lease_generation
           AND receipt.payload->>'effect_kind'=NEW.effect_kind
           AND receipt.payload->>'effect_key'=NEW.effect_key
           AND receipt.payload->>'subject_type'=NEW.subject_type
           AND receipt.payload->>'subject_id'=NEW.subject_id
           AND receipt.payload-'governance'=NEW.detail
           AND CASE NEW.effect_kind
                 WHEN 'weekly_nudge' THEN EXISTS(
                     SELECT 1 FROM public.self_improvement_nudges n
                      WHERE n.id::text=NEW.subject_id AND n.company_id=NEW.company_id
                        AND n.summary=NEW.detail
                 )
                 WHEN 'canary_rollback' THEN EXISTS(
                     SELECT 1 FROM public.si_patch_versions p
                      WHERE p.id::text=NEW.subject_id AND p.company_id=NEW.company_id
                        AND p.promotion_state='rolled_back'
                        AND p.rolled_back_at IS NOT NULL
                 )
               END
    ) THEN
        RAISE EXCEPTION 'platform effect requires matching tenant receipt';
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER verified_platform_operation_effect_insert_trg
BEFORE INSERT ON company_verified_platform_operation_effects
FOR EACH ROW EXECUTE FUNCTION validate_verified_platform_operation_effect_insert();

CREATE OR REPLACE FUNCTION validate_verified_platform_operation_terminal_receipt()
RETURNS trigger LANGUAGE plpgsql STABLE SET search_path=pg_catalog,public AS $$
DECLARE expected_action TEXT;
BEGIN
    IF NEW.status NOT IN ('completed','failed') THEN RETURN NEW; END IF;
    expected_action := CASE NEW.status
        WHEN 'completed' THEN 'global_weekly_nudge_completed'
        ELSE 'global_weekly_nudge_failed'
    END;
    IF NOT EXISTS(
        SELECT 1 FROM public.governance_events receipt
         WHERE receipt.company_id=NEW.authority_company_id
           AND receipt.id=NEW.terminal_receipt_id
           AND receipt.action=expected_action
           AND receipt.origin='system'
           AND receipt.actor=NEW.authority_actor
           AND receipt.subject_type='verified_platform_operation'
           AND receipt.subject_id=NEW.id::text
           AND receipt.payload->>'operation_id'=NEW.id::text
           AND receipt.payload->'governance'=NEW.authority_context
           AND (receipt.payload->>'lease_generation')::bigint=NEW.lease_generation
           AND receipt.payload-'governance'=NEW.result
           AND (receipt.payload->>'effects')::bigint=(
               SELECT count(*) FROM public.company_verified_platform_operation_effects effect
                WHERE effect.operation_id=NEW.id
           )
    ) THEN
        RAISE EXCEPTION 'terminal platform operation requires its atomic matching receipt'
            USING ERRCODE='check_violation';
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER verified_platform_operation_terminal_receipt_trg
BEFORE INSERT OR UPDATE OF status,terminal_receipt_id
ON company_verified_platform_operations
FOR EACH ROW EXECUTE FUNCTION validate_verified_platform_operation_terminal_receipt();

CREATE OR REPLACE FUNCTION claim_verified_platform_operation(
    requested_operation_id UUID,
    requested_lease_seconds DOUBLE PRECISION
) RETURNS TABLE(lease_generation BIGINT,cutoff_at TIMESTAMPTZ)
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF requested_lease_seconds<=0 OR requested_lease_seconds>3600 THEN
        RAISE EXCEPTION 'platform operation lease must be in (0,3600] seconds';
    END IF;
    RETURN QUERY
    UPDATE public.company_verified_platform_operations operation
       SET status='executing',lease_generation=operation.lease_generation+1,
           lease_expires_at=clock_timestamp()+make_interval(secs=>requested_lease_seconds),
           updated_at=clock_timestamp()
     WHERE operation.id=requested_operation_id
       AND (operation.status='prepared'
            OR (operation.status='executing' AND operation.lease_expires_at<=clock_timestamp()))
    RETURNING operation.lease_generation,operation.cutoff_at;
END $$;

CREATE OR REPLACE FUNCTION complete_verified_platform_operation(
    requested_operation_id UUID,
    requested_lease_generation BIGINT
) RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE
    operation public.company_verified_platform_operations%ROWTYPE;
    effect_count BIGINT;
    terminal_result JSONB;
    receipt_id UUID;
BEGIN
    SELECT * INTO operation
      FROM public.company_verified_platform_operations candidate
     WHERE candidate.id=requested_operation_id
       AND candidate.status='executing'
       AND candidate.lease_generation=requested_lease_generation
       AND candidate.lease_expires_at>clock_timestamp()
     FOR UPDATE;
    IF NOT FOUND THEN RETURN FALSE; END IF;

    SELECT count(*) INTO effect_count
      FROM public.company_verified_platform_operation_effects effect
     WHERE effect.operation_id=operation.id;
    terminal_result := jsonb_build_object(
        'operation_id',operation.id,
        'lease_generation',operation.lease_generation,
        'effects',effect_count,
        'status','completed'
    );
    INSERT INTO public.governance_events
        (company_id,actor,action,subject_type,subject_id,payload,origin)
    VALUES(
        operation.authority_company_id,
        operation.authority_actor,
        'global_weekly_nudge_completed',
        'verified_platform_operation',
        operation.id::text,
        terminal_result || jsonb_build_object('governance',operation.authority_context),
        'system'
    ) RETURNING id INTO receipt_id;
    UPDATE public.company_verified_platform_operations candidate
       SET status='completed',terminal_receipt_id=receipt_id,
           completed_at=clock_timestamp(),lease_expires_at=NULL,
           updated_at=clock_timestamp(),result=terminal_result
     WHERE candidate.id=operation.id;
    RETURN TRUE;
END $$;

REVOKE ALL ON company_verified_platform_operations,company_verified_platform_operation_effects FROM PUBLIC;
REVOKE ALL ON FUNCTION claim_verified_platform_operation(UUID,DOUBLE PRECISION) FROM PUBLIC;
REVOKE ALL ON FUNCTION complete_verified_platform_operation(UUID,BIGINT) FROM PUBLIC;
GRANT SELECT,INSERT ON company_verified_platform_operations TO hsm_company_runtime;
GRANT SELECT,INSERT ON company_verified_platform_operation_effects TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION claim_verified_platform_operation(UUID,DOUBLE PRECISION) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION complete_verified_platform_operation(UUID,BIGINT) TO hsm_company_runtime;
GRANT ALL ON company_verified_platform_operations,company_verified_platform_operation_effects TO hsm_admin;
GRANT EXECUTE ON FUNCTION claim_verified_platform_operation(UUID,DOUBLE PRECISION) TO hsm_admin;
GRANT EXECUTE ON FUNCTION complete_verified_platform_operation(UUID,BIGINT) TO hsm_admin;
