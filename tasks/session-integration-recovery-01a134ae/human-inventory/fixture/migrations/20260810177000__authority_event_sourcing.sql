-- Immutable authority history for principal tokens and delegations.
--
-- The authority tables remain the hot authentication/authorization projections.
-- Canonical history stores complete safe snapshots, but never stores a token hash
-- (or any caller-supplied secret) verbatim.  A token fingerprint proves that the
-- escrow row survived a projection repair without making the history a bearer
-- credential.  Delegation metadata is recursively redacted before it enters the
-- ledger.

ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;
ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational', 'task_context',
            'goal', 'project', 'agent', 'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch', 'run_fork_branch_execution_intent',
            'active_model', 'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation', 'dri_assignment',
            'agent_squad', 'agent_squad_member', 'connector_session', 'connector_account',
            'connector_oauth_state', 'routine', 'routine_run', 'hitl_preference',
            'context_policy', 'shared_thread_session', 'agent_channel_membership',
            'principal_token', 'delegation'
        ));

ALTER TABLE public.company_event_stream_anchors
    DROP CONSTRAINT company_event_stream_anchors_kind_chk;
ALTER TABLE public.company_event_stream_anchors
    ADD CONSTRAINT company_event_stream_anchors_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational', 'task_context',
            'goal', 'project', 'agent', 'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch', 'run_fork_branch_execution_intent',
            'active_model', 'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation', 'dri_assignment',
            'agent_squad', 'agent_squad_member', 'connector_session', 'connector_account',
            'connector_oauth_state', 'routine', 'routine_run', 'hitl_preference',
            'context_policy', 'shared_thread_session', 'agent_channel_membership',
            'principal_token', 'delegation'
        ));

ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational', 'task_context',
            'goal', 'project', 'agent', 'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch', 'run_fork_branch_execution_intent',
            'active_model', 'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation', 'dri_assignment',
            'agent_squad', 'agent_squad_member', 'connector_session', 'connector_account',
            'connector_oauth_state', 'routine', 'routine_run', 'hitl_preference',
            'context_policy', 'shared_thread_session', 'agent_channel_membership',
            'principal_token', 'delegation'
        ));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational', 'task_context',
            'goal', 'project', 'agent', 'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch', 'run_fork_branch_execution_intent',
            'active_model', 'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation', 'dri_assignment',
            'agent_squad', 'agent_squad_member', 'connector_session', 'connector_account',
            'connector_oauth_state', 'routine', 'routine_run', 'hitl_preference',
            'context_policy', 'shared_thread_session', 'agent_channel_membership',
            'principal_token', 'delegation'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
)
VALUES
    ('principal_token', 'principal_token_baseline.v1', 1,
        'company_replay_principal_token', 'baseline', NULL, NULL,
        'migration:20260810177000'),
    ('principal_token', 'principal_token_changed.v1', 1,
        'company_replay_principal_token', 'baseline', NULL, NULL,
        'migration:20260810177000'),
    ('principal_token', 'principal_token_deleted.v1', 1,
        'company_replay_principal_token', 'baseline', NULL, NULL,
        'migration:20260810177000'),
    ('delegation', 'delegation_baseline.v1', 1,
        'company_replay_delegation', 'baseline', NULL, NULL,
        'migration:20260810177000'),
    ('delegation', 'delegation_changed.v1', 1,
        'company_replay_delegation', 'baseline', NULL, NULL,
        'migration:20260810177000'),
    ('delegation', 'delegation_deleted.v1', 1,
        'company_replay_delegation', 'baseline', NULL, NULL,
        'migration:20260810177000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

-- Upgrade the shared redaction predicate as part of the authority cutover as
-- well.  Existing clusters may already have applied the routine migration;
-- accepting extra keys here would let a caller smuggle a plaintext secret
-- beside an otherwise valid {_redacted, sha256} marker into authority history.
CREATE OR REPLACE FUNCTION public.company_routine_redacted_digest_is_valid(
    p_value JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_typeof(p_value) = 'object'
       AND (SELECT count(*) FROM jsonb_object_keys(p_value)) = 2
       AND jsonb_typeof(p_value -> '_redacted') = 'boolean'
       AND p_value -> '_redacted' = 'true'::JSONB
       AND jsonb_typeof(p_value -> 'sha256') = 'string'
       AND (p_value ->> 'sha256') ~ '^[0-9a-f]{64}$';
$$;

CREATE OR REPLACE FUNCTION public.company_authority_token_fingerprint(
    p_token_hash TEXT
) RETURNS TEXT
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE WHEN p_token_hash IS NULL THEN NULL ELSE
        encode(sha256(convert_to(
            'company_os.principal_token.fingerprint.v1:' || p_token_hash, 'UTF8'
        )), 'hex')
    END
$$;

CREATE OR REPLACE FUNCTION public.company_authority_text_digest(
    p_value TEXT
) RETURNS TEXT
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE WHEN p_value IS NULL THEN NULL
                ELSE encode(sha256(convert_to(p_value, 'UTF8')), 'hex') END
$$;

-- Caller-writable custom GUCs are useful for provenance, but they are not
-- authority by themselves.  Only an administrative/migration owner (or a
-- superuser) may supply an explicit authority actor/reason/source override.
-- Runtime lifecycle APIs fall back to session_user (and a digest of any
-- revocation reason), so an ordinary role cannot forge the canonical audit
-- envelope by setting hsm.authority_event_* before invoking a SECURITY
-- DEFINER routine.
CREATE OR REPLACE FUNCTION public.company_authority_trusted_setting(
    p_name TEXT
) RETURNS TEXT
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE trusted BOOLEAN := FALSE;
BEGIN
    SELECT COALESCE(r.rolsuper, FALSE)
           OR (
               EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
               AND pg_has_role(session_user, 'hsm_admin', 'MEMBER')
           )
           OR (
               EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_migration_owner')
               AND pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
           )
      INTO trusted
      FROM pg_roles AS r
     WHERE r.rolname = session_user;
    IF NOT trusted THEN
        RETURN NULL;
    END IF;
    RETURN NULLIF(current_setting(p_name, TRUE), '');
EXCEPTION WHEN OTHERS THEN
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_authority_safe_json(
    p_value JSONB
) RETURNS JSONB
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_routine_redact_json(COALESCE(p_value, '{}'::JSONB))
$$;

CREATE OR REPLACE FUNCTION public.company_authority_assert_tenant(
    p_company_id UUID
) RETURNS VOID
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF app_current_company_id() IS NULL
       AND NOT (
           pg_has_role(session_user, 'hsm_admin', 'MEMBER')
           OR EXISTS (
               SELECT 1 FROM pg_roles
                WHERE rolname = session_user AND rolsuper
           )
       ) THEN
        RAISE EXCEPTION 'authority tenant context is required'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF app_current_company_id() IS NOT NULL
       AND app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'authority tenant context mismatch'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
END
$$;

CREATE OR REPLACE FUNCTION public.company_authority_snapshot_normalize(
    p_aggregate_kind TEXT,
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE plpgsql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_snapshot IS NULL THEN
        RETURN NULL;
    ELSIF p_aggregate_kind = 'principal_token' THEN
        RETURN jsonb_build_object(
            'id', p_snapshot -> 'id',
            'company_id', p_snapshot -> 'company_id',
            'principal', p_snapshot -> 'principal',
            'principal_kind', p_snapshot -> 'principal_kind',
            'principal_id', p_snapshot -> 'principal_id',
            'token_hash_fingerprint', p_snapshot -> 'token_hash_fingerprint',
            'token_hash_present', p_snapshot -> 'token_hash_present',
            'status', p_snapshot -> 'status',
            'expires_at', p_snapshot -> 'expires_at',
            'created_by', p_snapshot -> 'created_by',
            'last_used_at', p_snapshot -> 'last_used_at',
            'revoked_at', p_snapshot -> 'revoked_at',
            'revoked_by', p_snapshot -> 'revoked_by',
            'revocation_reason', p_snapshot -> 'revocation_reason',
            'rotated_from', p_snapshot -> 'rotated_from',
            'created_at', p_snapshot -> 'created_at'
        );
    ELSIF p_aggregate_kind = 'delegation' THEN
        RETURN jsonb_build_object(
            'id', p_snapshot -> 'id',
            'company_id', p_snapshot -> 'company_id',
            'grantor', p_snapshot -> 'grantor',
            'grantee', p_snapshot -> 'grantee',
            'grantor_kind', p_snapshot -> 'grantor_kind',
            'grantor_id', p_snapshot -> 'grantor_id',
            'grantee_kind', p_snapshot -> 'grantee_kind',
            'grantee_id', p_snapshot -> 'grantee_id',
            'action_scope', p_snapshot -> 'action_scope',
            'status', p_snapshot -> 'status',
            'expires_at', p_snapshot -> 'expires_at',
            'metadata', public.company_authority_safe_json(p_snapshot -> 'metadata'),
            'revoked_at', p_snapshot -> 'revoked_at',
            'revoked_by', p_snapshot -> 'revoked_by',
            'revocation_reason', p_snapshot -> 'revocation_reason',
            'parent_delegation_id', p_snapshot -> 'parent_delegation_id',
            'depth', p_snapshot -> 'depth',
            'redelegable', p_snapshot -> 'redelegable',
            'created_at', p_snapshot -> 'created_at'
        );
    ELSE
        RAISE EXCEPTION 'unsupported authority aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
END
$$;

CREATE OR REPLACE FUNCTION public.company_authority_snapshot_from_row(
    p_aggregate_kind TEXT,
    p_row JSONB
) RETURNS JSONB
LANGUAGE plpgsql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
DECLARE snapshot JSONB;
BEGIN
    IF p_aggregate_kind = 'principal_token' THEN
        snapshot := jsonb_build_object(
            'id', p_row -> 'id',
            'company_id', p_row -> 'company_id',
            'principal', p_row -> 'principal',
            'principal_kind', p_row -> 'principal_kind',
            'principal_id', p_row -> 'principal_id',
            'token_hash_fingerprint', public.company_authority_token_fingerprint(p_row ->> 'token_hash'),
            'token_hash_present', p_row ->> 'token_hash' IS NOT NULL,
            'status', p_row -> 'status',
            'expires_at', p_row -> 'expires_at',
            'created_by', p_row -> 'created_by',
            'last_used_at', p_row -> 'last_used_at',
            'revoked_at', p_row -> 'revoked_at',
            'revoked_by', p_row -> 'revoked_by',
            'revocation_reason', p_row -> 'revocation_reason',
            'rotated_from', p_row -> 'rotated_from',
            'created_at', p_row -> 'created_at'
        );
    ELSIF p_aggregate_kind = 'delegation' THEN
        snapshot := jsonb_build_object(
            'id', p_row -> 'id',
            'company_id', p_row -> 'company_id',
            'grantor', p_row -> 'grantor',
            'grantee', p_row -> 'grantee',
            'grantor_kind', p_row -> 'grantor_kind',
            'grantor_id', p_row -> 'grantor_id',
            'grantee_kind', p_row -> 'grantee_kind',
            'grantee_id', p_row -> 'grantee_id',
            'action_scope', p_row -> 'action_scope',
            'status', p_row -> 'status',
            'expires_at', p_row -> 'expires_at',
            'metadata', public.company_authority_safe_json(p_row -> 'metadata'),
            'revoked_at', p_row -> 'revoked_at',
            'revoked_by', p_row -> 'revoked_by',
            'revocation_reason', p_row -> 'revocation_reason',
            'parent_delegation_id', p_row -> 'parent_delegation_id',
            'depth', COALESCE(p_row -> 'depth', '0'::JSONB),
            'redelegable', COALESCE(p_row -> 'redelegable', 'false'::JSONB),
            'created_at', p_row -> 'created_at'
        );
    ELSE
        RAISE EXCEPTION 'unsupported authority aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN public.company_authority_snapshot_normalize(p_aggregate_kind, snapshot);
END
$$;

CREATE OR REPLACE FUNCTION public.company_authority_snapshot_is_valid(
    p_aggregate_kind TEXT,
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE plpgsql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_snapshot IS NULL OR jsonb_typeof(p_snapshot) <> 'object'
       OR pg_column_size(p_snapshot) > 65536
       OR NOT (p_snapshot ?& ARRAY['id', 'company_id', 'created_at']) THEN
        RETURN FALSE;
    END IF;
    IF p_aggregate_kind = 'principal_token' THEN
        RETURN p_snapshot ?& ARRAY[
            'principal', 'principal_kind', 'principal_id', 'token_hash_fingerprint',
            'token_hash_present', 'status', 'expires_at', 'created_by', 'last_used_at',
            'revoked_at', 'revoked_by', 'revocation_reason', 'rotated_from'
        ]
        AND jsonb_typeof(p_snapshot -> 'id') = 'string'
        AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
        AND jsonb_typeof(p_snapshot -> 'principal') = 'string'
        AND btrim(p_snapshot ->> 'principal') <> ''
        AND jsonb_typeof(p_snapshot -> 'principal_kind') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'principal_id') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'token_hash_fingerprint') = 'string'
        AND (p_snapshot ->> 'token_hash_fingerprint') ~ '^[0-9a-f]{64}$'
        AND jsonb_typeof(p_snapshot -> 'token_hash_present') = 'boolean'
        AND (p_snapshot ->> 'token_hash_present')::BOOLEAN
        AND jsonb_typeof(p_snapshot -> 'status') = 'string'
        AND (p_snapshot ->> 'status') IN ('active', 'revoked', 'expired')
        AND jsonb_typeof(p_snapshot -> 'expires_at') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'created_by') = 'string'
        AND btrim(p_snapshot ->> 'created_by') <> ''
        AND jsonb_typeof(p_snapshot -> 'last_used_at') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'revoked_at') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'revoked_by') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'revocation_reason') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'rotated_from') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'created_at') = 'string';
    ELSIF p_aggregate_kind = 'delegation' THEN
        RETURN p_snapshot ?& ARRAY[
            'grantor', 'grantee', 'grantor_kind', 'grantor_id', 'grantee_kind',
            'grantee_id', 'action_scope', 'status', 'expires_at', 'metadata',
            'revoked_at', 'revoked_by', 'revocation_reason', 'parent_delegation_id',
            'depth', 'redelegable'
        ]
        AND jsonb_typeof(p_snapshot -> 'id') = 'string'
        AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
        AND jsonb_typeof(p_snapshot -> 'grantor') = 'string'
        AND btrim(p_snapshot ->> 'grantor') <> ''
        AND jsonb_typeof(p_snapshot -> 'grantee') = 'string'
        AND btrim(p_snapshot ->> 'grantee') <> ''
        AND jsonb_typeof(p_snapshot -> 'grantor_kind') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'grantor_id') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'grantee_kind') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'grantee_id') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'action_scope') = 'string'
        AND btrim(p_snapshot ->> 'action_scope') <> ''
        AND jsonb_typeof(p_snapshot -> 'status') = 'string'
        AND (p_snapshot ->> 'status') IN ('active', 'revoked', 'expired')
        AND jsonb_typeof(p_snapshot -> 'expires_at') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'metadata') = 'object'
        AND jsonb_typeof(p_snapshot -> 'revoked_at') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'revoked_by') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'revocation_reason') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'parent_delegation_id') IN ('string', 'null')
        AND jsonb_typeof(p_snapshot -> 'depth') = 'number'
        AND (p_snapshot ->> 'depth') ~ '^[0-9]+$'
        AND jsonb_typeof(p_snapshot -> 'redelegable') = 'boolean'
        AND jsonb_typeof(p_snapshot -> 'created_at') = 'string';
    END IF;
    RETURN FALSE;
