-- Authoritative, tenant-scoped inputs for universal-extension provider
-- resolution. Callers submit resolution intent only; these host-owned
-- projections and their append-only events supply policy, health, residency,
-- negotiated features, quality, cost, preferences, and denials.

CREATE TABLE company_extension_provider_policies (
    company_id       UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    capability       TEXT NOT NULL,
    state_version    BIGINT NOT NULL DEFAULT 1,
    constraints      JSONB NOT NULL,
    policy_digest    TEXT NOT NULL,
    latest_receipt_id UUID NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, capability),
    CONSTRAINT extension_provider_policy_receipt_fk
        FOREIGN KEY (company_id, latest_receipt_id)
        REFERENCES governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT extension_provider_policy_shape_chk CHECK (
        capability ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        AND state_version >= 1
        AND jsonb_typeof(constraints) = 'object'
        AND policy_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
    )
);

CREATE TABLE company_extension_provider_policy_events (
    event_id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL,
    capability        TEXT NOT NULL,
    sequence          BIGINT NOT NULL,
    constraints       JSONB NOT NULL,
    policy_digest     TEXT NOT NULL,
    receipt_id        UUID NOT NULL,
    actor             TEXT NOT NULL,
    reason            TEXT NOT NULL,
    occurred_at       TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, capability, sequence),
    CONSTRAINT extension_provider_policy_event_projection_fk
        FOREIGN KEY (company_id, capability)
        REFERENCES company_extension_provider_policies(company_id, capability)
        DEFERRABLE INITIALLY DEFERRED,
    CONSTRAINT extension_provider_policy_event_receipt_fk
        FOREIGN KEY (company_id, receipt_id)
        REFERENCES governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT extension_provider_policy_event_shape_chk CHECK (
        sequence >= 1
        AND jsonb_typeof(constraints) = 'object'
        AND policy_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND char_length(btrim(actor)) BETWEEN 1 AND 256
        AND char_length(btrim(reason)) BETWEEN 1 AND 2048
    )
);

CREATE TABLE company_extension_provider_authority (
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    extension_row_id    UUID NOT NULL,
    capability          TEXT NOT NULL,
    state_version       BIGINT NOT NULL DEFAULT 1,
    effect              TEXT NOT NULL,
    resource_scopes     JSONB NOT NULL,
    residency           TEXT NOT NULL,
    health_status       TEXT NOT NULL,
    health_observed_at  TIMESTAMPTZ NOT NULL,
    negotiated_features JSONB NOT NULL,
    policy_denials      JSONB NOT NULL DEFAULT '[]'::jsonb,
    tenant_preference_rank INTEGER NOT NULL,
    quality_millis      INTEGER NOT NULL,
    estimated_cost_microunits BIGINT NOT NULL,
    latest_receipt_id   UUID NOT NULL,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, extension_row_id, capability),
    CONSTRAINT extension_provider_authority_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE RESTRICT,
    CONSTRAINT extension_provider_authority_receipt_fk
        FOREIGN KEY (company_id, latest_receipt_id)
        REFERENCES governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT extension_provider_authority_shape_chk CHECK (
        capability ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        AND state_version >= 1
        AND effect IN ('pure','read_only','local_artifact','database_mutation',
                       'workspace_mutation','external_mutation','financial_effect',
                       'communication_effect','identity_or_permission_change',
                       'destructive_effect')
        AND jsonb_typeof(resource_scopes) = 'array'
        AND jsonb_array_length(resource_scopes) > 0
        AND residency ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        AND health_status IN ('healthy','degraded','unhealthy','unknown')
        AND jsonb_typeof(negotiated_features) = 'object'
        AND jsonb_typeof(policy_denials) = 'array'
        AND tenant_preference_rank >= 0
        AND quality_millis BETWEEN 0 AND 1000
        AND estimated_cost_microunits BETWEEN 0 AND 9007199254740991
    )
);

CREATE TABLE company_extension_provider_authority_events (
    event_id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL,
    extension_row_id  UUID NOT NULL,
    capability        TEXT NOT NULL,
    sequence          BIGINT NOT NULL,
    snapshot          JSONB NOT NULL,
    receipt_id        UUID NOT NULL,
    actor             TEXT NOT NULL,
    reason            TEXT NOT NULL,
    occurred_at       TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, extension_row_id, capability, sequence),
    CONSTRAINT extension_provider_authority_event_projection_fk
        FOREIGN KEY (company_id, extension_row_id, capability)
        REFERENCES company_extension_provider_authority(company_id, extension_row_id, capability)
        DEFERRABLE INITIALLY DEFERRED,
    CONSTRAINT extension_provider_authority_event_receipt_fk
        FOREIGN KEY (company_id, receipt_id)
        REFERENCES governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT extension_provider_authority_event_shape_chk CHECK (
        sequence >= 1 AND jsonb_typeof(snapshot) = 'object'
        AND char_length(btrim(actor)) BETWEEN 1 AND 256
        AND char_length(btrim(reason)) BETWEEN 1 AND 2048
    )
);

