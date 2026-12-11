-- Human-attested, idempotent review delivery with exact tenant lineage.

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_agents_company_id_id
    ON company_agents(company_id,id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_principal_tokens_review_identity
    ON company_principal_tokens(company_id,id,principal_id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_role_bindings_company_id_id
    ON company_role_bindings(company_id,id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_user_identities_company_id_id
    ON user_identities(company_id,id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_connectors_company_id_id
    ON company_connectors(company_id,id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_connectors_review_provider
    ON company_connectors(company_id,id,provider_key);
CREATE UNIQUE INDEX IF NOT EXISTS uq_connector_accounts_company_id_provider
    ON connector_accounts(company_id,id,provider);
CREATE UNIQUE INDEX IF NOT EXISTS uq_review_maps_delivery_binding
    ON company_review_maps(company_id,id,task_id,run_id,review_artifact_id,patch_digest,map_digest);
CREATE UNIQUE INDEX IF NOT EXISTS uq_review_outcomes_delivery_binding
    ON company_review_finding_outcomes(company_id,id,task_id,run_id,review_artifact_id,annotation_id);

-- Provisioned outside hsm_company_runtime. This is an attestation that the
-- exact live principal token is controlled by a user identity holding an exact
-- user RBAC binding; an owner-role workforce agent alone cannot mint it.
CREATE TABLE company_review_human_authorities (
    company_id UUID NOT NULL,
    principal_token_id UUID NOT NULL,
    company_agent_id UUID NOT NULL,
    principal_name TEXT NOT NULL CHECK(length(principal_name) BETWEEN 1 AND 256),
    principal_role TEXT NOT NULL CHECK(principal_role IN ('owner','admin')),
    token_hash TEXT NOT NULL CHECK(token_hash ~ '^[0-9a-f]{64}$'),
    token_expires_at TIMESTAMPTZ,
    user_identity_id UUID NOT NULL,
    role_binding_id UUID NOT NULL,
    user_role_key TEXT NOT NULL CHECK(user_role_key IN ('owner','admin')),
    attested_by TEXT NOT NULL CHECK(length(attested_by) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY(company_id,principal_token_id),
    CONSTRAINT review_human_token_fk FOREIGN KEY(company_id,principal_token_id,company_agent_id)
        REFERENCES company_principal_tokens(company_id,id,principal_id) ON DELETE RESTRICT,
    CONSTRAINT review_human_agent_fk FOREIGN KEY(company_id,company_agent_id)
        REFERENCES company_agents(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT review_human_user_fk FOREIGN KEY(company_id,user_identity_id)
        REFERENCES user_identities(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT review_human_role_binding_fk FOREIGN KEY(company_id,role_binding_id)
        REFERENCES company_role_bindings(company_id,id) ON DELETE RESTRICT
);

-- Authority snapshots remain immutable evidence, while revocation is a
-- separate append-only fact. Canonical identity/RBAC changes and an explicit
-- review-ledger-owner action can each seal one irreversible revocation.
CREATE TABLE company_review_human_authority_revocations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    principal_token_id UUID NOT NULL,
    reason TEXT NOT NULL CHECK(octet_length(reason) BETWEEN 1 AND 4096),
    revoked_by TEXT NOT NULL CHECK(length(revoked_by) BETWEEN 1 AND 256),
    evidence JSONB NOT NULL CHECK(
        jsonb_typeof(evidence)='object' AND octet_length(evidence::text)<=16384),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT review_human_revocation_authority_fk
        FOREIGN KEY(company_id,principal_token_id)
        REFERENCES company_review_human_authorities(company_id,principal_token_id)
        ON DELETE RESTRICT,
    UNIQUE(company_id,principal_token_id)
);

CREATE OR REPLACE FUNCTION company_review_live_human_owner_admin(
    p_company_id UUID, p_principal_token_id UUID, p_actor TEXT)
RETURNS BOOLEAN LANGUAGE sql VOLATILE AS $$
    SELECT EXISTS(
        SELECT 1
          FROM company_review_human_authorities human
          JOIN company_principal_tokens token
            ON token.company_id=human.company_id
           AND token.id=human.principal_token_id
           AND token.principal_id=human.company_agent_id
          JOIN company_agents agent
            ON agent.company_id=human.company_id
           AND agent.id=human.company_agent_id
          JOIN user_identities user_identity
            ON user_identity.company_id=human.company_id
           AND user_identity.id=human.user_identity_id
          JOIN company_role_bindings binding
            ON binding.company_id=human.company_id
           AND binding.id=human.role_binding_id
          JOIN company_roles role
            ON role.company_id=human.company_id
           AND role.id=binding.role_id
         WHERE human.company_id=p_company_id
           AND human.principal_token_id=p_principal_token_id
           AND human.principal_name=p_actor
           AND human.principal_role IN ('owner','admin')
           AND human.user_role_key IN ('owner','admin')
           AND token.principal_kind='company_agent'
           AND token.principal=human.principal_name
           AND token.token_hash=human.token_hash
           AND token.status='active'
           AND token.expires_at IS NOT DISTINCT FROM human.token_expires_at
           AND agent.name=human.principal_name
           AND lower(agent.role)=human.principal_role
           AND agent.status='active'
           AND binding.principal_type='user'
           AND binding.principal_ref=user_identity.internal_user_id::text
           AND lower(role.role_key)=human.user_role_key
           AND (human.token_expires_at IS NULL OR human.token_expires_at>clock_timestamp())
           AND NOT EXISTS(
               SELECT 1 FROM company_review_human_authority_revocations revoked
                WHERE revoked.company_id=human.company_id
                  AND revoked.principal_token_id=human.principal_token_id)
    )
$$;
ALTER FUNCTION company_review_live_human_owner_admin(UUID,UUID,TEXT)
    SECURITY DEFINER SET search_path=pg_catalog,public;
REVOKE ALL ON FUNCTION company_review_live_human_owner_admin(UUID,UUID,TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_review_live_human_owner_admin(UUID,UUID,TEXT)
    TO hsm_company_runtime;

ALTER TABLE company_review_policy_version_events
    ADD COLUMN IF NOT EXISTS decided_principal_token_id UUID;
ALTER TABLE company_review_policy_version_events
    ADD CONSTRAINT review_policy_event_human_fk
    FOREIGN KEY(company_id,decided_principal_token_id)
    REFERENCES company_review_human_authorities(company_id,principal_token_id)
    ON DELETE RESTRICT;

CREATE OR REPLACE FUNCTION company_review_policy_event_human_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.decided_principal_token_id IS NULL OR NOT company_review_live_human_owner_admin(
        NEW.company_id,NEW.decided_principal_token_id,NEW.decided_by) THEN
        RAISE EXCEPTION 'review policy event requires a live human-attested owner/admin token';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER trg_review_policy_event_human
    BEFORE INSERT ON company_review_policy_version_events
    FOR EACH ROW EXECUTE FUNCTION company_review_policy_event_human_guard();

CREATE TABLE company_review_delivery_batches (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    review_artifact_id UUID NOT NULL,
    review_map_id UUID NOT NULL,
    patch_digest TEXT NOT NULL CHECK(patch_digest ~ '^[0-9a-f]{64}$'),
    map_digest TEXT NOT NULL CHECK(map_digest ~ '^[0-9a-f]{64}$'),
    payload_digest TEXT NOT NULL CHECK(payload_digest ~ '^[0-9a-f]{64}$'),
    summary TEXT NOT NULL CHECK(octet_length(summary) BETWEEN 1 AND 8192),
    findings JSONB NOT NULL CHECK(jsonb_typeof(findings)='array' AND jsonb_array_length(findings) BETWEEN 1 AND 100),
    destination JSONB NOT NULL CHECK(jsonb_typeof(destination)='object' AND octet_length(destination::text)<=4096),
    connector JSONB NOT NULL CHECK(
        jsonb_typeof(connector)='object'
        AND connector ?& ARRAY['connector_id','account_id','provider','config_digest']
        AND connector - 'connector_id' - 'account_id' - 'provider' - 'config_digest' = '{}'::jsonb
    ),
    connector_id UUID GENERATED ALWAYS AS ((connector->>'connector_id')::uuid) STORED NOT NULL,
    account_id UUID GENERATED ALWAYS AS ((connector->>'account_id')::uuid) STORED NOT NULL,
    provider TEXT GENERATED ALWAYS AS (connector->>'provider') STORED NOT NULL,
    connector_config_digest TEXT GENERATED ALWAYS AS (connector->>'config_digest') STORED NOT NULL,
    created_by TEXT NOT NULL CHECK(length(created_by) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK(length(provider) BETWEEN 1 AND 128 AND connector_config_digest ~ '^[0-9a-f]{64}$'),
    CONSTRAINT review_delivery_map_fk FOREIGN KEY(
        company_id,review_map_id,task_id,run_id,review_artifact_id,patch_digest,map_digest)
        REFERENCES company_review_maps(
        company_id,id,task_id,run_id,review_artifact_id,patch_digest,map_digest) ON DELETE RESTRICT,
    CONSTRAINT review_delivery_connector_fk FOREIGN KEY(company_id,connector_id,provider)
        REFERENCES company_connectors(company_id,id,provider_key) ON DELETE RESTRICT,
    CONSTRAINT review_delivery_account_fk FOREIGN KEY(company_id,account_id,provider)
        REFERENCES connector_accounts(company_id,id,provider) ON DELETE RESTRICT,
    UNIQUE(company_id,id),
    UNIQUE(company_id,id,payload_digest),
    UNIQUE(company_id,id,connector_id,account_id,provider,connector_config_digest),
    UNIQUE(company_id,review_artifact_id,payload_digest)
);

CREATE TABLE company_review_delivery_approvals (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    delivery_batch_id UUID NOT NULL,
    approval_key UUID NOT NULL,
    payload_digest TEXT NOT NULL CHECK(payload_digest ~ '^[0-9a-f]{64}$'),
    approved_principal_token_id UUID NOT NULL,
    reason TEXT NOT NULL CHECK(octet_length(reason) BETWEEN 1 AND 4096),
    approved_by TEXT NOT NULL CHECK(length(approved_by) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT review_delivery_approval_batch_fk FOREIGN KEY(company_id,delivery_batch_id,payload_digest)
        REFERENCES company_review_delivery_batches(company_id,id,payload_digest) ON DELETE RESTRICT,
    CONSTRAINT review_delivery_approval_human_fk FOREIGN KEY(company_id,approved_principal_token_id)
        REFERENCES company_review_human_authorities(company_id,principal_token_id) ON DELETE RESTRICT,
    UNIQUE(company_id,delivery_batch_id),
    UNIQUE(company_id,approval_key)
);

CREATE TABLE company_review_delivery_batch_findings (
    company_id UUID NOT NULL,
    delivery_batch_id UUID NOT NULL,
    finding_outcome_id UUID NOT NULL,
    annotation_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    review_artifact_id UUID NOT NULL,
    hunk_id TEXT NOT NULL CHECK(length(hunk_id) BETWEEN 1 AND 128),
    path TEXT NOT NULL,
    side TEXT NOT NULL CHECK(side IN ('old','new')),
    start_line INTEGER NOT NULL CHECK(start_line>0),
    end_line INTEGER NOT NULL CHECK(end_line>=start_line),
    summary TEXT NOT NULL CHECK(octet_length(summary) BETWEEN 1 AND 4096),
    PRIMARY KEY(company_id,delivery_batch_id,finding_outcome_id),
    CONSTRAINT review_batch_finding_batch_fk FOREIGN KEY(company_id,delivery_batch_id)
        REFERENCES company_review_delivery_batches(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT review_batch_finding_outcome_fk FOREIGN KEY(
        company_id,finding_outcome_id,task_id,run_id,review_artifact_id,annotation_id)
        REFERENCES company_review_finding_outcomes(
        company_id,id,task_id,run_id,review_artifact_id,annotation_id) ON DELETE RESTRICT
);

CREATE OR REPLACE FUNCTION company_review_delivery_batch_finding_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE v_matches INTEGER;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'delivery batch finding lineage is append-only';
    END IF;
    SELECT count(*) INTO v_matches
      FROM company_review_delivery_batches batch,
           jsonb_array_elements(batch.findings) finding
     WHERE batch.company_id=NEW.company_id AND batch.id=NEW.delivery_batch_id
       AND batch.task_id=NEW.task_id AND batch.run_id=NEW.run_id
       AND batch.review_artifact_id=NEW.review_artifact_id
       AND finding->>'finding_outcome_id'=NEW.finding_outcome_id::text
       AND finding->>'annotation_id'=NEW.annotation_id::text
       AND finding->>'hunk_id'=NEW.hunk_id
       AND finding->>'path'=NEW.path AND finding->>'side'=NEW.side
       AND (finding->>'start_line')::integer=NEW.start_line
       AND (finding->>'end_line')::integer=NEW.end_line
       AND finding->>'summary'=NEW.summary;
    IF v_matches <> 1 THEN
        RAISE EXCEPTION 'delivery batch finding is not an exact immutable JSON member';
    END IF;
    IF NEW.side <> 'new' OR NOT EXISTS(
        SELECT 1
          FROM company_review_finding_outcomes outcome
          JOIN company_os_review_annotations annotation
            ON annotation.company_id=outcome.company_id
           AND annotation.id=outcome.annotation_id
           AND annotation.task_id=outcome.task_id
           AND annotation.run_id=outcome.run_id
           AND annotation.review_artifact_id=outcome.review_artifact_id
         WHERE outcome.company_id=NEW.company_id AND outcome.id=NEW.finding_outcome_id
           AND outcome.annotation_id=NEW.annotation_id
           AND outcome.task_id=NEW.task_id AND outcome.run_id=NEW.run_id
           AND outcome.review_artifact_id=NEW.review_artifact_id
           AND annotation.path=NEW.path
           AND annotation.start_line=NEW.start_line AND annotation.end_line=NEW.end_line
           AND annotation.body=NEW.summary
    ) THEN
        RAISE EXCEPTION 'delivery batch finding does not exactly match its persisted annotation';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER trg_review_delivery_batch_finding_guard
    BEFORE INSERT OR UPDATE OR DELETE ON company_review_delivery_batch_findings
    FOR EACH ROW EXECUTE FUNCTION company_review_delivery_batch_finding_guard();

CREATE OR REPLACE FUNCTION company_review_delivery_batch_complete(p_company_id UUID,p_batch_id UUID)
RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
    SELECT EXISTS(
        SELECT 1 FROM company_review_delivery_batches batch
         WHERE batch.company_id=p_company_id AND batch.id=p_batch_id
           AND jsonb_array_length(batch.findings)=(
               SELECT count(*) FROM company_review_delivery_batch_findings normalized
                WHERE normalized.company_id=batch.company_id
                  AND normalized.delivery_batch_id=batch.id)
           AND NOT EXISTS(
               SELECT 1 FROM jsonb_array_elements(batch.findings) finding
                WHERE NOT EXISTS(
                    SELECT 1 FROM company_review_delivery_batch_findings normalized
                     WHERE normalized.company_id=batch.company_id
                       AND normalized.delivery_batch_id=batch.id
                       AND normalized.finding_outcome_id=(finding->>'finding_outcome_id')::uuid
                       AND normalized.annotation_id=(finding->>'annotation_id')::uuid
                       AND normalized.hunk_id=finding->>'hunk_id'
                       AND normalized.path=finding->>'path' AND normalized.side=finding->>'side'
                       AND normalized.start_line=(finding->>'start_line')::integer
                       AND normalized.end_line=(finding->>'end_line')::integer
                       AND normalized.summary=finding->>'summary'))
    )
$$;
REVOKE ALL ON FUNCTION company_review_delivery_batch_complete(UUID,UUID) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_review_delivery_batch_complete(UUID,UUID)
    TO hsm_company_runtime;

CREATE OR REPLACE FUNCTION company_review_delivery_approval_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF NOT company_review_live_human_owner_admin(
        NEW.company_id,NEW.approved_principal_token_id,NEW.approved_by) THEN
        RAISE EXCEPTION 'review delivery approval requires a live human-attested owner/admin token';
    END IF;
    IF NOT company_review_delivery_batch_complete(NEW.company_id,NEW.delivery_batch_id) THEN
        RAISE EXCEPTION 'review delivery approval requires complete exact normalized findings';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER trg_review_delivery_approval_guard
    BEFORE INSERT ON company_review_delivery_approvals
    FOR EACH ROW EXECUTE FUNCTION company_review_delivery_approval_guard();

CREATE TABLE company_review_delivery_attempts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    delivery_batch_id UUID NOT NULL,
    attempt_key UUID NOT NULL,
    connector_idempotency_key TEXT NOT NULL CHECK(length(connector_idempotency_key) BETWEEN 1 AND 256),
    connector_id UUID NOT NULL,
    account_id UUID NOT NULL,
    provider TEXT NOT NULL CHECK(length(provider) BETWEEN 1 AND 128),
    connector_config_digest TEXT NOT NULL CHECK(connector_config_digest ~ '^[0-9a-f]{64}$'),
    status TEXT NOT NULL CHECK(status IN ('started','delivered','failed','unknown')),
    error TEXT CHECK(error IS NULL OR octet_length(error)<=4096),
    lease_generation BIGINT NOT NULL DEFAULT 1 CHECK(lease_generation>0),
    lease_expires_at TIMESTAMPTZ NOT NULL,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at TIMESTAMPTZ,
    CHECK(lease_expires_at>started_at AND lease_expires_at<=started_at+interval '5 minutes'),
    CONSTRAINT review_delivery_attempt_batch_fk FOREIGN KEY(
        company_id,delivery_batch_id,connector_id,account_id,provider,connector_config_digest)
        REFERENCES company_review_delivery_batches(
        company_id,id,connector_id,account_id,provider,connector_config_digest) ON DELETE RESTRICT,
    UNIQUE(company_id,id),
    UNIQUE(company_id,id,delivery_batch_id,connector_id,account_id,provider,connector_config_digest,connector_idempotency_key,lease_generation),
    UNIQUE(company_id,attempt_key),
    UNIQUE(company_id,delivery_batch_id,connector_idempotency_key)
);

CREATE OR REPLACE FUNCTION company_review_delivery_attempt_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='INSERT' THEN
        IF NOT company_review_delivery_batch_complete(NEW.company_id,NEW.delivery_batch_id)
           OR NOT EXISTS(SELECT 1 FROM company_review_delivery_approvals approval
                          WHERE approval.company_id=NEW.company_id
                            AND approval.delivery_batch_id=NEW.delivery_batch_id)
           OR NEW.status<>'started' OR NEW.lease_generation<>1 OR NEW.completed_at IS NOT NULL THEN
            RAISE EXCEPTION 'delivery attempt requires approved complete normalized findings';
        END IF;
        RETURN NEW;
    END IF;
    IF OLD.status='delivered' AND NEW.status<>'delivered' THEN
        RAISE EXCEPTION 'delivered review attempt cannot regress';
    END IF;
    IF OLD.status='delivered' AND NEW IS DISTINCT FROM OLD THEN
        RAISE EXCEPTION 'delivered review attempt is terminal';
    END IF;
    IF OLD.status IN ('failed','unknown')
       AND NEW.lease_generation=OLD.lease_generation AND NEW IS DISTINCT FROM OLD THEN
        RAISE EXCEPTION 'settled review attempt requires a fenced reclaim';
    END IF;
    IF NEW.lease_generation<>OLD.lease_generation THEN
        IF NEW.lease_generation<>OLD.lease_generation+1 OR NEW.status<>'started'
           OR NOT (OLD.status IN ('failed','unknown')
                   OR (OLD.status='started' AND OLD.lease_expires_at<clock_timestamp())) THEN
            RAISE EXCEPTION 'delivery attempt lease takeover is not valid or fenced';
        END IF;
    ELSIF OLD.status IN ('failed','unknown') AND NEW.status='started' THEN
        RAISE EXCEPTION 'delivery attempt reclaim must advance its lease generation';
    ELSIF NEW.lease_expires_at IS DISTINCT FROM OLD.lease_expires_at
       OR NEW.attempt_key IS DISTINCT FROM OLD.attempt_key
       OR NEW.connector_id IS DISTINCT FROM OLD.connector_id
       OR NEW.account_id IS DISTINCT FROM OLD.account_id
       OR NEW.provider IS DISTINCT FROM OLD.provider
       OR NEW.connector_config_digest IS DISTINCT FROM OLD.connector_config_digest
       OR NEW.connector_idempotency_key IS DISTINCT FROM OLD.connector_idempotency_key
       OR NEW.started_at IS DISTINCT FROM OLD.started_at THEN
        RAISE EXCEPTION 'delivery attempt lease identity cannot change without takeover';
    END IF;
    IF NEW.status='delivered' AND (OLD.lease_expires_at<=clock_timestamp() OR NOT EXISTS(
        SELECT 1 FROM company_review_delivery_receipts receipt
         WHERE receipt.company_id=NEW.company_id
           AND receipt.delivery_attempt_id=NEW.id
           AND receipt.delivery_attempt_generation=NEW.lease_generation)) THEN
        RAISE EXCEPTION 'delivered review attempt requires its fenced receipt';
    END IF;
    IF (NEW.status='started' AND NEW.completed_at IS NOT NULL)
       OR (NEW.status IN ('delivered','failed','unknown') AND NEW.completed_at IS NULL) THEN
        RAISE EXCEPTION 'delivery attempt terminal timestamp is inconsistent';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER trg_review_delivery_attempt_guard
    BEFORE INSERT OR UPDATE ON company_review_delivery_attempts
    FOR EACH ROW EXECUTE FUNCTION company_review_delivery_attempt_guard();

CREATE TABLE company_review_delivery_receipts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    delivery_batch_id UUID NOT NULL,
    delivery_attempt_id UUID NOT NULL,
    delivery_attempt_generation BIGINT NOT NULL,
    connector_idempotency_key TEXT NOT NULL,
    connector_id UUID NOT NULL,
    account_id UUID NOT NULL,
    connector_config_digest TEXT NOT NULL CHECK(connector_config_digest ~ '^[0-9a-f]{64}$'),
    provider TEXT NOT NULL CHECK(length(provider) BETWEEN 1 AND 128),
    remote_id TEXT NOT NULL CHECK(length(remote_id) BETWEEN 1 AND 512),
    acknowledged BOOLEAN NOT NULL,
    resolved BOOLEAN NOT NULL,
    receipt JSONB NOT NULL CHECK(jsonb_typeof(receipt)='object' AND octet_length(receipt::text)<=16384),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT review_delivery_receipt_attempt_fk FOREIGN KEY(
        company_id,delivery_attempt_id,delivery_batch_id,connector_id,account_id,provider,
        connector_config_digest,connector_idempotency_key,delivery_attempt_generation)
        REFERENCES company_review_delivery_attempts(
        company_id,id,delivery_batch_id,connector_id,account_id,provider,
        connector_config_digest,connector_idempotency_key,lease_generation) ON DELETE RESTRICT,
    UNIQUE(company_id,delivery_batch_id),
    UNIQUE(company_id,delivery_batch_id,connector_id,account_id,provider,connector_config_digest,remote_id),
    UNIQUE(company_id,provider,remote_id)
);

CREATE OR REPLACE FUNCTION company_review_delivery_receipt_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF NOT company_review_delivery_batch_complete(NEW.company_id,NEW.delivery_batch_id)
       OR NOT EXISTS(
           SELECT 1 FROM company_review_delivery_attempts attempt
            WHERE attempt.company_id=NEW.company_id AND attempt.id=NEW.delivery_attempt_id
              AND attempt.delivery_batch_id=NEW.delivery_batch_id
              AND attempt.lease_generation=NEW.delivery_attempt_generation
              AND attempt.status='started' AND attempt.lease_expires_at>clock_timestamp()) THEN
        RAISE EXCEPTION 'delivery receipt requires the live fenced attempt and complete findings';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER trg_review_delivery_receipt_guard
    BEFORE INSERT ON company_review_delivery_receipts
    FOR EACH ROW EXECUTE FUNCTION company_review_delivery_receipt_guard();

CREATE TABLE company_review_delivery_sync_claims (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    delivery_batch_id UUID NOT NULL,
    connector_id UUID NOT NULL,
    account_id UUID NOT NULL,
    provider TEXT NOT NULL,
    connector_config_digest TEXT NOT NULL,
    remote_id TEXT NOT NULL,
    claimed_by TEXT NOT NULL CHECK(length(claimed_by) BETWEEN 1 AND 256),
    status TEXT NOT NULL CHECK(status IN ('claimed','completed','unknown')),
    error TEXT CHECK(error IS NULL OR octet_length(error)<=4096),
    fence_generation BIGINT NOT NULL DEFAULT 1 CHECK(fence_generation>0),
    lease_expires_at TIMESTAMPTZ NOT NULL DEFAULT now()+interval '5 minutes',
    claimed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at TIMESTAMPTZ,
    CHECK(lease_expires_at>claimed_at AND lease_expires_at<=claimed_at+interval '5 minutes'),
    CONSTRAINT review_sync_claim_receipt_fk FOREIGN KEY(
        company_id,delivery_batch_id,connector_id,account_id,provider,connector_config_digest,remote_id)
        REFERENCES company_review_delivery_receipts(
        company_id,delivery_batch_id,connector_id,account_id,provider,connector_config_digest,remote_id)
        ON DELETE RESTRICT,
    UNIQUE(company_id,id),
    UNIQUE(company_id,id,delivery_batch_id,connector_id,account_id,provider,connector_config_digest,remote_id,fence_generation)
);
CREATE UNIQUE INDEX uq_review_sync_claim_in_flight
    ON company_review_delivery_sync_claims(company_id,delivery_batch_id,connector_config_digest)
    WHERE status='claimed';

CREATE OR REPLACE FUNCTION company_review_sync_claim_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(NEW.company_id::text||':'||NEW.delivery_batch_id::text,0));
    IF TG_OP='INSERT' THEN
        IF NOT company_review_delivery_batch_complete(NEW.company_id,NEW.delivery_batch_id)
           OR NEW.status<>'claimed' OR NEW.fence_generation<>1 OR NEW.completed_at IS NOT NULL THEN
            RAISE EXCEPTION 'sync claim requires complete exact normalized findings';
        END IF;
        RETURN NEW;
    END IF;
    IF OLD.status='completed' AND NEW.status<>'completed' THEN
        RAISE EXCEPTION 'completed review synchronization cannot regress';
    END IF;
    IF OLD.status='completed' AND NEW IS DISTINCT FROM OLD THEN
        RAISE EXCEPTION 'completed review synchronization is terminal';
    END IF;
    IF OLD.status='unknown' AND NEW.fence_generation=OLD.fence_generation
       AND NEW IS DISTINCT FROM OLD THEN
        RAISE EXCEPTION 'settled review synchronization requires a fenced reclaim';
    END IF;
    IF NEW.fence_generation<>OLD.fence_generation THEN
        IF NEW.fence_generation<>OLD.fence_generation+1 OR NEW.status<>'claimed'
           OR OLD.status<>'claimed' OR OLD.lease_expires_at>=clock_timestamp() THEN
            RAISE EXCEPTION 'sync claim takeover is not valid or fenced';
        END IF;
    ELSIF NEW.lease_expires_at IS DISTINCT FROM OLD.lease_expires_at
       OR NEW.claimed_by IS DISTINCT FROM OLD.claimed_by
       OR NEW.claimed_at IS DISTINCT FROM OLD.claimed_at
       OR NEW.connector_id IS DISTINCT FROM OLD.connector_id
       OR NEW.account_id IS DISTINCT FROM OLD.account_id
       OR NEW.provider IS DISTINCT FROM OLD.provider
       OR NEW.connector_config_digest IS DISTINCT FROM OLD.connector_config_digest
       OR NEW.remote_id IS DISTINCT FROM OLD.remote_id THEN
        RAISE EXCEPTION 'sync claim lease identity cannot change without takeover';
    END IF;
    IF (NEW.status='claimed' AND NEW.completed_at IS NOT NULL)
       OR (NEW.status IN ('completed','unknown') AND NEW.completed_at IS NULL) THEN
        RAISE EXCEPTION 'sync claim terminal timestamp is inconsistent';
    END IF;
    IF NEW.status='completed' AND (
        NEW.fence_generation<>OLD.fence_generation
        OR OLD.lease_expires_at<=clock_timestamp()
        OR NOT EXISTS(SELECT 1 FROM company_review_delivery_batches batch
                       WHERE batch.company_id=NEW.company_id AND batch.id=NEW.delivery_batch_id
                         AND jsonb_array_length(batch.findings)=(
                             SELECT count(*) FROM company_review_delivery_sync_events event
                              WHERE event.company_id=NEW.company_id
                                AND event.sync_claim_id=NEW.id
                                AND event.sync_claim_generation=NEW.fence_generation))) THEN
        RAISE EXCEPTION 'completed synchronization requires one event for every finding';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER trg_review_sync_claim_guard
    BEFORE INSERT OR UPDATE ON company_review_delivery_sync_claims
    FOR EACH ROW EXECUTE FUNCTION company_review_sync_claim_guard();

CREATE TABLE company_review_delivery_sync_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    delivery_batch_id UUID NOT NULL,
    sync_claim_id UUID NOT NULL,
    sync_claim_generation BIGINT NOT NULL,
    finding_outcome_id UUID NOT NULL,
    connector_id UUID NOT NULL,
    account_id UUID NOT NULL,
    provider TEXT NOT NULL,
    connector_config_digest TEXT NOT NULL,
    remote_id TEXT NOT NULL CHECK(length(remote_id) BETWEEN 1 AND 512),
    acknowledged BOOLEAN NOT NULL,
    resolved BOOLEAN NOT NULL,
    resolution_ref TEXT CHECK(resolution_ref IS NULL OR (octet_length(resolution_ref) BETWEEN 1 AND 512 AND resolution_ref !~ '[[:cntrl:]]')),
    synchronized_by TEXT NOT NULL CHECK(length(synchronized_by) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT review_sync_event_claim_fk FOREIGN KEY(
        company_id,sync_claim_id,delivery_batch_id,connector_id,account_id,provider,
        connector_config_digest,remote_id,sync_claim_generation)
        REFERENCES company_review_delivery_sync_claims(
        company_id,id,delivery_batch_id,connector_id,account_id,provider,
        connector_config_digest,remote_id,fence_generation) ON DELETE RESTRICT,
    CONSTRAINT review_sync_event_batch_fk FOREIGN KEY(
        company_id,delivery_batch_id,connector_id,account_id,provider,connector_config_digest)
        REFERENCES company_review_delivery_batches(
        company_id,id,connector_id,account_id,provider,connector_config_digest) ON DELETE RESTRICT,
    CONSTRAINT review_sync_event_finding_fk FOREIGN KEY(company_id,delivery_batch_id,finding_outcome_id)
        REFERENCES company_review_delivery_batch_findings(company_id,delivery_batch_id,finding_outcome_id) ON DELETE RESTRICT,
    UNIQUE(company_id,sync_claim_id,sync_claim_generation,finding_outcome_id)
);

CREATE OR REPLACE FUNCTION company_review_sync_event_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(NEW.company_id::text||':'||NEW.delivery_batch_id::text,0));
    IF NOT EXISTS(
        SELECT 1 FROM company_review_delivery_sync_claims claim
         WHERE claim.company_id=NEW.company_id AND claim.id=NEW.sync_claim_id
           AND claim.delivery_batch_id=NEW.delivery_batch_id
           AND claim.fence_generation=NEW.sync_claim_generation
           AND claim.claimed_by=NEW.synchronized_by
           AND claim.status='claimed' AND claim.lease_expires_at>clock_timestamp()) THEN
        RAISE EXCEPTION 'sync event requires the live actor-matched fenced claim';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER trg_review_sync_event_guard
    BEFORE INSERT ON company_review_delivery_sync_events
    FOR EACH ROW EXECUTE FUNCTION company_review_sync_event_guard();

CREATE TABLE company_review_task_promotions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    delivery_batch_id UUID NOT NULL,
    finding_outcome_id UUID NOT NULL,
    promotion_key UUID NOT NULL,
    task_id UUID NOT NULL,
    promoted_principal_token_id UUID NOT NULL,
    promoted_by TEXT NOT NULL CHECK(length(promoted_by) BETWEEN 1 AND 256),
    reason TEXT NOT NULL CHECK(octet_length(reason) BETWEEN 1 AND 4096),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT review_task_promotion_batch_fk FOREIGN KEY(company_id,delivery_batch_id)
        REFERENCES company_review_delivery_batches(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT review_task_promotion_finding_fk FOREIGN KEY(company_id,delivery_batch_id,finding_outcome_id)
        REFERENCES company_review_delivery_batch_findings(company_id,delivery_batch_id,finding_outcome_id) ON DELETE RESTRICT,
    CONSTRAINT review_task_promotion_task_fk FOREIGN KEY(company_id,task_id)
        REFERENCES tasks(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT review_task_promotion_human_fk FOREIGN KEY(company_id,promoted_principal_token_id)
        REFERENCES company_review_human_authorities(company_id,principal_token_id) ON DELETE RESTRICT,
    UNIQUE(company_id,promotion_key),
    UNIQUE(company_id,delivery_batch_id,finding_outcome_id)
);

CREATE OR REPLACE FUNCTION company_review_task_promotion_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE latest_event company_review_delivery_sync_events%ROWTYPE;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(NEW.company_id::text||':'||NEW.delivery_batch_id::text,0));
    IF NOT company_review_live_human_owner_admin(
        NEW.company_id,NEW.promoted_principal_token_id,NEW.promoted_by) THEN
        RAISE EXCEPTION 'review task promotion requires a live human-attested owner/admin token';
    END IF;
    SELECT event.* INTO latest_event
      FROM company_review_delivery_sync_events event
     WHERE event.company_id=NEW.company_id
       AND event.delivery_batch_id=NEW.delivery_batch_id
       AND event.finding_outcome_id=NEW.finding_outcome_id
     ORDER BY event.created_at DESC,event.id DESC LIMIT 1;
    IF latest_event.id IS NULL OR latest_event.resolved
       OR NOT EXISTS(SELECT 1 FROM company_review_finding_outcomes outcome
                      WHERE outcome.company_id=NEW.company_id
                        AND outcome.id=NEW.finding_outcome_id
                        AND outcome.outcome IN ('accepted','disputed'))
       OR EXISTS(SELECT 1 FROM company_review_delivery_sync_claims claim
                  WHERE claim.company_id=NEW.company_id
                    AND claim.delivery_batch_id=NEW.delivery_batch_id
                    AND claim.status='claimed'
                    AND claim.lease_expires_at>clock_timestamp()
                    AND claim.claimed_at>=latest_event.created_at) THEN
        RAISE EXCEPTION 'review task promotion requires the latest settled unresolved finding';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER trg_review_task_promotion_guard
    BEFORE INSERT ON company_review_task_promotions
    FOR EACH ROW EXECUTE FUNCTION company_review_task_promotion_guard();

CREATE OR REPLACE FUNCTION company_review_delivery_immutable_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN RAISE EXCEPTION 'review delivery evidence is append-only'; END;
$$;
CREATE TRIGGER trg_review_human_authority_immutable BEFORE UPDATE OR DELETE ON company_review_human_authorities FOR EACH ROW EXECUTE FUNCTION company_review_delivery_immutable_guard();
CREATE TRIGGER trg_review_human_authority_revocation_immutable BEFORE UPDATE OR DELETE ON company_review_human_authority_revocations FOR EACH ROW EXECUTE FUNCTION company_review_delivery_immutable_guard();
CREATE TRIGGER trg_review_delivery_batch_immutable BEFORE UPDATE OR DELETE ON company_review_delivery_batches FOR EACH ROW EXECUTE FUNCTION company_review_delivery_immutable_guard();
CREATE TRIGGER trg_review_delivery_approval_immutable BEFORE UPDATE OR DELETE ON company_review_delivery_approvals FOR EACH ROW EXECUTE FUNCTION company_review_delivery_immutable_guard();
CREATE TRIGGER trg_review_delivery_receipt_immutable BEFORE UPDATE OR DELETE ON company_review_delivery_receipts FOR EACH ROW EXECUTE FUNCTION company_review_delivery_immutable_guard();
CREATE TRIGGER trg_review_delivery_sync_immutable BEFORE UPDATE OR DELETE ON company_review_delivery_sync_events FOR EACH ROW EXECUTE FUNCTION company_review_delivery_immutable_guard();
CREATE TRIGGER trg_review_task_promotion_immutable BEFORE UPDATE OR DELETE ON company_review_task_promotions FOR EACH ROW EXECUTE FUNCTION company_review_delivery_immutable_guard();

CREATE INDEX idx_review_delivery_batches_scope ON company_review_delivery_batches(company_id,task_id,run_id,review_artifact_id,created_at DESC);
CREATE INDEX idx_review_delivery_sync_batch ON company_review_delivery_sync_events(company_id,delivery_batch_id,finding_outcome_id,created_at DESC);

-- Human decisions and delivery-batch construction are capability-scoped. The
-- runtime can execute the narrow routines below, but cannot replay readable
-- token metadata or write the ledgers directly. The plaintext principal token
-- is never persisted; it is hashed inside the SECURITY DEFINER boundary.
DO $$
BEGIN
    BEGIN
        IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_review_ledger_owner') THEN
            CREATE ROLE hsm_review_ledger_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
        END IF;
    EXCEPTION WHEN duplicate_object THEN NULL;
    END;
    EXECUTE format('GRANT hsm_review_ledger_owner TO %I',current_user);
END $$;

-- The ALTER ... OWNER TO hsm_review_ledger_owner statements below require the
-- new owner to hold CREATE on the containing schema. A fresh hardened database
-- (post-20260728010000 revokes) grants it nothing, so make the requirement
-- explicit rather than inheriting whatever the template's public ACL happens
-- to carry. (Added by the tbh.1/console-revival lane 2026-08-05 when this
-- migration failed on the shared database; see hsm-review-control-tower-my1p.)
GRANT USAGE, CREATE ON SCHEMA public TO hsm_review_ledger_owner;

CREATE OR REPLACE FUNCTION company_review_direct_dml_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF current_user<>'hsm_review_ledger_owner' THEN
        RAISE EXCEPTION 'direct review ledger DML is not permitted';
    END IF;
    IF TG_OP='DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION company_review_human_authority_insert_guard()
RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
BEGIN
    IF NOT EXISTS(
        SELECT 1
          FROM public.company_principal_tokens token
          JOIN public.company_agents agent
            ON agent.company_id=token.company_id AND agent.id=token.principal_id
          JOIN public.user_identities user_identity
            ON user_identity.company_id=token.company_id AND user_identity.id=NEW.user_identity_id
          JOIN public.company_role_bindings binding
            ON binding.company_id=token.company_id AND binding.id=NEW.role_binding_id
          JOIN public.company_roles role
            ON role.company_id=token.company_id AND role.id=binding.role_id
         WHERE token.company_id=NEW.company_id AND token.id=NEW.principal_token_id
           AND token.principal_kind='company_agent' AND token.principal_id=NEW.company_agent_id
           AND token.principal=NEW.principal_name AND token.token_hash=NEW.token_hash
           AND token.status='active' AND token.expires_at IS NOT DISTINCT FROM NEW.token_expires_at
           AND agent.name=NEW.principal_name AND lower(agent.role)=NEW.principal_role
           AND agent.status='active' AND NEW.principal_role IN ('owner','admin')
           AND binding.principal_type='user'
           AND binding.principal_ref=user_identity.internal_user_id::text
           AND lower(role.role_key)=NEW.user_role_key
           AND NEW.user_role_key IN ('owner','admin')) THEN
        RAISE EXCEPTION 'review human authority must exactly attest live canonical identity and RBAC';
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER trg_review_00_human_authority_insert
    BEFORE INSERT ON company_review_human_authorities
    FOR EACH ROW EXECUTE FUNCTION company_review_human_authority_insert_guard();
CREATE TRIGGER trg_review_00_human_revocation_direct_dml
    BEFORE INSERT ON company_review_human_authority_revocations
    FOR EACH ROW EXECUTE FUNCTION company_review_direct_dml_guard();

CREATE OR REPLACE FUNCTION company_review_revoke_human_authority(
    p_company_id UUID,p_principal_token_id UUID,p_actor TEXT,p_reason TEXT,p_evidence JSONB)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE revocation_id UUID;
BEGIN
    IF octet_length(btrim(COALESCE(p_reason,''))) NOT BETWEEN 1 AND 4096
       OR length(btrim(COALESCE(p_actor,''))) NOT BETWEEN 1 AND 256
       OR jsonb_typeof(p_evidence)<>'object' OR octet_length(p_evidence::text)>16384
       OR NOT EXISTS(
           SELECT 1 FROM public.company_review_human_authorities human
            WHERE human.company_id=p_company_id
              AND human.principal_token_id=p_principal_token_id) THEN
        RAISE EXCEPTION 'review authority revocation is not exact and bounded';
    END IF;
    INSERT INTO public.company_review_human_authority_revocations
        (company_id,principal_token_id,reason,revoked_by,evidence)
    VALUES(p_company_id,p_principal_token_id,btrim(p_reason),btrim(p_actor),p_evidence)
    ON CONFLICT(company_id,principal_token_id) DO NOTHING
    RETURNING id INTO revocation_id;
    IF revocation_id IS NULL THEN
        SELECT id INTO revocation_id
          FROM public.company_review_human_authority_revocations revoked
         WHERE revoked.company_id=p_company_id
           AND revoked.principal_token_id=p_principal_token_id;
    END IF;
    RETURN revocation_id;
END $$;

CREATE OR REPLACE FUNCTION company_review_revoke_authority_on_token_change()
RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE human public.company_review_human_authorities%ROWTYPE;
BEGIN
    FOR human IN SELECT * FROM public.company_review_human_authorities authority
                  WHERE authority.company_id=OLD.company_id
                    AND authority.principal_token_id=OLD.id
    LOOP
        IF TG_OP='DELETE' OR NEW.status<>'active'
           OR NEW.principal_kind IS DISTINCT FROM 'company_agent'
           OR NEW.principal_id IS DISTINCT FROM human.company_agent_id
           OR NEW.principal IS DISTINCT FROM human.principal_name
           OR NEW.token_hash IS DISTINCT FROM human.token_hash
           OR NEW.expires_at IS DISTINCT FROM human.token_expires_at THEN
            PERFORM public.company_review_revoke_human_authority(
                human.company_id,human.principal_token_id,'canonical-token-trigger',
                'canonical principal token changed after review authority attestation',
                jsonb_build_object('source','company_principal_tokens','operation',TG_OP));
        END IF;
    END LOOP;
    IF TG_OP='DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION company_review_revoke_authority_on_agent_change()
RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE human public.company_review_human_authorities%ROWTYPE;
BEGIN
    FOR human IN SELECT * FROM public.company_review_human_authorities authority
                  WHERE authority.company_id=OLD.company_id
                    AND authority.company_agent_id=OLD.id
    LOOP
        IF TG_OP='DELETE' OR NEW.status<>'active'
           OR NEW.name IS DISTINCT FROM human.principal_name
           OR lower(NEW.role) IS DISTINCT FROM human.principal_role
           OR lower(NEW.role) NOT IN ('owner','admin') THEN
            PERFORM public.company_review_revoke_human_authority(
                human.company_id,human.principal_token_id,'canonical-agent-trigger',
                'canonical agent changed after review authority attestation',
                jsonb_build_object('source','company_agents','operation',TG_OP));
        END IF;
    END LOOP;
    IF TG_OP='DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION company_review_revoke_authority_on_binding_change()
RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE human public.company_review_human_authorities%ROWTYPE;
BEGIN
    FOR human IN SELECT * FROM public.company_review_human_authorities authority
                  WHERE authority.company_id=OLD.company_id
                    AND authority.role_binding_id=OLD.id
    LOOP
        IF TG_OP='DELETE' OR NEW.principal_type IS DISTINCT FROM 'user'
           OR NOT EXISTS(
               SELECT 1
                 FROM public.user_identities user_identity
                 JOIN public.company_roles role
                   ON role.company_id=NEW.company_id AND role.id=NEW.role_id
                WHERE user_identity.company_id=human.company_id
                  AND user_identity.id=human.user_identity_id
                  AND NEW.principal_ref=user_identity.internal_user_id::text
                  AND lower(role.role_key)=human.user_role_key
                  AND lower(role.role_key) IN ('owner','admin')) THEN
            PERFORM public.company_review_revoke_human_authority(
                human.company_id,human.principal_token_id,'canonical-rbac-trigger',
                'canonical user RBAC binding changed after review authority attestation',
                jsonb_build_object('source','company_role_bindings','operation',TG_OP));
        END IF;
    END LOOP;
    IF TG_OP='DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION company_review_revoke_authority_on_role_change()
RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE human public.company_review_human_authorities%ROWTYPE;
BEGIN
    FOR human IN
        SELECT authority.*
          FROM public.company_review_human_authorities authority
          JOIN public.company_role_bindings binding
            ON binding.company_id=authority.company_id
           AND binding.id=authority.role_binding_id
         WHERE binding.company_id=OLD.company_id AND binding.role_id=OLD.id
    LOOP
        IF TG_OP='DELETE' OR lower(NEW.role_key) IS DISTINCT FROM human.user_role_key
           OR lower(NEW.role_key) NOT IN ('owner','admin') THEN
            PERFORM public.company_review_revoke_human_authority(
                human.company_id,human.principal_token_id,'canonical-rbac-trigger',
                'canonical user RBAC role changed after review authority attestation',
                jsonb_build_object('source','company_roles','operation',TG_OP));
        END IF;
    END LOOP;
    IF TG_OP='DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER trg_review_revoke_authority_on_token_change
    BEFORE UPDATE OR DELETE ON company_principal_tokens
    FOR EACH ROW EXECUTE FUNCTION company_review_revoke_authority_on_token_change();
CREATE TRIGGER trg_review_revoke_authority_on_agent_change
    BEFORE UPDATE OR DELETE ON company_agents
    FOR EACH ROW EXECUTE FUNCTION company_review_revoke_authority_on_agent_change();
CREATE TRIGGER trg_review_revoke_authority_on_binding_change
    BEFORE UPDATE OR DELETE ON company_role_bindings
    FOR EACH ROW EXECUTE FUNCTION company_review_revoke_authority_on_binding_change();
CREATE TRIGGER trg_review_revoke_authority_on_role_change
    BEFORE UPDATE OR DELETE ON company_roles
    FOR EACH ROW EXECUTE FUNCTION company_review_revoke_authority_on_role_change();

-- The broker records the deterministic parser manifest while it still owns
-- the exact workspace capability. Review-runtime projections may select and
-- explain these identifiers, but cannot invent the coordinate authority.
CREATE TABLE company_review_artifact_manifests (
    company_id UUID NOT NULL,
    review_artifact_id UUID NOT NULL,
    patch_digest TEXT NOT NULL CHECK(patch_digest ~ '^[0-9a-f]{64}$'),
    manifest_digest TEXT NOT NULL CHECK(manifest_digest ~ '^[0-9a-f]{64}$'),
    manifest JSONB NOT NULL CHECK(
        jsonb_typeof(manifest)='object' AND octet_length(manifest::text)<=4194304),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY(company_id,review_artifact_id),
    CONSTRAINT review_artifact_manifest_artifact_fk
        FOREIGN KEY(company_id,review_artifact_id)
        REFERENCES company_vcs_review_artifacts(company_id,id) ON DELETE RESTRICT
);
CREATE TRIGGER trg_review_artifact_manifest_direct_dml
    BEFORE INSERT ON company_review_artifact_manifests
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_direct_dml_guard();
CREATE TRIGGER trg_review_artifact_manifest_immutable
    BEFORE UPDATE OR DELETE ON company_review_artifact_manifests
    FOR EACH ROW EXECUTE FUNCTION company_review_delivery_immutable_guard();

CREATE OR REPLACE FUNCTION company_vcs_broker_record_review_manifest(
    p_capability_hash TEXT,p_company_id UUID,p_review_artifact_id UUID,
    p_manifest_digest TEXT,p_manifest JSONB)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE
    artifact public.company_vcs_review_artifacts%ROWTYPE;
    publication public.company_vcs_broker_publications%ROWTYPE;
    existing public.company_review_artifact_manifests%ROWTYPE;
BEGIN
    SELECT * INTO artifact FROM public.company_vcs_review_artifacts row
     WHERE row.company_id=p_company_id AND row.id=p_review_artifact_id;
    IF artifact.id IS NULL THEN RAISE EXCEPTION 'review manifest artifact is missing'; END IF;
    SELECT * INTO publication FROM public.company_vcs_broker_publications row
     WHERE row.company_id=p_company_id AND row.request_id=artifact.publication_request_id;
    IF publication.request_id IS NULL OR publication.state NOT IN ('published','completed') THEN
        RAISE EXCEPTION 'review manifest requires its published broker artifact';
    END IF;
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash,publication.company_id,publication.repository_id,
        publication.repository_generation,publication.task_id,publication.run_id,
        publication.agent_id,publication.workspace_generation,publication.backend,
        publication.workspace_slug);
    IF jsonb_typeof(p_manifest)<>'object'
       OR NOT p_manifest ?& ARRAY['schema','patch_digest','manifest_digest','files','hunks',
                                  'changed_rows','untrusted_patch_data']
       OR p_manifest-'schema'-'patch_digest'-'manifest_digest'-'files'-'hunks'
                    -'changed_rows'-'untrusted_patch_data'<>'{}'::jsonb
       OR p_manifest->>'schema'<>'company-os.diff-manifest/v1'
       OR p_manifest->>'patch_digest' IS DISTINCT FROM artifact.patch_digest
       OR p_manifest->>'manifest_digest' IS DISTINCT FROM p_manifest_digest
       OR p_manifest_digest !~ '^[0-9a-f]{64}$'
       OR jsonb_typeof(p_manifest->'files')<>'array'
       OR jsonb_typeof(p_manifest->'hunks')<>'array'
       OR jsonb_array_length(p_manifest->'files') NOT BETWEEN 1 AND 512
       OR jsonb_array_length(p_manifest->'hunks')>8192 THEN
        RAISE EXCEPTION 'review manifest is not the exact bounded broker parser output';
    END IF;
    INSERT INTO public.company_review_artifact_manifests
        (company_id,review_artifact_id,patch_digest,manifest_digest,manifest)
    VALUES(p_company_id,p_review_artifact_id,artifact.patch_digest,p_manifest_digest,p_manifest)
    ON CONFLICT(company_id,review_artifact_id) DO NOTHING;
    SELECT * INTO existing FROM public.company_review_artifact_manifests row
     WHERE row.company_id=p_company_id AND row.review_artifact_id=p_review_artifact_id;
    IF existing.manifest_digest IS DISTINCT FROM p_manifest_digest
       OR existing.patch_digest IS DISTINCT FROM artifact.patch_digest
       OR existing.manifest IS DISTINCT FROM p_manifest THEN
        RAISE EXCEPTION 'conflicting broker review manifest replay';
    END IF;
    RETURN p_review_artifact_id;
END $$;

CREATE TRIGGER trg_review_00_map_direct_dml
    BEFORE INSERT ON company_review_maps
    FOR EACH ROW EXECUTE FUNCTION company_review_direct_dml_guard();
CREATE TRIGGER trg_review_00_candidate_direct_dml
    BEFORE INSERT ON company_review_policy_candidates
    FOR EACH ROW EXECUTE FUNCTION company_review_direct_dml_guard();

CREATE TRIGGER trg_review_00_batch_direct_dml
    BEFORE INSERT ON company_review_delivery_batches
    FOR EACH ROW EXECUTE FUNCTION company_review_direct_dml_guard();
CREATE TRIGGER trg_review_00_batch_finding_direct_dml
    BEFORE INSERT ON company_review_delivery_batch_findings
    FOR EACH ROW EXECUTE FUNCTION company_review_direct_dml_guard();
CREATE TRIGGER trg_review_00_approval_direct_dml
    BEFORE INSERT ON company_review_delivery_approvals
    FOR EACH ROW EXECUTE FUNCTION company_review_direct_dml_guard();
CREATE TRIGGER trg_review_00_task_promotion_direct_dml
    BEFORE INSERT ON company_review_task_promotions
    FOR EACH ROW EXECUTE FUNCTION company_review_direct_dml_guard();
CREATE TRIGGER trg_review_00_policy_event_direct_dml
    BEFORE INSERT ON company_review_policy_version_events
    FOR EACH ROW EXECUTE FUNCTION company_review_direct_dml_guard();

CREATE OR REPLACE FUNCTION company_review_assert_human_bearer(
    p_company_id UUID,p_principal_token_id UUID,p_principal_token TEXT,p_actor TEXT)
RETURNS VOID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
BEGIN
    IF p_principal_token IS NULL OR length(btrim(p_principal_token)) NOT BETWEEN 16 AND 512
       OR NOT EXISTS(
           SELECT 1 FROM public.company_review_human_authorities human
            WHERE human.company_id=p_company_id AND human.principal_token_id=p_principal_token_id
              AND human.principal_name=p_actor
              AND human.token_hash=encode(sha256(convert_to(btrim(p_principal_token),'UTF8')),'hex')
              AND (human.token_expires_at IS NULL OR human.token_expires_at>clock_timestamp()))
       OR NOT public.company_review_live_human_owner_admin(
           p_company_id,p_principal_token_id,p_actor) THEN
        RAISE EXCEPTION 'review decision requires possession of a live human owner/admin bearer';
    END IF;
END $$;

CREATE OR REPLACE FUNCTION company_review_payload_frame(p_value TEXT)
RETURNS TEXT LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT octet_length(p_value)::text||':'||p_value
$$;

CREATE OR REPLACE FUNCTION company_review_jsonb_digest(p_value JSONB)
RETURNS TEXT LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
SET search_path=pg_catalog,public AS $$
    SELECT encode(sha256(convert_to(p_value::text,'UTF8')),'hex')
$$;

CREATE OR REPLACE FUNCTION company_review_text_is_bounded(p_value TEXT,p_max_bytes INTEGER)
RETURNS BOOLEAN LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
SET search_path=pg_catalog,public AS $$
    SELECT p_max_bytes>0
       AND octet_length(p_value) BETWEEN 1 AND p_max_bytes
       AND btrim(p_value,E' \t\n\r\f'||chr(11)||chr(133)||chr(160)||chr(5760)||
           chr(8192)||chr(8193)||chr(8194)||chr(8195)||chr(8196)||chr(8197)||
           chr(8198)||chr(8199)||chr(8200)||chr(8201)||chr(8202)||chr(8232)||
           chr(8233)||chr(8239)||chr(8287)||chr(12288))<>''
       AND p_value !~ '[[:cntrl:]]'
$$;

CREATE OR REPLACE FUNCTION company_review_assert_map_semantics(
    p_manifest JSONB,p_review_map JSONB)
RETURNS VOID LANGUAGE plpgsql IMMUTABLE
SET search_path=pg_catalog,public AS $$
DECLARE
    focus_item JSONB; basis_key TEXT; expected_focus_id TEXT; joined_hunks TEXT;
    observed_count BIGINT; inferred_count BIGINT; missing_count BIGINT;
    expected_covered JSONB; expected_uncovered JSONB; expected_uncovered_files JSONB;
BEGIN
    IF jsonb_typeof(p_manifest)<>'object'
       OR jsonb_typeof(p_manifest->'files')<>'array'
       OR jsonb_typeof(p_manifest->'hunks')<>'array'
       OR EXISTS(
           SELECT 1 FROM jsonb_array_elements(p_manifest->'files') file
            WHERE jsonb_typeof(file)<>'object'
               OR jsonb_typeof(file->'id')<>'string'
               OR jsonb_typeof(file->'hunk_ids')<>'array'
               OR EXISTS(SELECT 1 FROM jsonb_array_elements(file->'hunk_ids') ref
                          WHERE jsonb_typeof(ref)<>'string'))
       OR EXISTS(
           SELECT 1 FROM jsonb_array_elements(p_manifest->'hunks') hunk
            WHERE jsonb_typeof(hunk)<>'object' OR jsonb_typeof(hunk->'id')<>'string')
       OR (SELECT count(*) FROM jsonb_array_elements(p_manifest->'hunks'))<>
          (SELECT count(DISTINCT hunk->>'id') FROM jsonb_array_elements(p_manifest->'hunks') hunk)
       OR jsonb_typeof(p_review_map)<>'object'
       OR NOT p_review_map ?& ARRAY['schema','projection_id','review_artifact_id',
          'patch_digest','manifest_digest','summary','change_type','blast_radius','focuses',
          'coverage','evidence_basis_counts','authority']
       OR p_review_map-'schema'-'projection_id'-'review_artifact_id'-'patch_digest'
          -'manifest_digest'-'summary'-'change_type'-'blast_radius'-'focuses'
          -'coverage'-'evidence_basis_counts'-'authority'<>'{}'::jsonb
       OR jsonb_typeof(p_review_map->'schema')<>'string'
       OR jsonb_typeof(p_review_map->'projection_id')<>'string'
       OR jsonb_typeof(p_review_map->'review_artifact_id')<>'string'
       OR jsonb_typeof(p_review_map->'patch_digest')<>'string'
       OR jsonb_typeof(p_review_map->'manifest_digest')<>'string'
       OR jsonb_typeof(p_review_map->'authority')<>'string'
       OR jsonb_typeof(p_review_map->'summary')<>'string'
       OR public.company_review_text_is_bounded(
              p_review_map->>'summary',4096) IS DISTINCT FROM TRUE
       OR jsonb_typeof(p_review_map->'change_type')<>'string'
       OR public.company_review_text_is_bounded(
              p_review_map->>'change_type',128) IS DISTINCT FROM TRUE
       OR jsonb_typeof(p_review_map->'blast_radius')<>'string'
       OR public.company_review_text_is_bounded(
              p_review_map->>'blast_radius',128) IS DISTINCT FROM TRUE
       OR jsonb_typeof(p_review_map->'focuses')<>'array'
       OR jsonb_array_length(p_review_map->'focuses')<(
          CASE WHEN jsonb_array_length(p_manifest->'hunks')<=1 THEN 1 ELSE 2 END)
       OR jsonb_array_length(p_review_map->'focuses')>7
       OR jsonb_typeof(p_review_map->'coverage')<>'object'
       OR NOT (p_review_map->'coverage') ?& ARRAY['covered_hunks','uncovered_hunks','uncovered_files']
       OR (p_review_map->'coverage')-'covered_hunks'-'uncovered_hunks'-'uncovered_files'<>'{}'::jsonb
       OR jsonb_typeof(p_review_map->'evidence_basis_counts')<>'object'
       OR NOT (p_review_map->'evidence_basis_counts') ?& ARRAY['observed','inferred','missing']
       OR (p_review_map->'evidence_basis_counts')-'observed'-'inferred'-'missing'<>'{}'::jsonb THEN
        RAISE EXCEPTION 'review map semantic invariants are invalid';
    END IF;
    FOREACH basis_key IN ARRAY ARRAY['observed','inferred','missing'] LOOP
        IF jsonb_typeof(p_review_map->'evidence_basis_counts'->basis_key)<>'number'
           OR (p_review_map->'evidence_basis_counts'->>basis_key)::numeric<0
           OR trunc((p_review_map->'evidence_basis_counts'->>basis_key)::numeric)<>
              (p_review_map->'evidence_basis_counts'->>basis_key)::numeric THEN
            RAISE EXCEPTION 'review map semantic invariants are invalid';
        END IF;
    END LOOP;
    IF (SELECT count(*) FROM jsonb_array_elements(p_review_map->'focuses'))<>
       (SELECT count(DISTINCT focus_element->>'id')
          FROM jsonb_array_elements(p_review_map->'focuses') focus_element) THEN
        RAISE EXCEPTION 'review map semantic invariants are invalid';
    END IF;
    FOR focus_item IN SELECT value FROM jsonb_array_elements(p_review_map->'focuses') LOOP
        IF jsonb_typeof(focus_item)<>'object'
           OR NOT focus_item ?& ARRAY['id','title','logical_flow','explanation','reviewer_questions',
              'risk','risk_reasons','tags','hunk_refs','evidence']
           OR focus_item-'id'-'title'-'logical_flow'-'explanation'-'reviewer_questions'
              -'risk'-'risk_reasons'-'tags'-'hunk_refs'-'evidence'<>'{}'::jsonb
           OR jsonb_typeof(focus_item->'id')<>'string'
           OR focus_item->>'id' !~ '^focus:[0-9a-f]{64}$'
           OR jsonb_typeof(focus_item->'title')<>'string'
           OR public.company_review_text_is_bounded(
                  focus_item->>'title',256) IS DISTINCT FROM TRUE
           OR jsonb_typeof(focus_item->'logical_flow')<>'string'
           OR public.company_review_text_is_bounded(
                  focus_item->>'logical_flow',512) IS DISTINCT FROM TRUE
           OR jsonb_typeof(focus_item->'explanation')<>'string'
           OR public.company_review_text_is_bounded(
                  focus_item->>'explanation',8192) IS DISTINCT FROM TRUE
           OR jsonb_typeof(focus_item->'risk')<>'string'
           OR focus_item->>'risk' NOT IN ('low','medium','high','critical')
           OR jsonb_typeof(focus_item->'reviewer_questions')<>'array'
           OR jsonb_array_length(focus_item->'reviewer_questions')>32
           OR jsonb_typeof(focus_item->'risk_reasons')<>'array'
           OR jsonb_array_length(focus_item->'risk_reasons')>32
           OR jsonb_typeof(focus_item->'tags')<>'array'
           OR jsonb_array_length(focus_item->'tags')>32
           OR jsonb_typeof(focus_item->'hunk_refs')<>'array'
           OR jsonb_array_length(focus_item->'hunk_refs') NOT BETWEEN 1 AND 512
           OR jsonb_typeof(focus_item->'evidence')<>'array'
           -- No database-owned Review Map evidence source exists yet. Fail
           -- closed instead of accepting runtime-authored evidence payloads.
           OR jsonb_array_length(focus_item->'evidence')<>0
           OR EXISTS(
               SELECT 1 FROM jsonb_array_elements(focus_item->'reviewer_questions') item
                WHERE jsonb_typeof(item)<>'string'
                   OR public.company_review_text_is_bounded(
                          item #>> '{}',1024) IS DISTINCT FROM TRUE)
           OR EXISTS(
               SELECT 1 FROM jsonb_array_elements(focus_item->'risk_reasons') item
                WHERE jsonb_typeof(item)<>'string'
                   OR public.company_review_text_is_bounded(
                          item #>> '{}',1024) IS DISTINCT FROM TRUE)
           OR EXISTS(
               SELECT 1 FROM jsonb_array_elements(focus_item->'tags') item
                WHERE jsonb_typeof(item)<>'string')
           OR EXISTS(
               SELECT 1 FROM jsonb_array_elements(focus_item->'hunk_refs') ref
                WHERE jsonb_typeof(ref)<>'string')
           OR (SELECT count(*) FROM jsonb_array_elements_text(focus_item->'hunk_refs'))<>
              (SELECT count(DISTINCT ref) FROM jsonb_array_elements_text(focus_item->'hunk_refs') ref)
           OR EXISTS(
               SELECT 1 FROM jsonb_array_elements_text(focus_item->'hunk_refs') ref
                WHERE NOT EXISTS(
                    SELECT 1 FROM jsonb_array_elements(p_manifest->'hunks') hunk
                     WHERE hunk->>'id'=ref))
           OR EXISTS(
               SELECT 1 FROM jsonb_array_elements(focus_item->'evidence') item
                WHERE jsonb_typeof(item)<>'object'
                   OR NOT item ?& ARRAY['id','kind','basis','summary']
                   OR item-'id'-'kind'-'basis'-'summary'<>'{}'::jsonb
                   OR jsonb_typeof(item->'id')<>'string'
                   OR jsonb_typeof(item->'kind')<>'string'
                   OR jsonb_typeof(item->'basis')<>'string'
                   OR item->>'basis' NOT IN ('observed','inferred','missing')
                   OR jsonb_typeof(item->'summary')<>'string')
           OR (SELECT count(*) FROM jsonb_array_elements(focus_item->'evidence'))<>
              (SELECT count(DISTINCT item->>'id')
                 FROM jsonb_array_elements(focus_item->'evidence') item)
           OR (focus_item->>'risk' IN ('high','critical')
               AND jsonb_array_length(focus_item->'risk_reasons')=0)
           OR (focus_item->>'risk' IN ('low','medium') AND EXISTS(
               SELECT 1
                 FROM jsonb_array_elements_text(focus_item->'hunk_refs') selected_hunk(value)
                 JOIN jsonb_array_elements(p_manifest->'hunks') manifest_hunk(item)
                   ON manifest_hunk.item->>'id'=selected_hunk.value
                 JOIN jsonb_array_elements(p_manifest->'files') manifest_file(item)
                   ON manifest_file.item->>'id'=manifest_hunk.item->>'file_id'
                WHERE manifest_file.item->>'sensitive'='true')) THEN
            RAISE EXCEPTION 'review map semantic invariants are invalid';
        END IF;
        SELECT string_agg(hunk_ref.value,',' ORDER BY hunk_ref.ordinality)
          INTO joined_hunks
          FROM jsonb_array_elements_text(focus_item->'hunk_refs')
               WITH ORDINALITY hunk_ref(value,ordinality);
        expected_focus_id:='focus:'||encode(sha256(
            convert_to('company-os.review-map/v1','UTF8')||decode('00','hex')||
            convert_to(p_review_map->>'projection_id','UTF8')||decode('00','hex')||
            convert_to(focus_item->>'title','UTF8')||decode('00','hex')||
            convert_to(joined_hunks,'UTF8')),'hex');
        IF focus_item->>'id' IS DISTINCT FROM expected_focus_id THEN
            RAISE EXCEPTION 'review map semantic invariants are invalid';
        END IF;
    END LOOP;
    SELECT count(*) FILTER(WHERE evidence.item->>'basis'='observed'),
           count(*) FILTER(WHERE evidence.item->>'basis'='inferred'),
           count(*) FILTER(WHERE evidence.item->>'basis'='missing')
      INTO observed_count,inferred_count,missing_count
      FROM jsonb_array_elements(p_review_map->'focuses') focus_element(item)
      CROSS JOIN LATERAL jsonb_array_elements(focus_element.item->'evidence') evidence(item);
    IF (p_review_map->'evidence_basis_counts'->>'observed')::numeric<>observed_count
       OR (p_review_map->'evidence_basis_counts'->>'inferred')::numeric<>inferred_count
       OR (p_review_map->'evidence_basis_counts'->>'missing')::numeric<>missing_count
       OR EXISTS(
           SELECT 1 FROM (
               SELECT ordered.*,
                      lag(risk_rank) OVER(ORDER BY ordinality) previous_rank,
                      lag(focus_id) OVER(ORDER BY ordinality) previous_id
                 FROM (
                     SELECT focus_element.ordinality,
                            focus_element.item->>'id' focus_id,
                            CASE focus_element.item->>'risk'
                              WHEN 'low' THEN 0 WHEN 'medium' THEN 1
                              WHEN 'high' THEN 2 WHEN 'critical' THEN 3 END risk_rank
                       FROM jsonb_array_elements(p_review_map->'focuses')
                            WITH ORDINALITY focus_element(item,ordinality)
                 ) ordered
           ) sequenced
            WHERE previous_rank<risk_rank
               OR (previous_rank=risk_rank AND previous_id>focus_id)) THEN
        RAISE EXCEPTION 'review map semantic invariants are invalid';
    END IF;
    IF jsonb_typeof(p_review_map->'coverage'->'covered_hunks')<>'array'
       OR jsonb_typeof(p_review_map->'coverage'->'uncovered_hunks')<>'array'
       OR jsonb_typeof(p_review_map->'coverage'->'uncovered_files')<>'array'
       OR EXISTS(
           SELECT 1 FROM jsonb_array_elements(p_review_map->'coverage'->'covered_hunks') item
            WHERE jsonb_typeof(item)<>'string')
       OR EXISTS(
           SELECT 1 FROM jsonb_array_elements(p_review_map->'coverage'->'uncovered_hunks') item
            WHERE jsonb_typeof(item)<>'string')
       OR EXISTS(
           SELECT 1 FROM jsonb_array_elements(p_review_map->'coverage'->'uncovered_files') item
            WHERE jsonb_typeof(item)<>'string') THEN
        RAISE EXCEPTION 'review map semantic invariants are invalid';
    END IF;
    SELECT COALESCE(jsonb_agg(to_jsonb(manifest_hunk.item->>'id')
                    ORDER BY manifest_hunk.ordinality),'[]'::jsonb)
      INTO expected_covered
      FROM jsonb_array_elements(p_manifest->'hunks')
           WITH ORDINALITY manifest_hunk(item,ordinality)
     WHERE EXISTS(
         SELECT 1
           FROM jsonb_array_elements(p_review_map->'focuses') focus_element(item)
           CROSS JOIN LATERAL jsonb_array_elements_text(
               focus_element.item->'hunk_refs') focus_hunk(value)
          WHERE focus_hunk.value=manifest_hunk.item->>'id');
    SELECT COALESCE(jsonb_agg(to_jsonb(manifest_hunk.item->>'id')
                    ORDER BY manifest_hunk.ordinality),'[]'::jsonb)
      INTO expected_uncovered
      FROM jsonb_array_elements(p_manifest->'hunks')
           WITH ORDINALITY manifest_hunk(item,ordinality)
     WHERE NOT EXISTS(
         SELECT 1
           FROM jsonb_array_elements(p_review_map->'focuses') focus_element(item)
           CROSS JOIN LATERAL jsonb_array_elements_text(
               focus_element.item->'hunk_refs') focus_hunk(value)
          WHERE focus_hunk.value=manifest_hunk.item->>'id');
    SELECT COALESCE(jsonb_agg(to_jsonb(manifest_file.item->>'id')
                    ORDER BY manifest_file.ordinality),'[]'::jsonb)
      INTO expected_uncovered_files
      FROM jsonb_array_elements(p_manifest->'files')
           WITH ORDINALITY manifest_file(item,ordinality)
     WHERE jsonb_array_length(manifest_file.item->'hunk_ids')=0
        OR NOT EXISTS(
            SELECT 1
              FROM jsonb_array_elements_text(
                   manifest_file.item->'hunk_ids') file_hunk(value)
             WHERE file_hunk.value IN (
                 SELECT focus_hunk.value
                   FROM jsonb_array_elements(p_review_map->'focuses') focus_element(item)
                   CROSS JOIN LATERAL jsonb_array_elements_text(
                       focus_element.item->'hunk_refs') focus_hunk(value)));
    IF p_review_map->'coverage'->'covered_hunks' IS DISTINCT FROM expected_covered
       OR p_review_map->'coverage'->'uncovered_hunks' IS DISTINCT FROM expected_uncovered
       OR p_review_map->'coverage'->'uncovered_files' IS DISTINCT FROM expected_uncovered_files THEN
        RAISE EXCEPTION 'review map semantic invariants are invalid';
    END IF;
END $$;

CREATE OR REPLACE FUNCTION company_review_persist_map(
    p_company_id UUID,p_task_id UUID,p_run_id UUID,p_review_artifact_id UUID,
    p_projection_id UUID,p_patch_digest TEXT,p_manifest_digest TEXT,
    p_manifest JSONB,p_review_map JSONB)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE
    canonical public.company_review_artifact_manifests%ROWTYPE;
    projection public.company_review_intelligence_projections%ROWTYPE;
    existing public.company_review_maps%ROWTYPE;
    map_id UUID; computed_map_digest TEXT;
BEGIN
    SELECT * INTO canonical FROM public.company_review_artifact_manifests row
     WHERE row.company_id=p_company_id AND row.review_artifact_id=p_review_artifact_id;
    IF canonical.review_artifact_id IS NULL
       OR canonical.patch_digest IS DISTINCT FROM p_patch_digest
       OR canonical.manifest_digest IS DISTINCT FROM p_manifest_digest
       OR canonical.manifest IS DISTINCT FROM p_manifest THEN
        RAISE EXCEPTION 'review map requires the exact broker-owned manifest';
    END IF;
    IF jsonb_typeof(p_review_map)<>'object'
       OR p_review_map->>'schema' IS DISTINCT FROM 'company-os.review-map/v1'
       OR p_review_map->>'authority' IS DISTINCT FROM 'intelligence_only'
       OR p_review_map->>'projection_id' IS DISTINCT FROM p_projection_id::text
       OR p_review_map->>'review_artifact_id' IS DISTINCT FROM p_review_artifact_id::text
       OR p_review_map->>'patch_digest' IS DISTINCT FROM p_patch_digest
       OR p_review_map->>'manifest_digest' IS DISTINCT FROM p_manifest_digest
       OR jsonb_typeof(p_review_map->'focuses')<>'array'
       OR jsonb_array_length(p_review_map->'focuses') NOT BETWEEN 1 AND 8192
       OR octet_length(p_review_map::text)>2097152 THEN
        RAISE EXCEPTION 'review map payload is not exactly bound to the broker manifest';
    END IF;
    PERFORM public.company_review_assert_map_semantics(p_manifest,p_review_map);
    computed_map_digest:=public.company_review_jsonb_digest(p_review_map);
    SELECT * INTO projection FROM public.company_review_intelligence_projections row
     WHERE row.company_id=p_company_id AND row.id=p_projection_id
       AND row.task_id=p_task_id AND row.run_id=p_run_id
       AND row.review_artifact_id=p_review_artifact_id
       AND row.patch_digest=p_patch_digest FOR UPDATE;
    IF projection.id IS NULL THEN RAISE EXCEPTION 'review map projection scope is missing'; END IF;
    SELECT * INTO existing FROM public.company_review_maps row
     WHERE row.company_id=p_company_id AND row.projection_id=p_projection_id;
    IF existing.id IS NOT NULL THEN
        IF existing.manifest IS DISTINCT FROM p_manifest
           OR existing.review_map IS DISTINCT FROM p_review_map
           OR existing.map_digest IS DISTINCT FROM computed_map_digest THEN
            RAISE EXCEPTION 'projection already owns a different immutable review map';
        END IF;
        RETURN existing.id;
    END IF;
    IF projection.generation_status IN ('completed','failed') THEN
        RAISE EXCEPTION 'terminal projection has no matching immutable review map';
    END IF;
    IF projection.generation_status='queued' THEN
        UPDATE public.company_review_intelligence_projections
           SET generation_status='running'
         WHERE company_id=p_company_id AND id=p_projection_id
           AND generation_status='queued';
    END IF;
    INSERT INTO public.company_review_maps
        (company_id,task_id,run_id,review_artifact_id,projection_id,patch_digest,
         manifest_digest,map_digest,manifest,review_map)
    VALUES(p_company_id,p_task_id,p_run_id,p_review_artifact_id,p_projection_id,p_patch_digest,
           p_manifest_digest,computed_map_digest,p_manifest,p_review_map) RETURNING id INTO map_id;
    UPDATE public.company_review_intelligence_projections
       SET generation_status='completed',change_summary=p_review_map->>'summary',
           change_type=p_review_map->>'change_type',blast_radius=p_review_map->>'blast_radius',
           completed_at=now()
     WHERE company_id=p_company_id AND id=p_projection_id
       AND generation_status='running';
    IF NOT FOUND THEN RAISE EXCEPTION 'review map could not settle its exact projection'; END IF;
    RETURN map_id;
END $$;

CREATE OR REPLACE FUNCTION company_review_persist_policy_candidate(
    p_company_id UUID,p_delta JSONB,p_outcome_ids UUID[],p_held_out JSONB,
    p_minimum_support INTEGER,p_expected_support UUID[],p_expected_counterexamples UUID[],
    p_expected_eligible BOOLEAN,p_expected_refusals TEXT[],p_principal_token_id UUID,
    p_principal_token TEXT,p_actor TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE
    outcome_count BIGINT; support_ids UUID[]; counterexample_ids UUID[];
    refusals TEXT[]:='{}'; computed_digest TEXT; candidate_id UUID; existing RECORD;
    recall_bps BIGINT; metric_key TEXT; metric_value NUMERIC;
BEGIN
    PERFORM public.company_review_assert_human_bearer(
        p_company_id,p_principal_token_id,p_principal_token,p_actor);
    IF cardinality(p_outcome_ids) NOT BETWEEN 1 AND 200
       OR (SELECT count(DISTINCT id) FROM unnest(p_outcome_ids) id)<>cardinality(p_outcome_ids)
       OR p_minimum_support NOT BETWEEN 3 AND 100
       OR jsonb_typeof(p_delta)<>'object'
       OR NOT p_delta ?& ARRAY['pattern_fingerprint','action','rationale']
       OR p_delta-'pattern_fingerprint'-'action'-'rationale'<>'{}'::jsonb
       OR p_delta->>'pattern_fingerprint' !~ '^[0-9a-f]{64}$'
       OR p_delta->>'action' NOT IN ('suppress_exact_pattern','require_higher_risk','require_deterministic_evidence')
       OR octet_length(btrim(p_delta->>'rationale')) NOT BETWEEN 1 AND 4096
       OR jsonb_typeof(p_held_out)<>'object'
       OR NOT p_held_out ?& ARRAY['pack_digest','artifact_count','semantic_anchors',
          'retained_semantic_anchors','forbidden_omissions','baseline_false_positives',
          'candidate_false_positives','baseline_accepted_yield','candidate_accepted_yield']
       OR p_held_out-'pack_digest'-'artifact_count'-'semantic_anchors'
          -'retained_semantic_anchors'-'forbidden_omissions'-'baseline_false_positives'
          -'candidate_false_positives'-'baseline_accepted_yield'-'candidate_accepted_yield'<>'{}'::jsonb
       OR p_held_out->>'pack_digest' !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'review policy candidate input is not exact and bounded';
    END IF;
    FOREACH metric_key IN ARRAY ARRAY['artifact_count','semantic_anchors',
        'retained_semantic_anchors','forbidden_omissions','baseline_false_positives',
        'candidate_false_positives','baseline_accepted_yield','candidate_accepted_yield'] LOOP
        IF jsonb_typeof(p_held_out->metric_key)<>'number' THEN
            RAISE EXCEPTION 'held-out review evidence requires nonnegative integer metrics';
        END IF;
        metric_value:=(p_held_out->>metric_key)::numeric;
        IF metric_value<0 OR metric_value<>trunc(metric_value)
           OR metric_value>9223372036854775807 THEN
            RAISE EXCEPTION 'held-out review evidence requires nonnegative integer metrics';
        END IF;
    END LOOP;
    SELECT count(*),
           COALESCE(array_agg(id ORDER BY id) FILTER(
             WHERE outcome IN ('false_positive','low_value','duplicate')),'{}'::uuid[]),
           COALESCE(array_agg(id ORDER BY id) FILTER(
             WHERE outcome IN ('accepted','fixed','disputed')),'{}'::uuid[])
      INTO outcome_count,support_ids,counterexample_ids
      FROM public.company_review_finding_outcomes outcome
     WHERE outcome.company_id=p_company_id AND outcome.id=ANY(p_outcome_ids)
       AND outcome.pattern_fingerprint=p_delta->>'pattern_fingerprint';
    IF outcome_count<>cardinality(p_outcome_ids) THEN
        RAISE EXCEPTION 'review policy candidate outcomes are missing, foreign, or incomparable';
    END IF;
    IF cardinality(support_ids)>100 OR cardinality(counterexample_ids)>100 THEN
        RAISE EXCEPTION 'review policy candidate outcome class exceeds 100';
    END IF;
    IF cardinality(support_ids)<p_minimum_support THEN
        refusals:=array_append(refusals,'minimum_explicit_support_not_met');
    END IF;
    IF cardinality(counterexample_ids)=0 THEN
        refusals:=array_append(refusals,'counterexample_set_missing');
    END IF;
    IF cardinality(support_ids)>0
       AND cardinality(counterexample_ids)*2>=cardinality(support_ids) THEN
        refusals:=array_append(refusals,'counterexample_conflict_too_high');
    END IF;
    IF (p_held_out->>'artifact_count')::bigint<5
       OR (p_held_out->>'semantic_anchors')::bigint<=0
       OR (p_held_out->>'retained_semantic_anchors')::bigint>
          (p_held_out->>'semantic_anchors')::bigint THEN
        RAISE EXCEPTION 'held-out review evidence is structurally invalid';
    END IF;
    IF (p_held_out->>'forbidden_omissions')::bigint>0 THEN
        refusals:=array_append(refusals,'held_out_forbidden_omission');
    END IF;
    recall_bps:=(p_held_out->>'retained_semantic_anchors')::bigint*10000/
               (p_held_out->>'semantic_anchors')::bigint;
    IF recall_bps<9800 THEN
        refusals:=array_append(refusals,'held_out_semantic_anchor_recall_below_98_percent');
    END IF;
    IF (p_held_out->>'candidate_false_positives')::bigint>
       (p_held_out->>'baseline_false_positives')::bigint THEN
        refusals:=array_append(refusals,'held_out_false_positives_regressed');
    END IF;
    IF (p_held_out->>'candidate_accepted_yield')::bigint<
       (p_held_out->>'baseline_accepted_yield')::bigint THEN
        refusals:=array_append(refusals,'held_out_accepted_finding_yield_regressed');
    END IF;
    SELECT COALESCE(array_agg(reason ORDER BY reason),'{}'::text[]) INTO refusals
      FROM unnest(refusals) reason;
    IF support_ids IS DISTINCT FROM p_expected_support
       OR counterexample_ids IS DISTINCT FROM p_expected_counterexamples
       OR (cardinality(refusals)=0) IS DISTINCT FROM p_expected_eligible
       OR refusals IS DISTINCT FROM p_expected_refusals THEN
        RAISE EXCEPTION 'review policy candidate does not match database-derived eligibility';
    END IF;
    computed_digest:=encode(sha256(convert_to(jsonb_build_object(
        'delta',p_delta,'support',support_ids,'counterexamples',counterexample_ids,
        'held_out',p_held_out)::text,'UTF8')),'hex');
    INSERT INTO public.company_review_policy_candidates
        (company_id,candidate_digest,pattern_fingerprint,delta,support_outcome_ids,
         counterexample_outcome_ids,held_out_eval,eval_pack_digest,eligible,
         refusal_reasons,created_by)
    VALUES(p_company_id,computed_digest,p_delta->>'pattern_fingerprint',p_delta,support_ids,
           counterexample_ids,p_held_out,p_held_out->>'pack_digest',cardinality(refusals)=0,
           refusals,p_actor)
    ON CONFLICT(company_id,candidate_digest) DO NOTHING RETURNING id INTO candidate_id;
    IF candidate_id IS NULL THEN
        SELECT * INTO existing FROM public.company_review_policy_candidates candidate
         WHERE candidate.company_id=p_company_id AND candidate.candidate_digest=computed_digest;
        IF existing.pattern_fingerprint IS DISTINCT FROM p_delta->>'pattern_fingerprint'
           OR existing.delta IS DISTINCT FROM p_delta
           OR existing.support_outcome_ids IS DISTINCT FROM support_ids
           OR existing.counterexample_outcome_ids IS DISTINCT FROM counterexample_ids
           OR existing.held_out_eval IS DISTINCT FROM p_held_out
           OR existing.eligible IS DISTINCT FROM (cardinality(refusals)=0)
           OR existing.refusal_reasons IS DISTINCT FROM refusals THEN
            RAISE EXCEPTION 'conflicting review policy candidate replay';
        END IF;
        candidate_id:=existing.id;
    END IF;
    RETURN candidate_id;
END $$;

CREATE OR REPLACE FUNCTION company_review_delivery_payload_digest(
    p_review_artifact_id UUID,p_review_map_id UUID,p_patch_digest TEXT,p_map_digest TEXT,
    p_summary TEXT,p_findings JSONB,p_destination JSONB,p_connector JSONB)
RETURNS TEXT LANGUAGE plpgsql IMMUTABLE STRICT PARALLEL SAFE AS $$
DECLARE finding JSONB; payload TEXT;
BEGIN
    payload:=company_review_payload_frame('company-os.review-delivery-preview/v1')
        ||company_review_payload_frame(p_review_artifact_id::text)
        ||company_review_payload_frame(p_review_map_id::text)
        ||company_review_payload_frame(p_patch_digest)
        ||company_review_payload_frame(p_map_digest)
        ||company_review_payload_frame(p_summary)
        ||company_review_payload_frame(jsonb_array_length(p_findings)::text);
    FOR finding IN SELECT value FROM jsonb_array_elements(p_findings) LOOP
        payload:=payload
            ||company_review_payload_frame(finding->>'finding_outcome_id')
            ||company_review_payload_frame(finding->>'annotation_id')
            ||company_review_payload_frame(finding->>'hunk_id')
            ||company_review_payload_frame(finding->>'path')
            ||company_review_payload_frame(finding->>'side')
            ||company_review_payload_frame(finding->>'start_line')
            ||company_review_payload_frame(finding->>'end_line')
            ||company_review_payload_frame(finding->>'summary');
    END LOOP;
    payload:=payload
        ||company_review_payload_frame(p_destination->>'connector_key')
        ||company_review_payload_frame(p_destination->>'account_ref')
        ||company_review_payload_frame(p_destination->>'remote_subject')
        ||company_review_payload_frame(p_connector->>'connector_id')
        ||company_review_payload_frame(p_connector->>'account_id')
        ||company_review_payload_frame(p_connector->>'provider')
        ||company_review_payload_frame(p_connector->>'config_digest');
    RETURN encode(sha256(convert_to(payload,'UTF8')),'hex');
END $$;

CREATE OR REPLACE FUNCTION company_review_create_delivery_batch(
    p_company_id UUID,p_task_id UUID,p_run_id UUID,p_review_artifact_id UUID,
    p_review_map_id UUID,p_patch_digest TEXT,p_map_digest TEXT,p_payload_digest TEXT,
    p_summary TEXT,p_findings JSONB,p_destination JSONB,p_connector JSONB,p_created_by TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE
    stored_map public.company_review_maps%ROWTYPE;
    finding JSONB; hunk JSONB; file JSONB; batch_id UUID; existing RECORD;
    v_start_line INTEGER; v_end_line INTEGER; old_start INTEGER; old_count INTEGER;
    new_start INTEGER; new_count INTEGER;
BEGIN
    IF p_created_by IS NULL OR length(btrim(p_created_by)) NOT BETWEEN 1 AND 256
       OR jsonb_typeof(p_findings)<>'array' OR jsonb_array_length(p_findings) NOT BETWEEN 1 AND 100
       OR jsonb_typeof(p_destination)<>'object'
       OR NOT p_destination ?& ARRAY['connector_key','account_ref','remote_subject']
       OR p_destination-'connector_key'-'account_ref'-'remote_subject'<>'{}'::jsonb
       OR jsonb_typeof(p_connector)<>'object'
       OR NOT p_connector ?& ARRAY['connector_id','account_id','provider','config_digest']
       OR p_connector-'connector_id'-'account_id'-'provider'-'config_digest'<>'{}'::jsonb THEN
        RAISE EXCEPTION 'review delivery batch input schema is not exact';
    END IF;
    SELECT * INTO stored_map FROM public.company_review_maps map
     WHERE map.company_id=p_company_id AND map.id=p_review_map_id
       AND map.task_id=p_task_id AND map.run_id=p_run_id
       AND map.review_artifact_id=p_review_artifact_id
       AND map.patch_digest=p_patch_digest AND map.map_digest=p_map_digest;
    IF NOT FOUND
       OR stored_map.manifest->>'schema' IS DISTINCT FROM 'company-os.diff-manifest/v1'
       OR stored_map.manifest->>'patch_digest' IS DISTINCT FROM p_patch_digest
       OR stored_map.manifest->>'manifest_digest' IS DISTINCT FROM stored_map.manifest_digest
       OR stored_map.review_map->>'schema' IS DISTINCT FROM 'company-os.review-map/v1'
       OR stored_map.review_map->>'authority' IS DISTINCT FROM 'intelligence_only'
       OR stored_map.review_map->>'projection_id' IS DISTINCT FROM stored_map.projection_id::text
       OR stored_map.review_map->>'review_artifact_id' IS DISTINCT FROM p_review_artifact_id::text
       OR stored_map.review_map->>'patch_digest' IS DISTINCT FROM p_patch_digest
       OR stored_map.review_map->>'manifest_digest' IS DISTINCT FROM stored_map.manifest_digest THEN
        RAISE EXCEPTION 'review delivery batch lacks its exact persisted map proof';
    END IF;
    IF public.company_review_delivery_payload_digest(
        p_review_artifact_id,p_review_map_id,p_patch_digest,p_map_digest,p_summary,
        p_findings,p_destination,p_connector) IS DISTINCT FROM p_payload_digest THEN
        RAISE EXCEPTION 'review delivery payload digest does not match its exact canonical fields';
    END IF;
    IF NOT EXISTS(
        SELECT 1 FROM public.company_connectors connector
        JOIN public.connector_accounts account
          ON account.company_id=connector.company_id
         AND account.provider=connector.provider_key
         AND account.id=(p_connector->>'account_id')::uuid
         AND account.account_ref=p_destination->>'account_ref' AND account.status='active'
        WHERE connector.company_id=p_company_id
          AND connector.id=(p_connector->>'connector_id')::uuid
          AND connector.connector_key=p_destination->>'connector_key'
          AND connector.provider_key=p_connector->>'provider'
          AND connector.status IN ('configured','active')
          AND connector.policy @> '{"review_delivery_enabled":true}'::jsonb) THEN
        RAISE EXCEPTION 'review delivery connector binding is not currently configured';
    END IF;
    IF (SELECT count(DISTINCT value->>'finding_outcome_id') FROM jsonb_array_elements(p_findings))
           <>jsonb_array_length(p_findings)
       OR (SELECT count(DISTINCT value->>'annotation_id') FROM jsonb_array_elements(p_findings))
           <>jsonb_array_length(p_findings) THEN
        RAISE EXCEPTION 'review delivery findings are not uniquely normalized';
    END IF;
    FOR finding IN SELECT value FROM jsonb_array_elements(p_findings) LOOP
        IF jsonb_typeof(finding)<>'object'
           OR NOT finding ?& ARRAY['finding_outcome_id','annotation_id','hunk_id','path','side','start_line','end_line','summary']
           OR finding-'finding_outcome_id'-'annotation_id'-'hunk_id'-'path'-'side'-'start_line'-'end_line'-'summary'<>'{}'::jsonb THEN
            RAISE EXCEPTION 'review delivery finding schema is not exact';
        END IF;
        v_start_line:=(finding->>'start_line')::integer;
        v_end_line:=(finding->>'end_line')::integer;
        SELECT value INTO hunk FROM jsonb_array_elements(stored_map.manifest->'hunks')
         WHERE value->>'id'=finding->>'hunk_id';
        IF hunk IS NULL THEN RAISE EXCEPTION 'review delivery finding references an invented hunk'; END IF;
        SELECT value INTO file FROM jsonb_array_elements(stored_map.manifest->'files')
         WHERE value->>'id'=hunk->>'file_id';
        IF file IS NULL OR file->>'display_path' IS DISTINCT FROM finding->>'path' THEN
            RAISE EXCEPTION 'review delivery finding path does not match its persisted hunk';
        END IF;
        old_start:=(hunk->>'old_start')::integer; old_count:=(hunk->>'old_count')::integer;
        new_start:=(hunk->>'new_start')::integer; new_count:=(hunk->>'new_count')::integer;
        IF v_start_line<=0 OR v_end_line<v_start_line
           OR (finding->>'side'='old' AND (old_count=0 OR v_start_line<old_start OR v_end_line>=old_start+old_count))
           OR (finding->>'side'='new' AND (new_count=0 OR v_start_line<new_start OR v_end_line>=new_start+new_count))
           OR finding->>'side' NOT IN ('old','new') THEN
            RAISE EXCEPTION 'review delivery finding range does not belong to its persisted hunk';
        END IF;
        IF finding->>'side'<>'new' OR NOT EXISTS(
            SELECT 1 FROM public.company_review_finding_outcomes outcome
            JOIN public.company_os_review_annotations annotation
              ON annotation.company_id=outcome.company_id AND annotation.id=outcome.annotation_id
             AND annotation.task_id=outcome.task_id AND annotation.run_id=outcome.run_id
             AND annotation.review_artifact_id=outcome.review_artifact_id
            WHERE outcome.company_id=p_company_id
              AND outcome.id=(finding->>'finding_outcome_id')::uuid
              AND outcome.annotation_id=(finding->>'annotation_id')::uuid
              AND outcome.task_id=p_task_id AND outcome.run_id=p_run_id
              AND outcome.review_artifact_id=p_review_artifact_id
              AND annotation.path=finding->>'path'
              AND annotation.start_line=v_start_line AND annotation.end_line=v_end_line
              AND annotation.body=finding->>'summary') THEN
            RAISE EXCEPTION 'review delivery finding does not exactly match its persisted annotation';
        END IF;
    END LOOP;
    INSERT INTO public.company_review_delivery_batches
       (company_id,task_id,run_id,review_artifact_id,review_map_id,patch_digest,map_digest,
        payload_digest,summary,findings,destination,connector,created_by)
    VALUES(p_company_id,p_task_id,p_run_id,p_review_artifact_id,p_review_map_id,p_patch_digest,
           p_map_digest,p_payload_digest,p_summary,p_findings,p_destination,p_connector,p_created_by)
    ON CONFLICT(company_id,review_artifact_id,payload_digest) DO NOTHING RETURNING id INTO batch_id;
    IF batch_id IS NULL THEN
        SELECT * INTO existing FROM public.company_review_delivery_batches batch
         WHERE batch.company_id=p_company_id AND batch.review_artifact_id=p_review_artifact_id
           AND batch.payload_digest=p_payload_digest;
        IF existing.id IS NULL OR ROW(existing.task_id,existing.run_id,existing.review_map_id,
             existing.patch_digest,existing.map_digest,existing.summary,existing.findings,
             existing.destination,existing.connector,existing.created_by)
           IS DISTINCT FROM ROW(p_task_id,p_run_id,p_review_map_id,p_patch_digest,p_map_digest,
             p_summary,p_findings,p_destination,p_connector,p_created_by) THEN
            RAISE EXCEPTION 'conflicting review delivery batch replay';
        END IF;
        batch_id:=existing.id;
    END IF;
    FOR finding IN SELECT value FROM jsonb_array_elements(p_findings) LOOP
        INSERT INTO public.company_review_delivery_batch_findings
           (company_id,delivery_batch_id,finding_outcome_id,annotation_id,task_id,run_id,
            review_artifact_id,hunk_id,path,side,start_line,end_line,summary)
        VALUES(p_company_id,batch_id,(finding->>'finding_outcome_id')::uuid,
           (finding->>'annotation_id')::uuid,p_task_id,p_run_id,p_review_artifact_id,
           finding->>'hunk_id',finding->>'path',finding->>'side',
           (finding->>'start_line')::integer,(finding->>'end_line')::integer,finding->>'summary')
        ON CONFLICT(company_id,delivery_batch_id,finding_outcome_id) DO NOTHING;
    END LOOP;
    IF NOT public.company_review_delivery_batch_complete(p_company_id,batch_id) THEN
        RAISE EXCEPTION 'review delivery batch normalization is incomplete';
    END IF;
    RETURN batch_id;
END $$;

CREATE OR REPLACE FUNCTION company_review_approve_delivery(
    p_company_id UUID,p_batch_id UUID,p_approval_key UUID,p_payload_digest TEXT,
    p_principal_token_id UUID,p_principal_token TEXT,p_actor TEXT,p_reason TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE approval_id UUID; existing RECORD;
BEGIN
    PERFORM public.company_review_assert_human_bearer(
        p_company_id,p_principal_token_id,p_principal_token,p_actor);
    IF p_reason IS NULL OR octet_length(btrim(p_reason)) NOT BETWEEN 1 AND 4096
       OR NOT public.company_review_delivery_batch_complete(p_company_id,p_batch_id) THEN
        RAISE EXCEPTION 'review delivery approval proof is invalid or incomplete';
    END IF;
    INSERT INTO public.company_review_delivery_approvals
       (company_id,delivery_batch_id,approval_key,payload_digest,
        approved_principal_token_id,reason,approved_by)
    VALUES(p_company_id,p_batch_id,p_approval_key,p_payload_digest,
           p_principal_token_id,p_reason,p_actor)
    ON CONFLICT(company_id,delivery_batch_id) DO NOTHING RETURNING id INTO approval_id;
    IF approval_id IS NULL THEN
        SELECT * INTO existing FROM public.company_review_delivery_approvals approval
         WHERE approval.company_id=p_company_id AND approval.delivery_batch_id=p_batch_id;
        IF existing.id IS NULL OR ROW(existing.approval_key,existing.payload_digest,
             existing.approved_principal_token_id,existing.reason,existing.approved_by)
           IS DISTINCT FROM ROW(p_approval_key,p_payload_digest,p_principal_token_id,p_reason,p_actor) THEN
            RAISE EXCEPTION 'review delivery batch already has a different immutable approval';
        END IF;
        approval_id:=existing.id;
    END IF;
    RETURN approval_id;
END $$;

CREATE OR REPLACE FUNCTION company_review_promote_policy_candidate(
    p_company_id UUID,p_candidate_id UUID,p_decision_key UUID,p_principal_token_id UUID,
    p_principal_token TEXT,p_actor TEXT,p_reason TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE previous UUID; event_id UUID; next_version BIGINT;
    replay public.company_review_policy_version_events%ROWTYPE;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(p_company_id::text||':review-policy',0));
    PERFORM public.company_review_assert_human_bearer(
        p_company_id,p_principal_token_id,p_principal_token,p_actor);
    IF p_decision_key='00000000-0000-0000-0000-000000000000'::uuid
       OR p_reason IS NULL OR octet_length(btrim(p_reason)) NOT BETWEEN 1 AND 4096
       OR NOT EXISTS(SELECT 1 FROM public.company_review_policy_candidates candidate
                      WHERE candidate.company_id=p_company_id AND candidate.id=p_candidate_id
                        AND candidate.eligible) THEN
        RAISE EXCEPTION 'review policy candidate is missing, unsupported, or failed held-out gates';
    END IF;
    SELECT * INTO replay FROM public.company_review_policy_version_events event
     WHERE event.company_id=p_company_id AND event.decision_key=p_decision_key;
    IF replay.id IS NOT NULL THEN
        IF replay.decision<>'promoted' OR replay.candidate_id<>p_candidate_id
           OR replay.decided_principal_token_id<>p_principal_token_id
           OR replay.decided_by<>p_actor OR replay.reason<>p_reason
           OR replay.reverses_event_id IS NOT NULL THEN
            RAISE EXCEPTION 'review policy decision key owns a different immutable decision';
        END IF;
        RETURN replay.id;
    END IF;
    SELECT active_candidate_id INTO previous FROM public.company_review_policy_version_events
     WHERE company_id=p_company_id ORDER BY version DESC LIMIT 1;
    IF previous=p_candidate_id THEN RAISE EXCEPTION 'review policy candidate is already the active version'; END IF;
    SELECT COALESCE(max(version),0)+1 INTO next_version
      FROM public.company_review_policy_version_events WHERE company_id=p_company_id;
    INSERT INTO public.company_review_policy_version_events
       (company_id,version,decision_key,decision,candidate_id,previous_active_candidate_id,
        active_candidate_id,decided_principal_token_id,decided_by,reason)
    VALUES(p_company_id,next_version,p_decision_key,'promoted',p_candidate_id,previous,p_candidate_id,
           p_principal_token_id,p_actor,p_reason) RETURNING id INTO event_id;
    RETURN event_id;
END $$;

CREATE OR REPLACE FUNCTION company_review_rollback_policy_promotion(
    p_company_id UUID,p_promotion_event_id UUID,p_candidate_id UUID,p_decision_key UUID,
    p_principal_token_id UUID,
    p_principal_token TEXT,p_actor TEXT,p_reason TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE current_event public.company_review_policy_version_events%ROWTYPE;
    replay public.company_review_policy_version_events%ROWTYPE;
    event_id UUID; next_version BIGINT;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(p_company_id::text||':review-policy',0));
    PERFORM public.company_review_assert_human_bearer(
        p_company_id,p_principal_token_id,p_principal_token,p_actor);
    IF p_decision_key='00000000-0000-0000-0000-000000000000'::uuid
       OR p_reason IS NULL OR octet_length(btrim(p_reason)) NOT BETWEEN 1 AND 4096 THEN
        RAISE EXCEPTION 'review policy rollback reason is invalid';
    END IF;
    SELECT * INTO replay FROM public.company_review_policy_version_events event
     WHERE event.company_id=p_company_id AND event.decision_key=p_decision_key;
    IF replay.id IS NOT NULL THEN
        IF replay.decision<>'rolled_back' OR replay.candidate_id<>p_candidate_id
           OR replay.reverses_event_id<>p_promotion_event_id
           OR replay.decided_principal_token_id<>p_principal_token_id
           OR replay.decided_by<>p_actor OR replay.reason<>p_reason THEN
            RAISE EXCEPTION 'review policy decision key owns a different immutable decision';
        END IF;
        RETURN replay.id;
    END IF;
    SELECT * INTO current_event FROM public.company_review_policy_version_events
     WHERE company_id=p_company_id ORDER BY version DESC LIMIT 1;
    IF current_event.id IS NULL OR current_event.id<>p_promotion_event_id
       OR current_event.candidate_id<>p_candidate_id
       OR current_event.decision<>'promoted' THEN
        RAISE EXCEPTION 'only the currently active review policy promotion can be rolled back';
    END IF;
    SELECT COALESCE(max(version),0)+1 INTO next_version
      FROM public.company_review_policy_version_events WHERE company_id=p_company_id;
    INSERT INTO public.company_review_policy_version_events
       (company_id,version,decision_key,decision,candidate_id,previous_active_candidate_id,
        active_candidate_id,reverses_event_id,decided_principal_token_id,decided_by,reason)
    VALUES(p_company_id,next_version,p_decision_key,'rolled_back',current_event.candidate_id,
           current_event.previous_active_candidate_id,current_event.previous_active_candidate_id,
           current_event.id,p_principal_token_id,p_actor,p_reason) RETURNING id INTO event_id;
    RETURN event_id;
END $$;

CREATE OR REPLACE FUNCTION company_review_promote_finding_task(
    p_company_id UUID,p_batch_id UUID,p_finding_outcome_id UUID,p_promotion_key UUID,
    p_principal_token_id UUID,p_principal_token TEXT,p_actor TEXT,p_reason TEXT)
RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE finding RECORD; latest_event public.company_review_delivery_sync_events%ROWTYPE;
    existing RECORD; task_id UUID; display_number INTEGER;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(p_company_id::text||':'||p_batch_id::text,0));
    PERFORM public.company_review_assert_human_bearer(
        p_company_id,p_principal_token_id,p_principal_token,p_actor);
    IF p_reason IS NULL OR octet_length(btrim(p_reason)) NOT BETWEEN 1 AND 4096 THEN
        RAISE EXCEPTION 'review finding task promotion reason is invalid';
    END IF;
    SELECT * INTO existing FROM public.company_review_task_promotions promotion
     WHERE promotion.company_id=p_company_id AND promotion.promotion_key=p_promotion_key;
    IF existing.id IS NOT NULL THEN
        IF ROW(existing.delivery_batch_id,existing.finding_outcome_id,
               existing.promoted_principal_token_id,existing.promoted_by,existing.reason)
           IS DISTINCT FROM ROW(p_batch_id,p_finding_outcome_id,
               p_principal_token_id,p_actor,p_reason) THEN
            RAISE EXCEPTION 'task promotion key already owns a different finding or decision';
        END IF;
        RETURN existing.task_id;
    END IF;
    SELECT normalized.*,batch.summary batch_summary INTO finding
      FROM public.company_review_delivery_batch_findings normalized
      JOIN public.company_review_delivery_batches batch
        ON batch.company_id=normalized.company_id AND batch.id=normalized.delivery_batch_id
     WHERE normalized.company_id=p_company_id AND normalized.delivery_batch_id=p_batch_id
       AND normalized.finding_outcome_id=p_finding_outcome_id;
    SELECT event.* INTO latest_event FROM public.company_review_delivery_sync_events event
     WHERE event.company_id=p_company_id AND event.delivery_batch_id=p_batch_id
       AND event.finding_outcome_id=p_finding_outcome_id
     ORDER BY event.created_at DESC,event.id DESC LIMIT 1;
    IF finding.finding_outcome_id IS NULL OR latest_event.id IS NULL OR latest_event.resolved
       OR NOT EXISTS(SELECT 1 FROM public.company_review_finding_outcomes outcome
                      WHERE outcome.company_id=p_company_id AND outcome.id=p_finding_outcome_id
                        AND outcome.outcome IN ('accepted','disputed'))
       OR EXISTS(SELECT 1 FROM public.company_review_delivery_sync_claims claim
                  WHERE claim.company_id=p_company_id AND claim.delivery_batch_id=p_batch_id
                    AND claim.status='claimed' AND claim.lease_expires_at>clock_timestamp()
                    AND claim.claimed_at>=latest_event.created_at) THEN
        RAISE EXCEPTION 'review task promotion requires the latest settled unresolved finding';
    END IF;
    SELECT COALESCE(max(tasks.display_number),0)+1 INTO display_number
      FROM public.tasks WHERE company_id=p_company_id;
    INSERT INTO public.tasks
       (company_id,title,specification,display_number,priority,workspace_attachment_paths,capability_refs)
    VALUES(p_company_id,'Review follow-up: '||finding.summary,
       'Explicitly promoted unresolved review finding. Reason: '||p_reason||E'\nArtifact: '||
       finding.review_artifact_id::text||E'\nHunk: '||finding.hunk_id||E'\nPath: '||
       finding.path||':'||finding.start_line::text||'-'||finding.end_line::text,
       display_number,0,'[]'::jsonb,
       jsonb_build_array(jsonb_build_object('kind','review_finding','ref',p_finding_outcome_id::text,'role','source')))
    RETURNING id INTO task_id;
    INSERT INTO public.company_review_task_promotions
       (company_id,delivery_batch_id,finding_outcome_id,promotion_key,task_id,
        promoted_principal_token_id,promoted_by,reason)
    VALUES(p_company_id,p_batch_id,p_finding_outcome_id,p_promotion_key,task_id,
           p_principal_token_id,p_actor,p_reason);
    RETURN task_id;
END $$;

ALTER FUNCTION company_review_direct_dml_guard() OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_human_authority_insert_guard() OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_revoke_human_authority(UUID,UUID,TEXT,TEXT,JSONB) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_revoke_authority_on_token_change() OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_revoke_authority_on_agent_change() OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_revoke_authority_on_binding_change() OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_revoke_authority_on_role_change() OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_live_human_owner_admin(UUID,UUID,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_assert_human_bearer(UUID,UUID,TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_payload_frame(TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_jsonb_digest(JSONB) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_text_is_bounded(TEXT,INTEGER) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_assert_map_semantics(JSONB,JSONB) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_persist_map(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,JSONB,JSONB) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_persist_policy_candidate(UUID,JSONB,UUID[],JSONB,INTEGER,UUID[],UUID[],BOOLEAN,TEXT[],UUID,TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_delivery_payload_digest(UUID,UUID,TEXT,TEXT,TEXT,JSONB,JSONB,JSONB) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_create_delivery_batch(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT,JSONB,JSONB,JSONB,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_approve_delivery(UUID,UUID,UUID,TEXT,UUID,TEXT,TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_promote_policy_candidate(UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_rollback_policy_promotion(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_review_promote_finding_task(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION company_vcs_broker_record_review_manifest(TEXT,UUID,UUID,TEXT,JSONB) OWNER TO hsm_vcs_ledger_owner;
ALTER TABLE company_review_human_authority_revocations OWNER TO hsm_review_ledger_owner;

GRANT SELECT ON company_review_human_authorities,company_review_human_authority_revocations,
    company_principal_tokens,company_agents,
    user_identities,company_role_bindings,company_roles,company_review_artifact_manifests,
    company_review_maps,company_review_intelligence_projections,
    company_review_finding_outcomes,company_review_policy_candidates,company_review_policy_version_events,
    company_os_review_annotations,company_connectors,connector_accounts,
    company_review_delivery_batches,company_review_delivery_batch_findings,
    company_review_delivery_approvals,company_review_delivery_sync_claims,
    company_review_delivery_sync_events,company_review_task_promotions,tasks
    TO hsm_review_ledger_owner;
GRANT INSERT ON company_review_delivery_batches,company_review_delivery_batch_findings,
    company_review_delivery_approvals,company_review_policy_version_events,
    company_review_task_promotions,company_review_maps,company_review_policy_candidates,
    company_review_human_authority_revocations,tasks
    TO hsm_review_ledger_owner;
GRANT UPDATE(generation_status,change_summary,change_type,blast_radius,completed_at)
    ON company_review_intelligence_projections TO hsm_review_ledger_owner;
GRANT SELECT,INSERT ON company_review_artifact_manifests TO hsm_vcs_ledger_owner;
GRANT EXECUTE ON FUNCTION company_review_live_human_owner_admin(UUID,UUID,TEXT)
    TO hsm_review_ledger_owner;
GRANT EXECUTE ON FUNCTION company_review_delivery_batch_complete(UUID,UUID)
    TO hsm_review_ledger_owner;

REVOKE ALL ON FUNCTION company_review_assert_human_bearer(UUID,UUID,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_human_authority_insert_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_revoke_human_authority(UUID,UUID,TEXT,TEXT,JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_revoke_authority_on_token_change() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_revoke_authority_on_agent_change() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_revoke_authority_on_binding_change() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_revoke_authority_on_role_change() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_jsonb_digest(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_text_is_bounded(TEXT,INTEGER) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_assert_map_semantics(JSONB,JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_persist_map(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,JSONB,JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_persist_policy_candidate(UUID,JSONB,UUID[],JSONB,INTEGER,UUID[],UUID[],BOOLEAN,TEXT[],UUID,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_create_delivery_batch(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT,JSONB,JSONB,JSONB,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_approve_delivery(UUID,UUID,UUID,TEXT,UUID,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_promote_policy_candidate(UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_rollback_policy_promotion(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_review_promote_finding_task(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_record_review_manifest(TEXT,UUID,UUID,TEXT,JSONB) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_record_review_manifest(TEXT,UUID,UUID,TEXT,JSONB) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_review_jsonb_digest(JSONB) TO hsm_company_runtime,hsm_company_readonly;
GRANT EXECUTE ON FUNCTION company_review_persist_map(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,JSONB,JSONB) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_review_persist_policy_candidate(UUID,JSONB,UUID[],JSONB,INTEGER,UUID[],UUID[],BOOLEAN,TEXT[],UUID,TEXT,TEXT) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_review_create_delivery_batch(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT,JSONB,JSONB,JSONB,TEXT) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_review_approve_delivery(UUID,UUID,UUID,TEXT,UUID,TEXT,TEXT,TEXT) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_review_promote_policy_candidate(UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_review_rollback_policy_promotion(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_review_promote_finding_task(UUID,UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT) TO hsm_company_runtime;

REVOKE ALL ON company_review_human_authorities,company_review_human_authority_revocations,
    company_review_artifact_manifests,
    company_review_delivery_batches,
    company_review_delivery_approvals,company_review_delivery_batch_findings,company_review_delivery_attempts,
    company_review_delivery_receipts,company_review_delivery_sync_claims,
    company_review_delivery_sync_events,company_review_task_promotions FROM PUBLIC;
REVOKE INSERT,UPDATE,DELETE ON company_roles,company_role_bindings,user_identities,
    company_review_human_authorities,company_review_human_authority_revocations
    FROM hsm_company_runtime;
REVOKE INSERT ON company_review_delivery_batches,company_review_delivery_batch_findings,
    company_review_delivery_approvals,company_review_task_promotions,
    company_review_policy_candidates,company_review_policy_version_events,
    company_review_maps FROM hsm_company_runtime;
GRANT INSERT(company_id,provider,provider_user_id,display_name,email,avatar_url,metadata)
    ON user_identities TO hsm_company_runtime;
GRANT UPDATE(display_name,email,avatar_url,metadata,updated_at)
    ON user_identities TO hsm_company_runtime;
GRANT SELECT ON company_review_human_authorities,company_review_human_authority_revocations,
    company_review_artifact_manifests
    TO hsm_company_runtime,hsm_company_readonly;
GRANT SELECT ON company_review_delivery_batches,company_review_delivery_approvals,
    company_review_delivery_batch_findings,company_review_task_promotions TO hsm_company_runtime;
GRANT SELECT,INSERT ON company_review_delivery_attempts,company_review_delivery_receipts,
    company_review_delivery_sync_claims,company_review_delivery_sync_events
    TO hsm_company_runtime;
GRANT UPDATE(status,error,lease_expires_at,lease_generation,started_at,completed_at)
    ON company_review_delivery_attempts TO hsm_company_runtime;
GRANT UPDATE(status,error,fence_generation,lease_expires_at,claimed_by,claimed_at,completed_at)
    ON company_review_delivery_sync_claims TO hsm_company_runtime;
GRANT SELECT ON company_review_delivery_batches,company_review_delivery_approvals,
    company_review_delivery_batch_findings,company_review_delivery_attempts,company_review_delivery_receipts,
    company_review_delivery_sync_claims,company_review_delivery_sync_events,
    company_review_task_promotions TO hsm_company_readonly;