END
$$;

CREATE TABLE public.company_authority_events (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    aggregate_kind     TEXT NOT NULL,
    aggregate_id       UUID NOT NULL,
    aggregate_version  BIGINT NOT NULL,
    event_type         TEXT NOT NULL,
    schema_version     SMALLINT NOT NULL DEFAULT 1,
    from_snapshot      JSONB,
    snapshot           JSONB,
    actor              TEXT NOT NULL,
    reason             TEXT,
    source_revision    TEXT,
    causation_id       UUID,
    correlation_id     UUID,
    idempotency_key    TEXT,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_authority_events_kind_chk CHECK (
        aggregate_kind IN ('principal_token', 'delegation')
    ),
    CONSTRAINT company_authority_events_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_authority_events_schema_chk CHECK (schema_version = 1),
    CONSTRAINT company_authority_events_type_chk CHECK (event_type IN (
        'principal_token_baseline.v1', 'principal_token_changed.v1',
        'principal_token_deleted.v1', 'delegation_baseline.v1',
        'delegation_changed.v1', 'delegation_deleted.v1'
    )),
    CONSTRAINT company_authority_events_kind_type_chk CHECK (
        (aggregate_kind = 'principal_token' AND event_type LIKE 'principal_token_%')
        OR (aggregate_kind = 'delegation' AND event_type LIKE 'delegation_%')
    ),
    CONSTRAINT company_authority_events_actor_chk CHECK (
        btrim(actor) <> '' AND char_length(actor) <= 256
    ),
    CONSTRAINT company_authority_events_reason_chk CHECK (
        reason IS NULL OR char_length(reason) <= 1024
    ),
    CONSTRAINT company_authority_events_source_revision_chk CHECK (
        source_revision IS NULL OR char_length(source_revision) <= 512
    ),
    CONSTRAINT company_authority_events_idempotency_chk CHECK (
        idempotency_key IS NULL OR (btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512)
    ),
    CONSTRAINT company_authority_events_shape_chk CHECK (
        (event_type IN ('principal_token_baseline.v1', 'delegation_baseline.v1')
            AND aggregate_version = 1 AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type IN ('principal_token_changed.v1', 'delegation_changed.v1')
            AND aggregate_version > 1 AND from_snapshot IS NOT NULL
            AND snapshot IS NOT NULL AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type IN ('principal_token_deleted.v1', 'delegation_deleted.v1')
            AND aggregate_version > 1 AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_authority_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR public.company_authority_snapshot_is_valid(aggregate_kind, from_snapshot))
        AND (snapshot IS NULL OR public.company_authority_snapshot_is_valid(aggregate_kind, snapshot))
    ),
    CONSTRAINT company_authority_events_snapshot_normalized_chk CHECK (
        (from_snapshot IS NULL OR from_snapshot IS NOT DISTINCT FROM
            public.company_authority_snapshot_normalize(aggregate_kind, from_snapshot))
        AND (snapshot IS NULL OR snapshot IS NOT DISTINCT FROM
            public.company_authority_snapshot_normalize(aggregate_kind, snapshot))
    ),
    CONSTRAINT company_authority_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(from_snapshot, company_id, aggregate_id, 'id')
        AND public.company_replay_snapshot_identity_matches(snapshot, company_id, aggregate_id, 'id')
    ),
    CONSTRAINT company_authority_events_version_uq
        UNIQUE (company_id, aggregate_kind, aggregate_id, aggregate_version)
);