CREATE OR REPLACE FUNCTION company_extension_provider_projection_guard()
RETURNS TRIGGER LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
DECLARE expected_action TEXT; expected_subject_type TEXT; expected_subject_id TEXT;
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'extension provider authority projections cannot be deleted';
    END IF;
    IF TG_OP = 'UPDATE' THEN
        IF NEW.company_id <> OLD.company_id OR NEW.capability <> OLD.capability
           OR NEW.created_at <> OLD.created_at OR NEW.state_version <> OLD.state_version + 1 THEN
            RAISE EXCEPTION 'extension provider authority identity is immutable and version must advance once';
        END IF;
        IF TG_TABLE_NAME = 'company_extension_provider_authority'
           AND to_jsonb(NEW)->>'extension_row_id' <> to_jsonb(OLD)->>'extension_row_id' THEN
            RAISE EXCEPTION 'extension provider authority extension identity is immutable';
        END IF;
        NEW.updated_at := clock_timestamp();
    ELSIF NEW.state_version <> 1 THEN
        RAISE EXCEPTION 'extension provider authority must begin at version 1';
    END IF;
    IF TG_TABLE_NAME = 'company_extension_provider_policies' THEN
        expected_action := 'extension_provider_policy_recorded';
        expected_subject_type := 'extension_provider_policy';
        expected_subject_id := NEW.capability;
    ELSE
        expected_action := 'extension_provider_authority_recorded';
        expected_subject_type := 'extension_provider_authority';
        expected_subject_id := to_jsonb(NEW)->>'extension_row_id' || ':' || NEW.capability;
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM governance_events_stored receipt
         WHERE receipt.company_id=NEW.company_id AND receipt.id=NEW.latest_receipt_id
           AND receipt.origin='system' AND receipt.action=expected_action
           AND receipt.subject_type=expected_subject_type
           AND receipt.subject_id=expected_subject_id
    ) THEN
        RAISE EXCEPTION 'extension provider authority requires a matching system receipt';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_extension_provider_policy_guard
BEFORE INSERT OR UPDATE OR DELETE ON company_extension_provider_policies
FOR EACH ROW EXECUTE FUNCTION company_extension_provider_projection_guard();
CREATE TRIGGER trg_extension_provider_authority_guard
BEFORE INSERT OR UPDATE OR DELETE ON company_extension_provider_authority
FOR EACH ROW EXECUTE FUNCTION company_extension_provider_projection_guard();

CREATE OR REPLACE FUNCTION company_extension_provider_policy_event_guard()
RETURNS TRIGGER LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
DECLARE prior_sequence BIGINT;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'extension provider authority events are append-only';
    END IF;
    SELECT sequence INTO prior_sequence
      FROM company_extension_provider_policy_events
     WHERE company_id=NEW.company_id AND capability=NEW.capability
     ORDER BY sequence DESC LIMIT 1 FOR UPDATE;
    IF NEW.sequence <> COALESCE(prior_sequence, 0) + 1 THEN
        RAISE EXCEPTION 'extension provider policy event sequence must be contiguous';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM governance_events_stored receipt
         WHERE receipt.company_id=NEW.company_id AND receipt.id=NEW.receipt_id
           AND receipt.origin='system' AND receipt.action='extension_provider_policy_recorded'
           AND receipt.subject_type='extension_provider_policy'
           AND receipt.subject_id=NEW.capability
    ) THEN
        RAISE EXCEPTION 'extension provider policy event requires its exact system receipt';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER trg_extension_provider_policy_event_guard
BEFORE INSERT OR UPDATE OR DELETE ON company_extension_provider_policy_events
FOR EACH ROW EXECUTE FUNCTION company_extension_provider_policy_event_guard();

