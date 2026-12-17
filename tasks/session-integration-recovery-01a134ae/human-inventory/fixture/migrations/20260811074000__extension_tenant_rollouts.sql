-- Tenant-scoped admission and rollout ledger for universal extensions.
-- Global `company_extensions.status='trusted'` remains necessary but is never
-- sufficient: this projection supplies tenant enablement/canary/quarantine
-- truth to provider resolution without rewriting rollout history.

CREATE TABLE company_extension_tenant_rollouts (
    rollout_id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id                 UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    extension_row_id           UUID NOT NULL,
    extension_id               TEXT NOT NULL,
    extension_version          TEXT NOT NULL,
    status                     TEXT NOT NULL DEFAULT 'admitted',
    state_version              BIGINT NOT NULL DEFAULT 1,
    admitted_manifest_hash     TEXT NOT NULL,
    admitted_generation_epoch BIGINT NOT NULL,
    conformance_suite          TEXT NOT NULL,
    conformance_digest         TEXT NOT NULL,
    conformance_passed_at      TIMESTAMPTZ NOT NULL,
    conformance_expires_at     TIMESTAMPTZ NOT NULL,
    canary_traffic_bps         INTEGER,
    canary_cohort_digest       TEXT,
    canary_started_at          TIMESTAMPTZ,
    canary_ends_at             TIMESTAMPTZ,
    predecessor_extension_row_id UUID,
    latest_receipt_id          UUID NOT NULL,
    created_at                 TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at                 TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_extension_rollout_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_rollout_predecessor_fk
        FOREIGN KEY (predecessor_extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_rollout_receipt_fk
        FOREIGN KEY (company_id, latest_receipt_id)
        REFERENCES governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT uq_company_extension_rollout_version
        UNIQUE (company_id, extension_row_id),
    CONSTRAINT uq_company_extension_rollout_identity
        UNIQUE (company_id, rollout_id),
    CONSTRAINT company_extension_rollout_status_chk CHECK (
        status IN ('admitted','canary','active','superseded','quarantined','disabled')
    ),
    CONSTRAINT company_extension_rollout_identity_chk CHECK (
        extension_id ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        AND char_length(btrim(extension_version)) BETWEEN 1 AND 256
        AND admitted_manifest_hash ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND admitted_generation_epoch >= 0
        AND conformance_suite ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        AND conformance_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND conformance_expires_at > conformance_passed_at
        AND state_version >= 1
    ),
    CONSTRAINT company_extension_rollout_canary_shape_chk CHECK (
        (status = 'canary'
         AND canary_traffic_bps BETWEEN 1 AND 9999
         AND canary_cohort_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
         AND canary_started_at IS NOT NULL
         AND canary_ends_at > canary_started_at)
        OR
        (status <> 'canary'
         AND canary_traffic_bps IS NULL
         AND canary_cohort_digest IS NULL
         AND canary_started_at IS NULL
         AND canary_ends_at IS NULL)
    )
);

CREATE UNIQUE INDEX uq_company_extension_rollout_one_active
    ON company_extension_tenant_rollouts(company_id, extension_id)
    WHERE status = 'active';

CREATE UNIQUE INDEX uq_company_extension_rollout_one_canary
    ON company_extension_tenant_rollouts(company_id, extension_id)
    WHERE status = 'canary';

CREATE INDEX idx_company_extension_rollout_resolution
    ON company_extension_tenant_rollouts(company_id, extension_id, status, updated_at DESC);

CREATE TABLE company_extension_tenant_rollout_events (
    event_id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id                 UUID NOT NULL,
    rollout_id                 UUID NOT NULL,
    sequence                   BIGINT NOT NULL,
    extension_row_id           UUID NOT NULL,
    extension_id               TEXT NOT NULL,
    extension_version          TEXT NOT NULL,
    from_status                TEXT,
    to_status                  TEXT NOT NULL,
    admitted_manifest_hash     TEXT NOT NULL,
    admitted_generation_epoch BIGINT NOT NULL,
    conformance_suite          TEXT NOT NULL,
    conformance_digest         TEXT NOT NULL,
    conformance_passed_at      TIMESTAMPTZ NOT NULL,
    conformance_expires_at     TIMESTAMPTZ NOT NULL,
    canary_traffic_bps         INTEGER,
    canary_cohort_digest       TEXT,
    canary_started_at          TIMESTAMPTZ,
    canary_ends_at             TIMESTAMPTZ,
    predecessor_extension_row_id UUID,
    receipt_id                 UUID NOT NULL,
    actor                      TEXT NOT NULL,
    reason                     TEXT NOT NULL,
    occurred_at                TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_extension_rollout_event_rollout_fk
        FOREIGN KEY (company_id, rollout_id)
        REFERENCES company_extension_tenant_rollouts(company_id, rollout_id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_rollout_event_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_rollout_event_receipt_fk
        FOREIGN KEY (company_id, receipt_id)
        REFERENCES governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT uq_company_extension_rollout_event_sequence
        UNIQUE (company_id, rollout_id, sequence),
    CONSTRAINT company_extension_rollout_event_shape_chk CHECK (
        sequence >= 1
        AND char_length(btrim(actor)) BETWEEN 1 AND 256
        AND char_length(btrim(reason)) BETWEEN 1 AND 2048
        AND to_status IN ('admitted','canary','active','superseded','quarantined','disabled')
        AND (from_status IS NULL OR from_status IN (
            'admitted','canary','active','superseded','quarantined','disabled'
        ))
    )
);

CREATE OR REPLACE FUNCTION company_extension_rollout_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    extension_row RECORD;
    predecessor_row RECORD;
    expected_action TEXT;
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'extension rollout projections cannot be deleted';
    END IF;

    SELECT extension_id, version, manifest_hash, generation_epoch, status
      INTO extension_row
      FROM company_extensions
     WHERE id=NEW.extension_row_id AND company_id=NEW.company_id
     FOR SHARE;
    IF NOT FOUND
       OR extension_row.extension_id <> NEW.extension_id
       OR extension_row.version <> NEW.extension_version
       OR extension_row.manifest_hash <> NEW.admitted_manifest_hash THEN
        RAISE EXCEPTION 'extension rollout identity does not match the canonical registry';
    END IF;

    IF NEW.status IN ('admitted','canary','active') THEN
        IF extension_row.status <> 'trusted'
           OR extension_row.generation_epoch <> NEW.admitted_generation_epoch THEN
            RAISE EXCEPTION 'extension rollout requires current globally trusted authority';
        END IF;
        IF NEW.conformance_expires_at <= clock_timestamp() THEN
            RAISE EXCEPTION 'extension rollout conformance evidence is expired';
        END IF;
    END IF;
    IF NEW.status = 'canary' AND NEW.canary_ends_at <= clock_timestamp() THEN
        RAISE EXCEPTION 'extension rollout canary window is already expired';
    END IF;

    IF NEW.predecessor_extension_row_id IS NOT NULL THEN
        SELECT extension_id INTO predecessor_row
          FROM company_extensions
         WHERE id=NEW.predecessor_extension_row_id AND company_id=NEW.company_id;
        IF NOT FOUND OR predecessor_row.extension_id <> NEW.extension_id THEN
            RAISE EXCEPTION 'extension rollout predecessor must be the same tenant extension';
        END IF;
    END IF;

    IF TG_OP = 'INSERT' THEN
        IF NEW.status <> 'admitted' OR NEW.state_version <> 1 THEN
            RAISE EXCEPTION 'extension rollout must begin admitted at version 1';
        END IF;
    ELSE
        IF NEW.company_id <> OLD.company_id
           OR NEW.rollout_id <> OLD.rollout_id
           OR NEW.extension_row_id <> OLD.extension_row_id
           OR NEW.extension_id <> OLD.extension_id
           OR NEW.extension_version <> OLD.extension_version
           OR NEW.created_at <> OLD.created_at THEN
            RAISE EXCEPTION 'extension rollout identity is immutable';
        END IF;
        IF NEW.state_version <> OLD.state_version + 1 THEN
            RAISE EXCEPTION 'extension rollout state version must advance exactly once';
        END IF;
        IF NOT (
            (OLD.status='admitted' AND NEW.status IN ('canary','active','quarantined','disabled'))
            OR (OLD.status='canary' AND NEW.status IN ('active','quarantined','disabled'))
            OR (OLD.status='active' AND NEW.status IN ('superseded','quarantined','disabled'))
            OR (OLD.status='superseded' AND NEW.status IN ('active','quarantined','disabled'))
            OR (OLD.status IN ('quarantined','disabled') AND NEW.status='admitted')
        ) THEN
            RAISE EXCEPTION 'invalid extension rollout transition from % to %', OLD.status, NEW.status;
        END IF;
        IF NEW.latest_receipt_id = OLD.latest_receipt_id THEN
            RAISE EXCEPTION 'extension rollout transition requires a new governance receipt';
        END IF;
        NEW.updated_at := clock_timestamp();
    END IF;

    expected_action := 'extension_rollout_' || NEW.status;
    IF NOT EXISTS (
        SELECT 1 FROM governance_events_stored receipt
         WHERE receipt.company_id=NEW.company_id
           AND receipt.id=NEW.latest_receipt_id
           AND receipt.action=expected_action
           AND receipt.subject_type='company_extension_rollout'
           AND receipt.subject_id=NEW.rollout_id::text
           AND receipt.origin='system'
    ) THEN
        RAISE EXCEPTION 'extension rollout transition requires its matching system receipt';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_extension_rollout_guard
BEFORE INSERT OR UPDATE OR DELETE ON company_extension_tenant_rollouts
FOR EACH ROW EXECUTE FUNCTION company_extension_rollout_guard();

CREATE OR REPLACE FUNCTION company_extension_rollout_event_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_status TEXT;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'extension rollout events are append-only';
    END IF;
    SELECT to_status INTO previous_status
      FROM company_extension_tenant_rollout_events
     WHERE company_id=NEW.company_id AND rollout_id=NEW.rollout_id
     ORDER BY sequence DESC LIMIT 1 FOR UPDATE;
    IF previous_status IS NULL THEN
        IF NEW.sequence <> 1 OR NEW.from_status IS NOT NULL OR NEW.to_status <> 'admitted' THEN
            RAISE EXCEPTION 'first extension rollout event must admit version 1';
        END IF;
    ELSE
        IF NEW.from_status <> previous_status THEN
            RAISE EXCEPTION 'extension rollout event source does not match prior state';
        END IF;
        IF NEW.sequence <> (
            SELECT max(sequence)+1 FROM company_extension_tenant_rollout_events
             WHERE company_id=NEW.company_id AND rollout_id=NEW.rollout_id
        ) THEN
            RAISE EXCEPTION 'extension rollout event sequence must be contiguous';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_extension_rollout_event_guard
BEFORE INSERT OR UPDATE OR DELETE ON company_extension_tenant_rollout_events
FOR EACH ROW EXECUTE FUNCTION company_extension_rollout_event_guard();

CREATE OR REPLACE FUNCTION company_extension_rollout_requires_event()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM company_extension_tenant_rollout_events event
         WHERE event.company_id=NEW.company_id
           AND event.rollout_id=NEW.rollout_id
           AND event.sequence=NEW.state_version
           AND event.extension_row_id=NEW.extension_row_id
           AND event.to_status=NEW.status
           AND event.receipt_id=NEW.latest_receipt_id
           AND event.admitted_manifest_hash=NEW.admitted_manifest_hash
           AND event.admitted_generation_epoch=NEW.admitted_generation_epoch
           AND event.conformance_suite=NEW.conformance_suite
           AND event.conformance_digest=NEW.conformance_digest
           AND event.conformance_passed_at=NEW.conformance_passed_at
           AND event.conformance_expires_at=NEW.conformance_expires_at
           AND event.canary_traffic_bps IS NOT DISTINCT FROM NEW.canary_traffic_bps
           AND event.canary_cohort_digest IS NOT DISTINCT FROM NEW.canary_cohort_digest
           AND event.canary_started_at IS NOT DISTINCT FROM NEW.canary_started_at
           AND event.canary_ends_at IS NOT DISTINCT FROM NEW.canary_ends_at
           AND event.predecessor_extension_row_id IS NOT DISTINCT FROM NEW.predecessor_extension_row_id
    ) THEN
        RAISE EXCEPTION 'extension rollout projection has no matching append-only event';
    END IF;
    RETURN NULL;
END;
$$;

CREATE CONSTRAINT TRIGGER trg_company_extension_rollout_requires_event
AFTER INSERT OR UPDATE ON company_extension_tenant_rollouts
DEFERRABLE INITIALLY DEFERRED
FOR EACH ROW EXECUTE FUNCTION company_extension_rollout_requires_event();

REVOKE ALL ON company_extension_tenant_rollouts,
              company_extension_tenant_rollout_events FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON company_extension_tenant_rollouts TO hsm_company_runtime;
GRANT SELECT, INSERT ON company_extension_tenant_rollout_events TO hsm_company_runtime;
GRANT ALL ON company_extension_tenant_rollouts,
             company_extension_tenant_rollout_events TO hsm_admin;