CREATE INDEX company_authority_events_replay_idx
    ON public.company_authority_events(company_id, aggregate_kind, aggregate_id, aggregate_version);
CREATE UNIQUE INDEX company_authority_events_idempotency_uq
    ON public.company_authority_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_authority_events IS
    'Canonical immutable authority snapshots; principal tokens and delegations are replay caches backed by escrow-safe evidence.';

INSERT INTO public.company_authority_events(
    company_id, aggregate_kind, aggregate_id, aggregate_version, event_type,
    schema_version, from_snapshot, snapshot, actor, reason, source_revision
)
SELECT token.company_id, 'principal_token', token.id, 1,
       'principal_token_baseline.v1', 1, NULL,
       public.company_authority_snapshot_from_row('principal_token', to_jsonb(token)),
       'migration:20260810177000', 'migration boundary baseline', '20260810177000'
  FROM public.company_principal_tokens AS token
 ORDER BY token.company_id, token.id;

INSERT INTO public.company_authority_events(
    company_id, aggregate_kind, aggregate_id, aggregate_version, event_type,
    schema_version, from_snapshot, snapshot, actor, reason, source_revision
)
SELECT delegation.company_id, 'delegation', delegation.id, 1,
       'delegation_baseline.v1', 1, NULL,
       public.company_authority_snapshot_from_row('delegation', to_jsonb(delegation)),
       'migration:20260810177000', 'migration boundary baseline', '20260810177000'
  FROM public.company_delegations AS delegation
 ORDER BY delegation.company_id, delegation.id;

CREATE OR REPLACE FUNCTION public.company_authority_event_provenance_before_insert()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    raw_causation TEXT := public.company_authority_trusted_setting('hsm.event_causation_id');
    raw_correlation TEXT := public.company_authority_trusted_setting('hsm.event_correlation_id');
    raw_idempotency TEXT := btrim(public.company_authority_trusted_setting('hsm.event_idempotency_key'));