CREATE OR REPLACE FUNCTION company_extension_provider_authority_event_guard()
RETURNS TRIGGER LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
DECLARE prior_sequence BIGINT;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'extension provider authority events are append-only';
    END IF;
    SELECT sequence INTO prior_sequence
      FROM company_extension_provider_authority_events
     WHERE company_id=NEW.company_id AND extension_row_id=NEW.extension_row_id
       AND capability=NEW.capability
     ORDER BY sequence DESC LIMIT 1 FOR UPDATE;
    IF NEW.sequence <> COALESCE(prior_sequence, 0) + 1 THEN
        RAISE EXCEPTION 'extension provider authority event sequence must be contiguous';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM governance_events_stored receipt
         WHERE receipt.company_id=NEW.company_id AND receipt.id=NEW.receipt_id
           AND receipt.origin='system' AND receipt.action='extension_provider_authority_recorded'
           AND receipt.subject_type='extension_provider_authority'
           AND receipt.subject_id=NEW.extension_row_id::text || ':' || NEW.capability
    ) THEN
        RAISE EXCEPTION 'extension provider authority event requires its exact system receipt';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER trg_extension_provider_authority_event_guard
BEFORE INSERT OR UPDATE OR DELETE ON company_extension_provider_authority_events
FOR EACH ROW EXECUTE FUNCTION company_extension_provider_authority_event_guard();

CREATE OR REPLACE FUNCTION company_extension_provider_projection_requires_event()
RETURNS TRIGGER LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_TABLE_NAME = 'company_extension_provider_policies' THEN
        IF NOT EXISTS (
            SELECT 1 FROM company_extension_provider_policy_events event
             WHERE event.company_id=NEW.company_id AND event.capability=NEW.capability
               AND event.sequence=NEW.state_version
               AND event.constraints=NEW.constraints AND event.policy_digest=NEW.policy_digest
               AND event.receipt_id=NEW.latest_receipt_id
        ) THEN
            RAISE EXCEPTION 'extension provider policy projection has no exact event';
        END IF;
    ELSE
        IF NOT EXISTS (
            SELECT 1 FROM company_extension_provider_authority_events event
             WHERE event.company_id=NEW.company_id
               AND event.extension_row_id=NEW.extension_row_id
               AND event.capability=NEW.capability AND event.sequence=NEW.state_version
               AND event.receipt_id=NEW.latest_receipt_id
               AND event.snapshot->>'effect'=NEW.effect
               AND event.snapshot->'resourceScopes'=NEW.resource_scopes
               AND event.snapshot->>'residency'=NEW.residency
               AND event.snapshot->>'healthStatus'=NEW.health_status
               AND (event.snapshot->>'healthObservedAt')::timestamptz=NEW.health_observed_at
               AND event.snapshot->'negotiatedFeatures'=NEW.negotiated_features
               AND event.snapshot->'policyDenials'=NEW.policy_denials
               AND (event.snapshot->>'tenantPreferenceRank')::integer=NEW.tenant_preference_rank
               AND (event.snapshot->>'qualityMillis')::integer=NEW.quality_millis
               AND (event.snapshot->>'estimatedCostMicrounits')::bigint=NEW.estimated_cost_microunits
        ) THEN
            RAISE EXCEPTION 'extension provider authority projection has no exact event';
        END IF;
    END IF;
    RETURN NULL;
END;
$$;
CREATE CONSTRAINT TRIGGER trg_extension_provider_policy_requires_event
AFTER INSERT OR UPDATE ON company_extension_provider_policies
DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
EXECUTE FUNCTION company_extension_provider_projection_requires_event();
CREATE CONSTRAINT TRIGGER trg_extension_provider_authority_requires_event
AFTER INSERT OR UPDATE ON company_extension_provider_authority
DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
EXECUTE FUNCTION company_extension_provider_projection_requires_event();

ALTER TABLE company_extension_provider_policies ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_extension_provider_policy_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_extension_provider_authority ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_extension_provider_authority_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_extension_provider_policies
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_extension_provider_policy_events
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_extension_provider_authority
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_extension_provider_authority_events
    USING (company_id = app_current_company_id()) WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON company_extension_provider_policies,
              company_extension_provider_policy_events,
              company_extension_provider_authority,
              company_extension_provider_authority_events FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON company_extension_provider_policies,
                                company_extension_provider_authority TO hsm_company_runtime;
GRANT SELECT, INSERT ON company_extension_provider_policy_events,
                        company_extension_provider_authority_events TO hsm_company_runtime;
GRANT ALL ON company_extension_provider_policies,
             company_extension_provider_policy_events,
             company_extension_provider_authority,
             company_extension_provider_authority_events TO hsm_admin;
REVOKE ALL ON FUNCTION company_extension_provider_projection_guard(),
                       company_extension_provider_policy_event_guard(),
                       company_extension_provider_authority_event_guard(),
                       company_extension_provider_projection_requires_event() FROM PUBLIC;
