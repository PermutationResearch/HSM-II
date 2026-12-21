-- Company-scoped adoption and validation ledger for capabilities translated
-- from the pinned Awesome DSH Plugin catalog. This ledger references native
-- Company OS execution authorities; it never stores or activates plugin code.

CREATE OR REPLACE FUNCTION company_dsh_text_array_is_valid(p_value JSONB)
RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
AS $$
    SELECT CASE WHEN jsonb_typeof(p_value) <> 'array' THEN FALSE ELSE
        jsonb_array_length(p_value) <= 128
        AND NOT EXISTS (
            SELECT 1
              FROM jsonb_array_elements(p_value) item
             WHERE jsonb_typeof(item) <> 'string'
                OR length(btrim(item #>> '{}')) NOT BETWEEN 1 AND 160
        )
        AND jsonb_array_length(p_value) = (
            SELECT count(DISTINCT item #>> '{}')
              FROM jsonb_array_elements(p_value) item
        )
    END
$$;

CREATE OR REPLACE FUNCTION company_dsh_targets_are_valid(p_value JSONB)
RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
AS $$
    SELECT CASE WHEN jsonb_typeof(p_value) <> 'array' THEN FALSE ELSE
        jsonb_array_length(p_value) BETWEEN 1 AND 64
        AND NOT EXISTS (
            SELECT 1
              FROM jsonb_array_elements(p_value) target
             WHERE jsonb_typeof(target) <> 'object'
                OR NOT (target ?& ARRAY['kind','ref'])
                OR target->>'kind' NOT IN (
                    'native_tool', 'native_feature', 'company_skill',
                    'workflow_definition', 'connector', 'external_adapter',
                    'universal_extension'
                )
                OR length(btrim(target->>'ref')) NOT BETWEEN 1 AND 200
                OR COALESCE(
                    target ? 'version'
                    AND jsonb_typeof(target->'version') NOT IN ('string','null'),
                    FALSE
                )
                OR length(COALESCE(target->>'version','')) > 100
        )
    END
$$;

CREATE TABLE company_dsh_capability_adaptations (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id            UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    adaptation_id         TEXT NOT NULL,
    catalog_commit        TEXT NOT NULL,
    targets               JSONB NOT NULL DEFAULT '[]'::jsonb,
    requested_permissions JSONB NOT NULL DEFAULT '[]'::jsonb,
    granted_permissions   JSONB NOT NULL DEFAULT '[]'::jsonb,
    effect_class          TEXT NOT NULL,
    lifecycle             TEXT NOT NULL DEFAULT 'candidate',
    budget_policy         JSONB NOT NULL DEFAULT '{}'::jsonb,
    approval_required     BOOLEAN NOT NULL DEFAULT FALSE,
    license_status        TEXT NOT NULL DEFAULT 'pending',
    provenance            JSONB NOT NULL DEFAULT '{}'::jsonb,
    target_resolved       BOOLEAN NOT NULL DEFAULT FALSE,
    validation_result     JSONB NOT NULL DEFAULT '{}'::jsonb,
    validation_digest     TEXT,
    validated_at          TIMESTAMPTZ,
    validated_by          TEXT,
    promoted_at           TIMESTAMPTZ,
    promoted_by           TEXT,
    version               BIGINT NOT NULL DEFAULT 1,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT company_dsh_adaptation_identity_uniq UNIQUE (company_id, adaptation_id),
    CONSTRAINT company_dsh_adaptation_company_identity_uniq UNIQUE (company_id, id),
    CONSTRAINT company_dsh_adaptation_id_chk CHECK (
        adaptation_id ~ '^dsh/[a-zA-Z0-9][a-zA-Z0-9._-]{0,190}$'
    ),
    CONSTRAINT company_dsh_adaptation_commit_chk CHECK (
        catalog_commit ~ '^[0-9a-f]{40}$'
    ),
    CONSTRAINT company_dsh_adaptation_effect_chk CHECK (
        effect_class IN (
            'pure', 'read_only', 'local_artifact', 'database_mutation',
            'workspace_mutation', 'external_mutation', 'financial_effect',
            'communication_effect', 'identity_or_permission_change',
            'destructive_effect'
        )
    ),
    CONSTRAINT company_dsh_adaptation_lifecycle_chk CHECK (
        lifecycle IN ('candidate', 'validating', 'validated', 'available', 'disabled', 'blocked')
    ),
    CONSTRAINT company_dsh_adaptation_license_chk CHECK (
        license_status IN ('pending', 'not_required', 'cleared', 'blocked')
    ),
    CONSTRAINT company_dsh_adaptation_json_chk CHECK (
        company_dsh_targets_are_valid(targets)
        AND company_dsh_text_array_is_valid(requested_permissions)
        AND company_dsh_text_array_is_valid(granted_permissions)
        AND jsonb_typeof(budget_policy) = 'object'
        AND jsonb_typeof(provenance) = 'object'
        AND jsonb_typeof(validation_result) = 'object'
    ),
    CONSTRAINT company_dsh_adaptation_digest_chk CHECK (
        validation_digest IS NULL OR validation_digest ~ '^sha256:[0-9a-f]{64}$'
    ),
    CONSTRAINT company_dsh_adaptation_validation_chk CHECK (
        lifecycle NOT IN ('validated', 'available')
        OR (
            target_resolved
            AND validation_result->>'verdict' = 'pass'
            AND validation_digest IS NOT NULL
            AND validated_at IS NOT NULL
            AND COALESCE(length(btrim(validated_by)), 0) > 0
        )
    ),
    CONSTRAINT company_dsh_adaptation_available_chk CHECK (
        lifecycle <> 'available'
        OR (
            promoted_at IS NOT NULL
            AND COALESCE(length(btrim(promoted_by)), 0) > 0
            AND license_status IN ('not_required', 'cleared')
        )
    ),
    CONSTRAINT company_dsh_adaptation_consequential_approval_chk CHECK (
        effect_class NOT IN (
            'financial_effect', 'communication_effect',
            'identity_or_permission_change', 'destructive_effect'
        ) OR approval_required
    ),
    CONSTRAINT company_dsh_adaptation_version_chk CHECK (version > 0)
);

CREATE INDEX company_dsh_adaptations_lifecycle_idx
    ON company_dsh_capability_adaptations(company_id, lifecycle, updated_at DESC);

CREATE TABLE company_dsh_capability_adaptation_events (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    adaptation_row_id UUID NOT NULL,
    sequence        BIGINT NOT NULL CHECK (sequence > 0),
    event_type      TEXT NOT NULL CHECK (event_type IN (
        'prepared', 'validation_passed', 'validation_failed',
        'promoted', 'disabled', 'blocked'
    )),
    from_lifecycle  TEXT,
    to_lifecycle    TEXT NOT NULL,
    actor           TEXT NOT NULL CHECK (length(btrim(actor)) > 0),
    expected_version BIGINT NOT NULL CHECK (expected_version >= 0),
    resulting_version BIGINT NOT NULL CHECK (resulting_version > 0),
    evidence        JSONB NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(evidence) = 'object'),
    governance_receipt_id UUID NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT company_dsh_adaptation_event_parent_fk
        FOREIGN KEY (company_id, adaptation_row_id)
        REFERENCES company_dsh_capability_adaptations(company_id, id),
    CONSTRAINT company_dsh_adaptation_event_sequence_uniq
        UNIQUE (adaptation_row_id, sequence),
    CONSTRAINT company_dsh_adaptation_event_lifecycle_chk CHECK (
        (from_lifecycle IS NULL OR from_lifecycle IN (
            'candidate', 'validating', 'validated', 'available', 'disabled', 'blocked'
        ))
        AND to_lifecycle IN (
            'candidate', 'validating', 'validated', 'available', 'disabled', 'blocked'
        )
    ),
    CONSTRAINT company_dsh_adaptation_event_version_chk
        CHECK (resulting_version = expected_version + 1)
);

CREATE INDEX company_dsh_adaptation_events_company_idx
    ON company_dsh_capability_adaptation_events(company_id, adaptation_row_id, sequence DESC);

CREATE OR REPLACE FUNCTION company_dsh_adaptation_events_immutable()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'company_dsh_capability_adaptation_events is append-only'
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_dsh_adaptation_events_immutable_trg
    BEFORE UPDATE OR DELETE ON company_dsh_capability_adaptation_events
    FOR EACH ROW EXECUTE FUNCTION company_dsh_adaptation_events_immutable();

ALTER TABLE company_dsh_capability_adaptations ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_dsh_capability_adaptation_events ENABLE ROW LEVEL SECURITY;

CREATE POLICY company_isolation ON company_dsh_capability_adaptations
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON company_dsh_capability_adaptation_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON company_dsh_capability_adaptations TO hsm_company_runtime;
        GRANT SELECT, INSERT ON company_dsh_capability_adaptation_events TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON company_dsh_capability_adaptations TO hsm_company_readonly;
        GRANT SELECT ON company_dsh_capability_adaptation_events TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE company_dsh_capability_adaptations IS
    'Company-scoped DSH semantic capability adoption projection. Availability requires a resolved canonical Company OS target and passing validation evidence.';
COMMENT ON TABLE company_dsh_capability_adaptation_events IS
    'Append-only lifecycle and validation receipts for DSH semantic capability adaptations.';