BEGIN
    IF NEW.causation_id IS NULL AND raw_causation IS NOT NULL THEN
        NEW.causation_id := raw_causation::UUID;
    END IF;
    IF NEW.correlation_id IS NULL AND raw_correlation IS NOT NULL THEN
        NEW.correlation_id := raw_correlation::UUID;
    END IF;
    IF NEW.idempotency_key IS NULL AND raw_idempotency IS NOT NULL THEN
        NEW.idempotency_key := raw_idempotency;
    ELSIF NEW.idempotency_key IS NOT NULL THEN
        NEW.idempotency_key := btrim(NEW.idempotency_key);
    END IF;
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_event_schema_registry AS schema
         WHERE schema.aggregate_kind = NEW.aggregate_kind
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION 'unsupported authority event schema: %, version %',
            NEW.event_type, NEW.schema_version USING ERRCODE = 'check_violation';
    END IF;
    IF (NEW.aggregate_kind = 'principal_token'
            AND NEW.event_type NOT LIKE 'principal_token_%')
       OR (NEW.aggregate_kind = 'delegation'
            AND NEW.event_type NOT LIKE 'delegation_%') THEN
        RAISE EXCEPTION 'authority event kind/type mismatch: %/%',
            NEW.aggregate_kind, NEW.event_type USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_authority_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_authority_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_authority_append_baseline(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE normalized JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized(p_aggregate_kind) THEN
        RETURN;
    END IF;
    PERFORM public.company_authority_assert_tenant(p_company_id);
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );
    normalized := public.company_authority_snapshot_normalize(p_aggregate_kind, p_snapshot);
    IF NOT public.company_authority_snapshot_is_valid(p_aggregate_kind, normalized)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized, p_company_id, p_aggregate_id, 'id'
       ) THEN
        RAISE EXCEPTION 'authority baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_authority_events(
        company_id, aggregate_kind, aggregate_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id, 1,
        CASE p_aggregate_kind
            WHEN 'principal_token' THEN 'principal_token_baseline.v1'
            WHEN 'delegation' THEN 'delegation_baseline.v1'
        END,
        1, NULL, normalized,
        COALESCE(
            public.company_authority_trusted_setting('hsm.authority_event_actor'),
            public.company_authority_trusted_setting('hsm.event_actor'),
            session_user
        ),
        public.company_authority_trusted_setting('hsm.authority_event_reason'),
        public.company_authority_trusted_setting('hsm.authority_event_source_revision')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_authority_append_transition(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_from_snapshot JSONB,
    p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
    normalized_from JSONB;
    normalized_to JSONB;
    changed_type TEXT;
    deleted_type TEXT;
BEGIN
    IF public.company_projection_rebuild_authorized(p_aggregate_kind) THEN
        RETURN;
    END IF;
    PERFORM public.company_authority_assert_tenant(p_company_id);
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );
    normalized_from := public.company_authority_snapshot_normalize(p_aggregate_kind, p_from_snapshot);
    normalized_to := public.company_authority_snapshot_normalize(p_aggregate_kind, p_to_snapshot);
    IF normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;
    IF NOT public.company_authority_snapshot_is_valid(p_aggregate_kind, normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized_from, p_company_id, p_aggregate_id, 'id'
       )
       OR (
           p_to_snapshot IS NOT NULL
           AND (
               NOT public.company_authority_snapshot_is_valid(p_aggregate_kind, normalized_to)
               OR NOT public.company_replay_snapshot_identity_matches(
                   normalized_to, p_company_id, p_aggregate_id, 'id'
               )
           )
       ) THEN
        RAISE EXCEPTION 'authority transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_authority_events AS event
     WHERE event.company_id = p_company_id
       AND event.aggregate_kind = p_aggregate_kind
       AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'authority history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type IN ('principal_token_deleted.v1', 'delegation_deleted.v1') THEN
        RAISE EXCEPTION 'deleted authority history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION 'authority projection drift at event version %',
            previous_event.aggregate_version USING ERRCODE = 'check_violation';
    END IF;
    changed_type := CASE p_aggregate_kind
        WHEN 'principal_token' THEN 'principal_token_changed.v1'
        WHEN 'delegation' THEN 'delegation_changed.v1'
    END;
    deleted_type := CASE p_aggregate_kind
        WHEN 'principal_token' THEN 'principal_token_deleted.v1'
        WHEN 'delegation' THEN 'delegation_deleted.v1'
    END;
    INSERT INTO public.company_authority_events(
        company_id, aggregate_kind, aggregate_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL THEN deleted_type ELSE changed_type END,
        1, normalized_from, CASE WHEN p_to_snapshot IS NULL THEN NULL ELSE normalized_to END,
        COALESCE(
            public.company_authority_trusted_setting('hsm.authority_event_actor'),
            public.company_authority_trusted_setting('hsm.event_actor'),
            session_user
        ),
        COALESCE(
            public.company_authority_trusted_setting('hsm.authority_event_reason'),
            CASE
                WHEN COALESCE(normalized_to ->> 'revocation_reason',
                              normalized_from ->> 'revocation_reason') IS NULL THEN NULL
                ELSE 'sha256:' || public.company_authority_text_digest(
                    COALESCE(normalized_to ->> 'revocation_reason',
                             normalized_from ->> 'revocation_reason')
                )
            END
        ),
        public.company_authority_trusted_setting('hsm.authority_event_source_revision')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_principal_token_after_insert()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_append_baseline(
        'principal_token', NEW.company_id, NEW.id,
        public.company_authority_snapshot_from_row('principal_token', to_jsonb(NEW)));
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_principal_token_before_update()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('principal_token') THEN
        RETURN NEW;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.principal_kind IS DISTINCT FROM OLD.principal_kind
       OR NEW.principal_id IS DISTINCT FROM OLD.principal_id
       OR NEW.token_hash IS DISTINCT FROM OLD.token_hash
       OR NEW.created_by IS DISTINCT FROM OLD.created_by
       OR NEW.created_at IS DISTINCT FROM OLD.created_at
       OR NEW.rotated_from IS DISTINCT FROM OLD.rotated_from
       THEN
        RAISE EXCEPTION 'principal-token identity and credential escrow are immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_authority_append_transition(
        'principal_token', OLD.company_id, OLD.id,
        public.company_authority_snapshot_from_row('principal_token', to_jsonb(OLD)),
        public.company_authority_snapshot_from_row('principal_token', to_jsonb(NEW)));
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_principal_token_before_delete()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('principal_token') THEN
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_authority_append_transition(
        'principal_token', OLD.company_id, OLD.id,
        public.company_authority_snapshot_from_row('principal_token', to_jsonb(OLD)), NULL);
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_after_insert()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_append_baseline(
        'delegation', NEW.company_id, NEW.id,
        public.company_authority_snapshot_from_row('delegation', to_jsonb(NEW)));
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_before_update()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('delegation') THEN
        RETURN NEW;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.grantor IS DISTINCT FROM OLD.grantor
       OR NEW.grantee IS DISTINCT FROM OLD.grantee
       OR NEW.grantor_kind IS DISTINCT FROM OLD.grantor_kind
       OR NEW.grantor_id IS DISTINCT FROM OLD.grantor_id
       OR NEW.grantee_kind IS DISTINCT FROM OLD.grantee_kind
       OR NEW.grantee_id IS DISTINCT FROM OLD.grantee_id
       OR NEW.parent_delegation_id IS DISTINCT FROM OLD.parent_delegation_id
       OR NEW.depth IS DISTINCT FROM OLD.depth
       OR NEW.redelegable IS DISTINCT FROM OLD.redelegable
       OR NEW.created_at IS DISTINCT FROM OLD.created_at THEN
        RAISE EXCEPTION 'delegation identity and lineage are immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_authority_append_transition(
        'delegation', OLD.company_id, OLD.id,
        public.company_authority_snapshot_from_row('delegation', to_jsonb(OLD)),
        public.company_authority_snapshot_from_row('delegation', to_jsonb(NEW)));
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_before_delete()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE previous_rebuild_kind TEXT;
BEGIN
    IF public.company_projection_rebuild_authorized('delegation') THEN
        -- A parent delete can cascade through child delegations.  Suppress
        -- the repair-owned parent tombstone, but temporarily leave repair
        -- mode for nested child triggers so every descendant receives its
        -- own canonical tombstone instead of silently disappearing.
        IF pg_trigger_depth() <= 1 THEN
            RETURN OLD;
        END IF;
        previous_rebuild_kind := current_setting('hsm.projection_rebuild_kind', TRUE);
        PERFORM set_config('hsm.projection_rebuild_kind', '', TRUE);
        PERFORM public.company_authority_append_transition(
            'delegation', OLD.company_id, OLD.id,
            public.company_authority_snapshot_from_row('delegation', to_jsonb(OLD)), NULL);
        PERFORM set_config('hsm.projection_rebuild_kind', previous_rebuild_kind, TRUE);
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_authority_append_transition(
        'delegation', OLD.company_id, OLD.id,
        public.company_authority_snapshot_from_row('delegation', to_jsonb(OLD)), NULL);
    RETURN OLD;
END
$$;

DROP TRIGGER IF EXISTS company_authority_events_provenance_before_insert
    ON public.company_authority_events;
CREATE TRIGGER company_authority_events_provenance_before_insert
    BEFORE INSERT ON public.company_authority_events
    FOR EACH ROW EXECUTE FUNCTION public.company_authority_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_authority_events_append_only
    ON public.company_authority_events;
CREATE TRIGGER company_authority_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_authority_events
    FOR EACH ROW EXECUTE FUNCTION public.company_authority_events_forbid_mutation();
DROP TRIGGER IF EXISTS company_principal_tokens_after_insert ON public.company_principal_tokens;
CREATE TRIGGER company_principal_tokens_after_insert
    AFTER INSERT ON public.company_principal_tokens
    FOR EACH ROW EXECUTE FUNCTION public.company_principal_token_after_insert();
DROP TRIGGER IF EXISTS company_principal_tokens_before_update ON public.company_principal_tokens;
CREATE TRIGGER company_principal_tokens_before_update
    BEFORE UPDATE ON public.company_principal_tokens
    FOR EACH ROW EXECUTE FUNCTION public.company_principal_token_before_update();
DROP TRIGGER IF EXISTS company_principal_tokens_before_delete ON public.company_principal_tokens;
CREATE TRIGGER company_principal_tokens_before_delete
    BEFORE DELETE ON public.company_principal_tokens
    FOR EACH ROW EXECUTE FUNCTION public.company_principal_token_before_delete();
DROP TRIGGER IF EXISTS company_delegations_after_insert ON public.company_delegations;
CREATE TRIGGER company_delegations_after_insert
    AFTER INSERT ON public.company_delegations
    FOR EACH ROW EXECUTE FUNCTION public.company_delegation_after_insert();
DROP TRIGGER IF EXISTS company_delegations_before_update ON public.company_delegations;
CREATE TRIGGER company_delegations_before_update
    BEFORE UPDATE ON public.company_delegations
    FOR EACH ROW EXECUTE FUNCTION public.company_delegation_before_update();
DROP TRIGGER IF EXISTS company_delegations_before_delete ON public.company_delegations;
CREATE TRIGGER company_delegations_before_delete
    BEFORE DELETE ON public.company_delegations
    FOR EACH ROW EXECUTE FUNCTION public.company_delegation_before_delete();

-- The live authority rows are projections too.  Keep their credential and
-- delegation views tenant-scoped for runtime/readonly roles; SECURITY DEFINER
-- authentication and lifecycle APIs still resolve the presented company before
-- binding the signed context.
ALTER TABLE public.company_principal_tokens ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_principal_tokens;
CREATE POLICY company_isolation ON public.company_principal_tokens
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
ALTER TABLE public.company_delegations ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_delegations;
CREATE POLICY company_isolation ON public.company_delegations
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

ALTER TABLE public.company_authority_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_authority_events;
CREATE POLICY company_isolation ON public.company_authority_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
REVOKE INSERT, UPDATE, DELETE ON public.company_authority_events FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_replay_authority(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    expected_version BIGINT := 1;
    accumulated_snapshot JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_aggregate_kind NOT IN ('principal_token', 'delegation') THEN
        RAISE EXCEPTION 'unsupported authority replay aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    FOR event_row IN
        SELECT event.aggregate_version, event.event_type,
               event.from_snapshot, event.snapshot
          FROM public.company_authority_events AS event
         WHERE event.company_id = p_company_id
           AND event.aggregate_kind = p_aggregate_kind
           AND event.aggregate_id = p_aggregate_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_authority_snapshot_is_valid(
               p_aggregate_kind, event_row.from_snapshot
           ) THEN
            RAISE EXCEPTION 'authority predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_authority_snapshot_is_valid(
               p_aggregate_kind, event_row.snapshot
           ) THEN
            RAISE EXCEPTION 'authority snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_aggregate_id, 'id',
            'authority predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_aggregate_id, 'id',
            'authority snapshot'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'authority event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF p_aggregate_kind = 'principal_token' THEN
            IF expected_version = 1 THEN
                IF event_row.event_type IS DISTINCT FROM 'principal_token_baseline.v1'
                   OR event_row.from_snapshot IS NOT NULL OR event_row.snapshot IS NULL THEN
                    RAISE EXCEPTION 'principal-token version 1 must be a complete baseline'
                        USING ERRCODE = 'check_violation';
                END IF;
            ELSIF event_row.event_type NOT IN (
                'principal_token_changed.v1', 'principal_token_deleted.v1'
            ) THEN
                RAISE EXCEPTION 'unsupported principal-token event shape at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
        ELSE
            IF expected_version = 1 THEN
                IF event_row.event_type IS DISTINCT FROM 'delegation_baseline.v1'
                   OR event_row.from_snapshot IS NOT NULL OR event_row.snapshot IS NULL THEN
                    RAISE EXCEPTION 'delegation version 1 must be a complete baseline'
                        USING ERRCODE = 'check_violation';
                END IF;
            ELSIF event_row.event_type NOT IN ('delegation_changed.v1', 'delegation_deleted.v1') THEN
                RAISE EXCEPTION 'unsupported delegation event shape at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        IF expected_version = 1 THEN
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'deleted authority history continues after tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'authority predecessor mismatch at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                accumulated_snapshot := event_row.snapshot;
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'authority history not found for %/%',
            p_aggregate_kind, p_aggregate_id USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_principal_token(
    p_company_id UUID, p_token_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT * FROM public.company_replay_authority(
        p_company_id, 'principal_token', p_token_id
    )
$$;

CREATE OR REPLACE FUNCTION public.company_replay_delegation(
    p_company_id UUID, p_delegation_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT * FROM public.company_replay_authority(
        p_company_id, 'delegation', p_delegation_id
    )
$$;

CREATE OR REPLACE FUNCTION public.company_principal_token_projection_drift(
    p_company_id UUID, p_token_id UUID
) RETURNS TABLE(
    company_id UUID, token_id UUID, projected_snapshot JSONB,
    replayed_snapshot JSONB, aggregate_version BIGINT,
    has_drift BOOLEAN, drift_kind TEXT
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE replay_row RECORD;
        lineage_parent_missing BOOLEAN := FALSE;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    SELECT replay.* INTO replay_row
      FROM public.company_replay_principal_token(p_company_id, p_token_id) AS replay;
    SELECT public.company_authority_snapshot_from_row('principal_token', to_jsonb(token))
      INTO projected_snapshot
      FROM public.company_principal_tokens AS token
     WHERE token.company_id = p_company_id AND token.id = p_token_id;
    company_id := p_company_id;
    token_id := p_token_id;
    replayed_snapshot := replay_row.snapshot;
    aggregate_version := replay_row.aggregate_version;
    IF NOT replay_row.deleted
       AND projected_snapshot IS NOT NULL
       AND replay_row.snapshot ->> 'rotated_from' IS NOT NULL
       AND projected_snapshot ->> 'rotated_from' IS NULL
       AND NOT EXISTS (
           SELECT 1 FROM public.company_principal_tokens AS parent
            WHERE parent.company_id = p_company_id
              AND parent.id::TEXT = replay_row.snapshot ->> 'rotated_from'
       )
       AND (projected_snapshot - 'rotated_from') IS NOT DISTINCT FROM
           (replay_row.snapshot - 'rotated_from') THEN
        lineage_parent_missing := TRUE;
    END IF;
    has_drift := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN FALSE
        WHEN NOT replay_row.deleted AND projected_snapshot IS NOT NULL
             AND projected_snapshot IS NOT DISTINCT FROM replay_row.snapshot THEN FALSE
        WHEN lineage_parent_missing THEN FALSE
        ELSE TRUE
    END;
    drift_kind := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN 'deleted_in_sync'
        WHEN replay_row.deleted THEN 'deleted_projection_present'
        WHEN projected_snapshot IS NULL THEN 'projection_missing'
        WHEN lineage_parent_missing THEN 'in_sync_lineage_parent_deleted'
        WHEN projected_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
        ELSE 'in_sync'
    END;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_projection_drift(
    p_company_id UUID, p_delegation_id UUID
) RETURNS TABLE(
    company_id UUID, delegation_id UUID, projected_snapshot JSONB,
    replayed_snapshot JSONB, aggregate_version BIGINT,
    has_drift BOOLEAN, drift_kind TEXT
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE replay_row RECORD;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    SELECT replay.* INTO replay_row
      FROM public.company_replay_delegation(p_company_id, p_delegation_id) AS replay;
    SELECT public.company_authority_snapshot_from_row('delegation', to_jsonb(delegation))
      INTO projected_snapshot
      FROM public.company_delegations AS delegation
     WHERE delegation.company_id = p_company_id AND delegation.id = p_delegation_id;
    company_id := p_company_id;
    delegation_id := p_delegation_id;
    replayed_snapshot := replay_row.snapshot;
    aggregate_version := replay_row.aggregate_version;
    has_drift := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN FALSE
        WHEN NOT replay_row.deleted AND projected_snapshot IS NOT NULL
             AND projected_snapshot IS NOT DISTINCT FROM replay_row.snapshot THEN FALSE
        ELSE TRUE
    END;
    drift_kind := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN 'deleted_in_sync'
        WHEN replay_row.deleted THEN 'deleted_projection_present'
        WHEN projected_snapshot IS NULL THEN 'projection_missing'
        WHEN projected_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
        ELSE 'in_sync'
    END;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_authority_replay_checkpoint(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE checkpoint RECORD; head RECORD;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_aggregate_kind NOT IN ('principal_token', 'delegation') THEN
        RAISE EXCEPTION 'unsupported authority checkpoint kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT candidate.* INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = p_aggregate_kind
       AND candidate.aggregate_id = p_aggregate_id
     ORDER BY candidate.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;
    SELECT event.aggregate_version, event.id, event.event_type, event.snapshot
      INTO head
      FROM public.company_authority_events AS event
     WHERE event.company_id = p_company_id
       AND event.aggregate_kind = p_aggregate_kind
       AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF head.aggregate_version IS NULL
       OR checkpoint.aggregate_version IS DISTINCT FROM head.aggregate_version
       OR checkpoint.source_event_id IS DISTINCT FROM head.id THEN
        RETURN;
    END IF;
    -- A checkpoint is only a disposable acceleration cache.  Matching the
    -- current head identity is necessary but not sufficient: a privileged
    -- writer could otherwise insert a forged snapshot at that same version
    -- and make the fast path return data that was never produced by replay.
    IF checkpoint.deleted IS DISTINCT FROM
           (head.event_type IN ('principal_token_deleted.v1', 'delegation_deleted.v1'))
       OR checkpoint.snapshot IS DISTINCT FROM head.snapshot
       OR (
           checkpoint.snapshot IS NOT NULL
           AND NOT public.company_authority_snapshot_is_valid(
               p_aggregate_kind, checkpoint.snapshot
           )
       )
       OR NOT public.company_replay_snapshot_identity_matches(
           checkpoint.snapshot, p_company_id, p_aggregate_id, 'id'
       ) THEN
        RETURN;
    END IF;
    checkpoint_id := checkpoint.id;
    snapshot := checkpoint.snapshot;
    aggregate_version := checkpoint.aggregate_version;
    deleted := checkpoint.deleted;
    source_event_id := checkpoint.source_event_id;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_authority_replay_checkpoint(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing RECORD;
    replay_snapshot JSONB;
    replay_version BIGINT;
    replay_deleted BOOLEAN;
    source_event_id UUID;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_aggregate_kind NOT IN ('principal_token', 'delegation') THEN
        RAISE EXCEPTION 'unsupported authority checkpoint kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording authority checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'authority checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.snapshot, replay.aggregate_version, replay.deleted
      INTO replay_snapshot, replay_version, replay_deleted
      FROM public.company_replay_authority(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_authority_events AS event
     WHERE event.company_id = p_company_id
       AND event.aggregate_kind = p_aggregate_kind
       AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint authority history without canonical events'
            USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id, replay_version,
        source_event_id, replay_snapshot, replay_deleted, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF existing.aggregate_version IS DISTINCT FROM replay_version
       OR existing.snapshot IS DISTINCT FROM replay_snapshot
       OR existing.deleted IS DISTINCT FROM replay_deleted THEN
        RAISE EXCEPTION 'authority checkpoint request is bound to a different replay'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object(
        'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_authority_projection(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing_receipt RECORD;
    replay_snapshot JSONB;
    replay_version BIGINT;
    replay_deleted BOOLEAN;
    source_event_id UUID;
    projection_exists BOOLEAN;
    current_snapshot JSONB;
    result JSONB;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_aggregate_kind NOT IN ('principal_token', 'delegation') THEN
        RAISE EXCEPTION 'unsupported authority repair kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'authority projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'authority repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = p_aggregate_kind
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id,
            'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted, 'result', existing_receipt.result,
            'idempotent', TRUE
        );
    END IF;
    SELECT replay.snapshot, replay.aggregate_version, replay.deleted
      INTO replay_snapshot, replay_version, replay_deleted
      FROM public.company_replay_authority(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_authority_events AS event
     WHERE event.company_id = p_company_id
       AND event.aggregate_kind = p_aggregate_kind
       AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair authority projection without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    IF p_aggregate_kind = 'principal_token' THEN
        SELECT public.company_authority_snapshot_from_row('principal_token', to_jsonb(token))
          INTO current_snapshot
          FROM public.company_principal_tokens AS token
         WHERE token.company_id = p_company_id AND token.id = p_aggregate_id;
        projection_exists := current_snapshot IS NOT NULL;
        IF replay_deleted THEN
            IF projection_exists THEN
                PERFORM set_config('hsm.projection_rebuild_kind', 'principal_token', TRUE);
                DELETE FROM public.company_principal_tokens
                 WHERE company_id = p_company_id AND id = p_aggregate_id;
            END IF;
        ELSIF NOT projection_exists THEN
            RAISE EXCEPTION 'principal-token repair cannot recreate credential escrow'
                USING ERRCODE = 'check_violation';
        ELSE
            IF current_snapshot ->> 'token_hash_fingerprint' IS DISTINCT FROM
                   replay_snapshot ->> 'token_hash_fingerprint'
               OR current_snapshot ->> 'token_hash_present' IS DISTINCT FROM
                   replay_snapshot ->> 'token_hash_present' THEN
                RAISE EXCEPTION 'principal-token escrow fingerprint drift; refusing repair'
                    USING ERRCODE = 'check_violation';
            END IF;
            PERFORM set_config('hsm.projection_rebuild_kind', 'principal_token', TRUE);
            UPDATE public.company_principal_tokens AS token
               SET principal = replay_snapshot ->> 'principal',
                   principal_kind = replay_snapshot ->> 'principal_kind',
                   principal_id = (replay_snapshot ->> 'principal_id')::UUID,
                   status = replay_snapshot ->> 'status',
                   expires_at = (replay_snapshot ->> 'expires_at')::TIMESTAMPTZ,
                   created_by = replay_snapshot ->> 'created_by',
                   last_used_at = (replay_snapshot ->> 'last_used_at')::TIMESTAMPTZ,
                   revoked_at = (replay_snapshot ->> 'revoked_at')::TIMESTAMPTZ,
                   revoked_by = replay_snapshot ->> 'revoked_by',
                   revocation_reason = replay_snapshot ->> 'revocation_reason',
                   rotated_from = CASE
                       WHEN replay_snapshot ->> 'rotated_from' IS NULL THEN NULL
                       WHEN EXISTS (
                           SELECT 1 FROM public.company_principal_tokens AS parent
                            WHERE parent.company_id = p_company_id
                              AND parent.id::TEXT = replay_snapshot ->> 'rotated_from'
                       ) THEN (
                           SELECT parent.id FROM public.company_principal_tokens AS parent
                            WHERE parent.company_id = p_company_id
                              AND parent.id::TEXT = replay_snapshot ->> 'rotated_from'
                            LIMIT 1
                       )
                       ELSE NULL
                   END,
                   created_at = (replay_snapshot ->> 'created_at')::TIMESTAMPTZ
             WHERE token.company_id = p_company_id AND token.id = p_aggregate_id;
        END IF;
    ELSE
        SELECT public.company_authority_snapshot_from_row('delegation', to_jsonb(delegation))
          INTO current_snapshot
          FROM public.company_delegations AS delegation
         WHERE delegation.company_id = p_company_id AND delegation.id = p_aggregate_id;
        projection_exists := current_snapshot IS NOT NULL;
        PERFORM set_config('hsm.projection_rebuild_kind', 'delegation', TRUE);
        IF replay_deleted THEN
            IF projection_exists THEN
                DELETE FROM public.company_delegations
                 WHERE company_id = p_company_id AND id = p_aggregate_id;
            END IF;
        ELSIF projection_exists THEN
            UPDATE public.company_delegations AS delegation
               SET grantor = replay_snapshot ->> 'grantor',
                   grantee = replay_snapshot ->> 'grantee',
                   grantor_kind = replay_snapshot ->> 'grantor_kind',
                   grantor_id = (replay_snapshot ->> 'grantor_id')::UUID,
                   grantee_kind = replay_snapshot ->> 'grantee_kind',
                   grantee_id = (replay_snapshot ->> 'grantee_id')::UUID,
                   action_scope = replay_snapshot ->> 'action_scope',
                   status = replay_snapshot ->> 'status',
                   expires_at = (replay_snapshot ->> 'expires_at')::TIMESTAMPTZ,
                   -- Canonical history intentionally stores only a redacted
                   -- view of metadata.  When the existing projection's
                   -- redacted digest still matches, retain its escrowed raw
                   -- value; otherwise replace it with the safe replay value.
                   metadata = CASE
                       WHEN public.company_authority_safe_json(delegation.metadata)
                              IS NOT DISTINCT FROM replay_snapshot -> 'metadata'
                           THEN delegation.metadata
                       ELSE replay_snapshot -> 'metadata'
                   END,
                   revoked_at = (replay_snapshot ->> 'revoked_at')::TIMESTAMPTZ,
                   revoked_by = replay_snapshot ->> 'revoked_by',
                   revocation_reason = replay_snapshot ->> 'revocation_reason',
                   parent_delegation_id = (replay_snapshot ->> 'parent_delegation_id')::UUID,
                   depth = (replay_snapshot ->> 'depth')::SMALLINT,
                   redelegable = (replay_snapshot ->> 'redelegable')::BOOLEAN,
                   created_at = (replay_snapshot ->> 'created_at')::TIMESTAMPTZ
             WHERE delegation.company_id = p_company_id AND delegation.id = p_aggregate_id;
        ELSE
            RAISE EXCEPTION 'delegation repair cannot recreate missing authority identity'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    result := jsonb_build_object(
        'projection_exists_before', projection_exists,
        'repaired', TRUE, 'deleted', replay_deleted,
        'aggregate_version', replay_version, 'source_event_id', source_event_id,
        'credential_fields_preserved', p_aggregate_kind = 'principal_token'
    );
    INSERT INTO public.company_projection_repair_receipts(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, request_id, deleted, result, created_by
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id, replay_version,
        source_event_id, p_request_id, replay_deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = p_aggregate_kind
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id,
        'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted, 'result', existing_receipt.result,
        'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_principal_token_projection(
    p_company_id UUID, p_token_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_rebuild_authority_projection(
        p_company_id, 'principal_token', p_token_id, p_request_id
    )
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_delegation_projection(
    p_company_id UUID, p_delegation_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_rebuild_authority_projection(
        p_company_id, 'delegation', p_delegation_id, p_request_id
    )
$$;

CREATE OR REPLACE FUNCTION public.company_export_authority_event_stream_head(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    expected_version BIGINT := 1;
    event_count BIGINT := 0;
    source_event_id UUID;
    head_hash TEXT := repeat('0', 64);
    frame JSONB;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_aggregate_kind NOT IN ('principal_token', 'delegation') THEN
        RAISE EXCEPTION 'unsupported authority event-stream aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    FOR event_row IN
        SELECT event.id AS event_id, event.aggregate_version,
               to_jsonb(event) AS event_json
          FROM public.company_authority_events AS event
         WHERE event.company_id = p_company_id
           AND event.aggregate_kind = p_aggregate_kind
           AND event.aggregate_id = p_aggregate_id
         ORDER BY event.aggregate_version
    LOOP
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'authority event-stream version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        frame := jsonb_build_array(
            'company_os.event_stream_head.v1', p_aggregate_kind,
            p_aggregate_id::TEXT, head_hash, event_row.event_json
        );
        head_hash := encode(sha256(convert_to(frame::TEXT, 'UTF8')), 'hex');
        source_event_id := event_row.event_id;
        expected_version := expected_version + 1;
        event_count := event_count + 1;
    END LOOP;
    IF event_count = 0 THEN
        RAISE EXCEPTION 'authority event-stream history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    RETURN jsonb_build_object(
        'schema', 'company_os.event_stream_head.v1',
        'company_id', p_company_id,
        'aggregate_kind', p_aggregate_kind,
        'aggregate_id', p_aggregate_id,
        'aggregate_version', expected_version - 1,
        'event_count', event_count,
        'source_event_id', source_event_id,
        'head_hash', head_hash
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_authority_event_schema(
    p_aggregate_kind TEXT,
    p_event_type TEXT,
    p_schema_version INTEGER,
    p_decoder_ref TEXT,
    p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER,
    p_upcaster_ref TEXT,
    p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing RECORD;
    normalized_event_type TEXT := btrim(p_event_type);
    normalized_decoder TEXT := btrim(p_decoder_ref);
    normalized_mode TEXT := lower(btrim(p_compatibility_mode));
    normalized_upcaster TEXT := NULLIF(btrim(p_upcaster_ref), '');
    normalized_migration TEXT := btrim(p_migration_ref);
BEGIN
    IF p_aggregate_kind NOT IN ('principal_token', 'delegation') THEN
        RAISE EXCEPTION 'unsupported authority schema aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'registering authority schemas requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_schema_version IS NULL OR p_schema_version <= 0
       OR COALESCE(normalized_event_type, '') = ''
       OR char_length(normalized_event_type) > 256
       OR normalized_event_type !~ ('^' || p_aggregate_kind || '[_][a-z0-9_]+[.]v[0-9]+$')
       OR COALESCE(normalized_decoder, '') = ''
       OR COALESCE(normalized_migration, '') = ''
       OR normalized_mode IS NULL
       OR normalized_mode NOT IN ('baseline', 'compatible', 'upcast', 'breaking') THEN
        RAISE EXCEPTION 'authority schema identity or compatibility is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT schema.* INTO existing
      FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = p_aggregate_kind
       AND schema.event_type = normalized_event_type
       AND schema.schema_version = p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster
           OR existing.migration_ref IS DISTINCT FROM normalized_migration THEN
            RAISE EXCEPTION 'authority schema identity is already bound to different evidence'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN jsonb_build_object(
            'aggregate_kind', existing.aggregate_kind, 'event_type', existing.event_type,
            'schema_version', existing.schema_version, 'decoder_ref', existing.decoder_ref,
            'compatibility_mode', existing.compatibility_mode,
            'predecessor_schema_version', existing.predecessor_schema_version,
            'upcaster_ref', existing.upcaster_ref, 'migration_ref', existing.migration_ref,
            'idempotent', TRUE
        );
    END IF;
    IF p_schema_version = 1 THEN
        IF normalized_mode <> 'baseline'
           OR p_predecessor_schema_version IS NOT NULL
           OR normalized_upcaster IS NOT NULL THEN
            RAISE EXCEPTION 'authority schema version 1 must be a baseline'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        IF normalized_mode = 'baseline'
           OR p_predecessor_schema_version IS NULL
           OR p_predecessor_schema_version <= 0
           OR p_predecessor_schema_version >= p_schema_version
           OR (normalized_mode = 'upcast' AND normalized_upcaster IS NULL)
           OR (normalized_mode <> 'upcast' AND normalized_upcaster IS NOT NULL)
           OR NOT EXISTS (
               SELECT 1 FROM public.company_event_schema_registry AS predecessor
                WHERE predecessor.aggregate_kind = p_aggregate_kind
                  AND regexp_replace(predecessor.event_type, E'\\.v[0-9]+$', '') =
                      regexp_replace(normalized_event_type, E'\\.v[0-9]+$', '')
                  AND predecessor.schema_version = p_predecessor_schema_version
           ) THEN
            RAISE EXCEPTION 'authority schema predecessor or upcaster is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    INSERT INTO public.company_event_schema_registry(
        aggregate_kind, event_type, schema_version, decoder_ref,
        compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
    ) VALUES (
        p_aggregate_kind, normalized_event_type, p_schema_version::SMALLINT,
        normalized_decoder, normalized_mode, p_predecessor_schema_version::SMALLINT,
        normalized_upcaster, normalized_migration
    );
    RETURN jsonb_build_object(
        'aggregate_kind', p_aggregate_kind, 'event_type', normalized_event_type,
        'schema_version', p_schema_version, 'decoder_ref', normalized_decoder,
        'compatibility_mode', normalized_mode,
        'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster, 'migration_ref', normalized_migration,
        'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_principal_token_replay_checkpoint(
    p_company_id UUID, p_token_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT * FROM public.company_current_authority_replay_checkpoint(
        p_company_id, 'principal_token', p_token_id
    )
$$;

CREATE OR REPLACE FUNCTION public.company_current_delegation_replay_checkpoint(
    p_company_id UUID, p_delegation_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT * FROM public.company_current_authority_replay_checkpoint(
        p_company_id, 'delegation', p_delegation_id
    )
$$;

CREATE OR REPLACE FUNCTION public.company_record_principal_token_replay_checkpoint(
    p_company_id UUID, p_token_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_record_authority_replay_checkpoint(
        p_company_id, 'principal_token', p_token_id, p_request_id
    )
$$;

CREATE OR REPLACE FUNCTION public.company_record_delegation_replay_checkpoint(
    p_company_id UUID, p_delegation_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_record_authority_replay_checkpoint(
        p_company_id, 'delegation', p_delegation_id, p_request_id
    )
$$;

ALTER FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID)
    RENAME TO company_export_event_stream_head_legacy_v15;
ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_legacy_v15;
ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_legacy_v15;
ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_legacy_v15;
ALTER FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
    RENAME TO company_register_event_schema_legacy_v15;

CREATE OR REPLACE FUNCTION public.company_export_event_stream_head(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('principal_token', 'delegation') THEN
        RETURN public.company_export_authority_event_stream_head(
            p_company_id, p_aggregate_kind, p_aggregate_id
        );
    END IF;
    RETURN public.company_export_event_stream_head_legacy_v15(
        p_company_id, p_aggregate_kind, p_aggregate_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('principal_token', 'delegation') THEN
        RETURN QUERY SELECT * FROM public.company_current_authority_replay_checkpoint(
            p_company_id, p_aggregate_kind, p_aggregate_id
        );
        RETURN;
    END IF;
    RETURN QUERY SELECT legacy.checkpoint_id, legacy.snapshot,
           legacy.aggregate_version, legacy.deleted, legacy.source_event_id
      FROM public.company_current_replay_checkpoint_legacy_v15(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS legacy;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('principal_token', 'delegation') THEN
        RETURN public.company_record_authority_replay_checkpoint(
            p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_legacy_v15(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_projection(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('principal_token', 'delegation') THEN
        RETURN public.company_rebuild_authority_projection(
            p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_legacy_v15(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_event_schema(
    p_aggregate_kind TEXT, p_event_type TEXT, p_schema_version INTEGER,
    p_decoder_ref TEXT, p_compatibility_mode TEXT, p_predecessor_schema_version INTEGER,
    p_upcaster_ref TEXT, p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('principal_token', 'delegation') THEN
        RETURN public.company_register_authority_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    RETURN public.company_register_event_schema_legacy_v15(
        p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
        p_compatibility_mode, p_predecessor_schema_version,
        p_upcaster_ref, p_migration_ref
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_authority_token_fingerprint(TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_text_digest(TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_trusted_setting(TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_safe_json(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_assert_tenant(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_snapshot_normalize(TEXT, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_snapshot_from_row(TEXT, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_snapshot_is_valid(TEXT, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_event_provenance_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_events_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_append_baseline(TEXT, UUID, UUID, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_append_transition(TEXT, UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_after_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_after_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_authority(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_principal_token(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_delegation(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_delegation_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_authority_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_authority_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_authority_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_principal_token_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_delegation_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_authority_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_authority_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_principal_token_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_delegation_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_principal_token_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_delegation_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_authority_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_authority_projection(UUID, TEXT, UUID, UUID),
            public.company_register_authority_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_authority_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_authority(UUID, TEXT, UUID),
            public.company_replay_principal_token(UUID, UUID),
            public.company_replay_delegation(UUID, UUID),
            public.company_principal_token_projection_drift(UUID, UUID),
            public.company_delegation_projection_drift(UUID, UUID),
            public.company_current_authority_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_authority_event_stream_head(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_authority_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_authority(UUID, TEXT, UUID),
            public.company_replay_principal_token(UUID, UUID),
            public.company_replay_delegation(UUID, UUID),
            public.company_principal_token_projection_drift(UUID, UUID),
            public.company_delegation_projection_drift(UUID, UUID),
            public.company_current_authority_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_authority_event_stream_head(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_replay_principal_token(UUID, UUID) IS
    'Deterministic principal-token replay; token hash bytes never enter canonical history.';
COMMENT ON FUNCTION public.company_replay_delegation(UUID, UUID) IS
    'Deterministic delegation replay with recursively redacted metadata.';
COMMENT ON FUNCTION public.company_rebuild_authority_projection(UUID, TEXT, UUID, UUID) IS
    'Admin-only authority projection repair; principal-token escrow fingerprint drift fails closed.';
