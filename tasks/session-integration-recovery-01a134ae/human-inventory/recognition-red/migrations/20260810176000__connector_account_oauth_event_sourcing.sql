-- Credential-safe immutable history for connector accounts and OAuth callback state.
--
-- The live rows remain the encrypted secret escrow and hot projection.  Canonical
-- history records only safe configuration/lifecycle fields plus deterministic
-- digests and presence bits for credential material.  Replay and repair never
-- read or write plaintext/encrypted auth_state, refresh_token, oauth_state, or
-- token metadata.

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
            'context_policy', 'shared_thread_session', 'agent_channel_membership'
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
            'context_policy', 'shared_thread_session', 'agent_channel_membership'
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
            'context_policy', 'shared_thread_session', 'agent_channel_membership'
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
            'context_policy', 'shared_thread_session', 'agent_channel_membership'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
)
VALUES
    ('connector_account', 'connector_account_baseline.v1', 1,
        'company_replay_connector_account', 'baseline', NULL, NULL,
        'migration:20260810176000'),
    ('connector_account', 'connector_account_changed.v1', 1,
        'company_replay_connector_account', 'baseline', NULL, NULL,
        'migration:20260810176000'),
    ('connector_account', 'connector_account_deleted.v1', 1,
        'company_replay_connector_account', 'baseline', NULL, NULL,
        'migration:20260810176000'),
    ('connector_oauth_state', 'connector_oauth_state_baseline.v1', 1,
        'company_replay_connector_oauth_state', 'baseline', NULL, NULL,
        'migration:20260810176000'),
    ('connector_oauth_state', 'connector_oauth_state_changed.v1', 1,
        'company_replay_connector_oauth_state', 'baseline', NULL, NULL,
        'migration:20260810176000'),
    ('connector_oauth_state', 'connector_oauth_state_deleted.v1', 1,
        'company_replay_connector_oauth_state', 'baseline', NULL, NULL,
        'migration:20260810176000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_connector_secret_digest(
    p_secret TEXT
) RETURNS TEXT
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE WHEN p_secret IS NULL THEN NULL
                ELSE encode(sha256(convert_to(p_secret, 'UTF8')), 'hex') END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_json_digest(
    p_value JSONB
) RETURNS TEXT
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT encode(sha256(convert_to(COALESCE(p_value, '{}'::JSONB)::TEXT, 'UTF8')), 'hex')
$$;

-- Reuse the routine redaction contract for connector metadata/token metadata;
-- raw auth/token envelopes are never passed through this function because they
-- are represented only by digest and presence fields below.
CREATE OR REPLACE FUNCTION public.company_connector_safe_json(
    p_value JSONB
) RETURNS JSONB
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_routine_redact_json(COALESCE(p_value, '{}'::JSONB))
$$;

CREATE OR REPLACE FUNCTION public.company_connector_account_snapshot_normalize(
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE WHEN p_snapshot IS NULL THEN NULL ELSE jsonb_build_object(
        'id', p_snapshot -> 'id',
        'company_id', p_snapshot -> 'company_id',
        'provider', p_snapshot -> 'provider',
        'account_ref', p_snapshot -> 'account_ref',
        'status', p_snapshot -> 'status',
        'config_meta', p_snapshot -> 'config_meta',
        'connector_key', p_snapshot -> 'connector_key',
        'user_ref', p_snapshot -> 'user_ref',
        'account_label', p_snapshot -> 'account_label',
        'credential_provider_key', p_snapshot -> 'credential_provider_key',
        'scopes', p_snapshot -> 'scopes',
        'auth_state_digest', p_snapshot -> 'auth_state_digest',
        'auth_state_present', p_snapshot -> 'auth_state_present',
        'refresh_token_digest', p_snapshot -> 'refresh_token_digest',
        'refresh_token_present', p_snapshot -> 'refresh_token_present',
        'access_token_hint_present', p_snapshot -> 'access_token_hint_present',
        'token_refresh_status', p_snapshot -> 'token_refresh_status',
        'token_expires_at', p_snapshot -> 'token_expires_at',
        'token_last_refreshed_at', p_snapshot -> 'token_last_refreshed_at',
        'token_refresh_generation', p_snapshot -> 'token_refresh_generation',
        'last_success_at', p_snapshot -> 'last_success_at',
        'last_failure_at', p_snapshot -> 'last_failure_at',
        'last_error', p_snapshot -> 'last_error',
        'created_at', p_snapshot -> 'created_at',
        'updated_at', p_snapshot -> 'updated_at'
    ) END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_account_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT p_snapshot IS NOT NULL
       AND jsonb_typeof(p_snapshot) = 'object'
       AND pg_column_size(p_snapshot) <= 65536
       AND p_snapshot ?& ARRAY[
           'id', 'company_id', 'provider', 'account_ref', 'status', 'config_meta',
           'connector_key', 'user_ref', 'account_label', 'credential_provider_key',
           'scopes', 'auth_state_digest', 'auth_state_present', 'refresh_token_digest',
           'refresh_token_present', 'access_token_hint_present', 'token_refresh_status',
           'token_expires_at', 'token_last_refreshed_at', 'token_refresh_generation',
           'last_success_at', 'last_failure_at', 'last_error', 'created_at', 'updated_at'
       ]
       AND jsonb_typeof(p_snapshot -> 'id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'provider') = 'string'
       AND btrim(p_snapshot ->> 'provider') <> ''
       AND jsonb_typeof(p_snapshot -> 'account_ref') = 'string'
       AND btrim(p_snapshot ->> 'account_ref') <> ''
       AND jsonb_typeof(p_snapshot -> 'status') = 'string'
       AND jsonb_typeof(p_snapshot -> 'config_meta') = 'object'
       AND jsonb_typeof(p_snapshot -> 'scopes') = 'array'
       AND jsonb_typeof(p_snapshot -> 'auth_state_digest') = 'string'
       AND (p_snapshot ->> 'auth_state_digest') ~ '^[0-9a-f]{64}$'
       AND jsonb_typeof(p_snapshot -> 'auth_state_present') = 'boolean'
       AND jsonb_typeof(p_snapshot -> 'refresh_token_digest') IN ('string', 'null')
       AND (p_snapshot ->> 'refresh_token_digest' IS NULL
            OR (p_snapshot ->> 'refresh_token_digest') ~ '^[0-9a-f]{64}$')
       AND jsonb_typeof(p_snapshot -> 'refresh_token_present') = 'boolean'
       AND ((p_snapshot ->> 'refresh_token_digest' IS NULL)
            = NOT (p_snapshot ->> 'refresh_token_present')::BOOLEAN)
       AND jsonb_typeof(p_snapshot -> 'access_token_hint_present') = 'boolean'
       AND jsonb_typeof(p_snapshot -> 'token_refresh_status') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'token_expires_at') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'token_last_refreshed_at') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'token_refresh_generation') = 'number'
       AND (p_snapshot ->> 'token_refresh_generation') ~ '^[0-9]+$'
       AND jsonb_typeof(p_snapshot -> 'last_success_at') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'last_failure_at') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'last_error') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
       AND jsonb_typeof(p_snapshot -> 'updated_at') = 'string'
$$;

CREATE OR REPLACE FUNCTION public.company_connector_account_current_snapshot(
    p_company_id UUID, p_account_id UUID
) RETURNS JSONB
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_connector_account_snapshot_normalize(jsonb_build_object(
        'id', account.id,
        'company_id', account.company_id,
        'provider', account.provider,
        'account_ref', account.account_ref,
        'status', account.status,
        'config_meta', public.company_connector_safe_json(account.config_meta),
        'connector_key', account.connector_key,
        'user_ref', account.user_ref,
        'account_label', account.account_label,
        'credential_provider_key', account.credential_provider_key,
        'scopes', account.scopes,
        'auth_state_digest', public.company_connector_json_digest(account.auth_state),
        'auth_state_present', account.auth_state <> '{}'::JSONB,
        'refresh_token_digest', public.company_connector_secret_digest(account.refresh_token),
        'refresh_token_present', account.refresh_token IS NOT NULL,
        'access_token_hint_present', account.access_token_hint IS NOT NULL,
        'token_refresh_status', account.token_refresh_status,
        'token_expires_at', account.token_expires_at,
        'token_last_refreshed_at', account.token_last_refreshed_at,
        'token_refresh_generation', account.token_refresh_generation,
        'last_success_at', account.last_success_at,
        'last_failure_at', account.last_failure_at,
        'last_error', public.company_connector_safe_json(to_jsonb(account.last_error)) #>> '{}',
        'created_at', account.created_at,
        'updated_at', account.updated_at
    ))
      FROM public.connector_accounts AS account
     WHERE account.company_id = p_company_id AND account.id = p_account_id
$$;

CREATE OR REPLACE FUNCTION public.company_connector_account_snapshot_from_row(
    p_row JSONB
) RETURNS JSONB
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_connector_account_snapshot_normalize(jsonb_build_object(
        'id', p_row -> 'id', 'company_id', p_row -> 'company_id',
        'provider', p_row -> 'provider', 'account_ref', p_row -> 'account_ref',
        'status', p_row -> 'status',
        'config_meta', public.company_connector_safe_json(p_row -> 'config_meta'),
        'connector_key', p_row -> 'connector_key', 'user_ref', p_row -> 'user_ref',
        'account_label', p_row -> 'account_label',
        'credential_provider_key', p_row -> 'credential_provider_key',
        'scopes', COALESCE(p_row -> 'scopes', '[]'::JSONB),
        'auth_state_digest', public.company_connector_json_digest(p_row -> 'auth_state'),
        'auth_state_present', COALESCE(p_row -> 'auth_state', '{}'::JSONB) <> '{}'::JSONB,
        'refresh_token_digest', public.company_connector_secret_digest(p_row ->> 'refresh_token'),
        'refresh_token_present', p_row ->> 'refresh_token' IS NOT NULL,
        'access_token_hint_present', p_row ->> 'access_token_hint' IS NOT NULL,
        'token_refresh_status', p_row -> 'token_refresh_status',
        'token_expires_at', p_row -> 'token_expires_at',
        'token_last_refreshed_at', p_row -> 'token_last_refreshed_at',
        'token_refresh_generation', COALESCE(p_row -> 'token_refresh_generation', '0'::JSONB),
        'last_success_at', p_row -> 'last_success_at',
        'last_failure_at', p_row -> 'last_failure_at',
        'last_error', public.company_connector_safe_json(p_row -> 'last_error') #>> '{}',
        'created_at', p_row -> 'created_at', 'updated_at', p_row -> 'updated_at'
    ))
$$;

CREATE OR REPLACE FUNCTION public.company_connector_account_current_snapshot(
    p_company_id UUID, p_account_id UUID
) RETURNS JSONB
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_connector_account_snapshot_from_row(to_jsonb(account))
      FROM public.connector_accounts AS account
     WHERE account.company_id = p_company_id AND account.id = p_account_id
$$;

CREATE OR REPLACE FUNCTION public.company_connector_oauth_state_snapshot_normalize(
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE WHEN p_snapshot IS NULL THEN NULL ELSE jsonb_build_object(
        'id', p_snapshot -> 'id',
        'company_id', p_snapshot -> 'company_id',
        'connector_id', p_snapshot -> 'connector_id',
        'state_id', p_snapshot -> 'state_id',
        'oauth_state_digest', p_snapshot -> 'oauth_state_digest',
        'oauth_state_present', p_snapshot -> 'oauth_state_present',
        'callback_verified', p_snapshot -> 'callback_verified',
        'connected', p_snapshot -> 'connected',
        'expires_at', p_snapshot -> 'expires_at',
        'callback_error_digest', p_snapshot -> 'callback_error_digest',
        'callback_error_present', p_snapshot -> 'callback_error_present',
        'token_meta', p_snapshot -> 'token_meta',
        'created_at', p_snapshot -> 'created_at',
        'updated_at', p_snapshot -> 'updated_at'
    ) END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_oauth_state_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT p_snapshot IS NOT NULL
       AND jsonb_typeof(p_snapshot) = 'object'
       AND pg_column_size(p_snapshot) <= 32768
       AND p_snapshot ?& ARRAY[
           'id', 'company_id', 'connector_id', 'state_id', 'oauth_state_digest',
           'oauth_state_present', 'callback_verified', 'connected', 'expires_at',
           'callback_error_digest', 'callback_error_present', 'token_meta', 'created_at', 'updated_at'
       ]
       AND jsonb_typeof(p_snapshot -> 'id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'connector_id') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'state_id') = 'string'
       AND btrim(p_snapshot ->> 'state_id') <> ''
       AND jsonb_typeof(p_snapshot -> 'oauth_state_digest') = 'string'
       AND (p_snapshot ->> 'oauth_state_digest') ~ '^[0-9a-f]{64}$'
       AND jsonb_typeof(p_snapshot -> 'oauth_state_present') = 'boolean'
       AND jsonb_typeof(p_snapshot -> 'callback_verified') = 'boolean'
       AND jsonb_typeof(p_snapshot -> 'connected') = 'boolean'
       AND jsonb_typeof(p_snapshot -> 'expires_at') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'callback_error_digest') IN ('string', 'null')
       AND (p_snapshot ->> 'callback_error_digest' IS NULL
            OR (p_snapshot ->> 'callback_error_digest') ~ '^[0-9a-f]{64}$')
       AND jsonb_typeof(p_snapshot -> 'callback_error_present') = 'boolean'
       AND ((p_snapshot ->> 'callback_error_digest' IS NULL)
            = NOT (p_snapshot ->> 'callback_error_present')::BOOLEAN)
       AND jsonb_typeof(p_snapshot -> 'token_meta') = 'object'
       AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
       AND jsonb_typeof(p_snapshot -> 'updated_at') = 'string'
$$;

CREATE OR REPLACE FUNCTION public.company_connector_oauth_state_current_snapshot(
    p_company_id UUID, p_state_id UUID
) RETURNS JSONB
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_connector_oauth_state_snapshot_normalize(jsonb_build_object(
        'id', state.id,
        'company_id', state.company_id,
        'connector_id', state.connector_id,
        'state_id', state.state_id,
        'oauth_state_digest', public.company_connector_secret_digest(state.oauth_state),
        'oauth_state_present', state.oauth_state <> '',
        'callback_verified', state.callback_verified,
        'connected', state.connected,
        'expires_at', state.expires_at,
        'callback_error_digest', public.company_connector_secret_digest(state.callback_error),
        'callback_error_present', state.callback_error IS NOT NULL,
        'token_meta', public.company_connector_safe_json(state.token_meta),
        'created_at', state.created_at,
        'updated_at', state.updated_at
    ))
      FROM public.company_connector_oauth_states AS state
     WHERE state.company_id = p_company_id AND state.id = p_state_id
$$;

CREATE OR REPLACE FUNCTION public.company_connector_oauth_state_snapshot_from_row(
    p_row JSONB
) RETURNS JSONB
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_connector_oauth_state_snapshot_normalize(jsonb_build_object(
        'id', p_row -> 'id', 'company_id', p_row -> 'company_id',
        'connector_id', p_row -> 'connector_id', 'state_id', p_row -> 'state_id',
        'oauth_state_digest', public.company_connector_secret_digest(p_row ->> 'oauth_state'),
        'oauth_state_present', COALESCE(p_row ->> 'oauth_state', '') <> '',
        'callback_verified', p_row -> 'callback_verified', 'connected', p_row -> 'connected',
        'expires_at', p_row -> 'expires_at',
        'callback_error_digest', public.company_connector_secret_digest(p_row ->> 'callback_error'),
        'callback_error_present', p_row ->> 'callback_error' IS NOT NULL,
        'token_meta', public.company_connector_safe_json(p_row -> 'token_meta'),
        'created_at', p_row -> 'created_at', 'updated_at', p_row -> 'updated_at'
    ))
$$;

CREATE OR REPLACE FUNCTION public.company_connector_oauth_state_current_snapshot(
    p_company_id UUID, p_state_id UUID
) RETURNS JSONB
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_connector_oauth_state_snapshot_from_row(to_jsonb(state))
      FROM public.company_connector_oauth_states AS state
     WHERE state.company_id = p_company_id AND state.id = p_state_id
$$;

CREATE TABLE public.company_connector_account_events (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id            UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    account_id            UUID NOT NULL,
    aggregate_version     BIGINT NOT NULL,
    event_type            TEXT NOT NULL,
    schema_version        SMALLINT NOT NULL DEFAULT 1,
    from_snapshot         JSONB,
    snapshot              JSONB,
    actor                 TEXT NOT NULL,
    reason                TEXT,
    source_revision       TEXT,
    causation_id          UUID,
    correlation_id        UUID,
    idempotency_key       TEXT,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_connector_account_events_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_connector_account_events_schema_chk CHECK (schema_version = 1),
    CONSTRAINT company_connector_account_events_kind_chk CHECK (event_type IN (
        'connector_account_baseline.v1', 'connector_account_changed.v1',
        'connector_account_deleted.v1'
    )),
    CONSTRAINT company_connector_account_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 512),
    CONSTRAINT company_connector_account_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_connector_account_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_connector_account_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL OR (btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512)
    ),
    CONSTRAINT company_connector_account_events_shape_chk CHECK (
        (event_type = 'connector_account_baseline.v1' AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'connector_account_changed.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'connector_account_deleted.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_connector_account_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR public.company_connector_account_snapshot_is_valid(from_snapshot))
        AND (snapshot IS NULL OR public.company_connector_account_snapshot_is_valid(snapshot))
    ),
    CONSTRAINT company_connector_account_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(from_snapshot, company_id, account_id, 'id')
        AND public.company_replay_snapshot_identity_matches(snapshot, company_id, account_id, 'id')
    ),
    CONSTRAINT company_connector_account_events_version_uq
        UNIQUE (company_id, account_id, aggregate_version)
);

CREATE INDEX company_connector_account_events_replay_idx
    ON public.company_connector_account_events(company_id, account_id, aggregate_version);
CREATE UNIQUE INDEX company_connector_account_events_idempotency_uq
    ON public.company_connector_account_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

CREATE TABLE public.company_connector_oauth_state_events (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id            UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    oauth_state_id        UUID NOT NULL,
    aggregate_version     BIGINT NOT NULL,
    event_type            TEXT NOT NULL,
    schema_version        SMALLINT NOT NULL DEFAULT 1,
    from_snapshot         JSONB,
    snapshot              JSONB,
    actor                 TEXT NOT NULL,
    reason                TEXT,
    source_revision       TEXT,
    causation_id          UUID,
    correlation_id        UUID,
    idempotency_key       TEXT,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_connector_oauth_state_events_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_connector_oauth_state_events_schema_chk CHECK (schema_version = 1),
    CONSTRAINT company_connector_oauth_state_events_kind_chk CHECK (event_type IN (
        'connector_oauth_state_baseline.v1', 'connector_oauth_state_changed.v1',
        'connector_oauth_state_deleted.v1'
    )),
    CONSTRAINT company_connector_oauth_state_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 512),
    CONSTRAINT company_connector_oauth_state_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_connector_oauth_state_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_connector_oauth_state_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL OR (btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512)
    ),
    CONSTRAINT company_connector_oauth_state_events_shape_chk CHECK (
        (event_type = 'connector_oauth_state_baseline.v1' AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'connector_oauth_state_changed.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'connector_oauth_state_deleted.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_connector_oauth_state_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR public.company_connector_oauth_state_snapshot_is_valid(from_snapshot))
        AND (snapshot IS NULL OR public.company_connector_oauth_state_snapshot_is_valid(snapshot))
    ),
    CONSTRAINT company_connector_oauth_state_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(from_snapshot, company_id, oauth_state_id, 'id')
        AND public.company_replay_snapshot_identity_matches(snapshot, company_id, oauth_state_id, 'id')
    ),
    CONSTRAINT company_connector_oauth_state_events_version_uq
        UNIQUE (company_id, oauth_state_id, aggregate_version)
);

CREATE INDEX company_connector_oauth_state_events_replay_idx
    ON public.company_connector_oauth_state_events(company_id, oauth_state_id, aggregate_version);
CREATE UNIQUE INDEX company_connector_oauth_state_events_idempotency_uq
    ON public.company_connector_oauth_state_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_connector_account_events IS
    'Immutable connector-account safe snapshots; credential envelopes are represented only by digests/presence.';
COMMENT ON TABLE public.company_connector_oauth_state_events IS
    'Immutable OAuth callback lifecycle snapshots; oauth_state/token metadata bytes never enter the ledger.';

INSERT INTO public.company_connector_account_events(
    company_id, account_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT account.company_id, account.id, 1, 'connector_account_baseline.v1', 1, NULL,
       public.company_connector_account_current_snapshot(account.company_id, account.id),
       'migration:20260810176000', 'migration boundary baseline', '20260810176000'
  FROM public.connector_accounts AS account
 ORDER BY account.company_id, account.id;

INSERT INTO public.company_connector_oauth_state_events(
    company_id, oauth_state_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT state.company_id, state.id, 1, 'connector_oauth_state_baseline.v1', 1, NULL,
       public.company_connector_oauth_state_current_snapshot(state.company_id, state.id),
       'migration:20260810176000', 'migration boundary baseline', '20260810176000'
  FROM public.company_connector_oauth_states AS state
 ORDER BY state.company_id, state.id;

CREATE OR REPLACE FUNCTION public.company_connector_event_provenance_before_insert()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_aggregate_kind TEXT := CASE TG_TABLE_NAME
        WHEN 'company_connector_account_events' THEN 'connector_account'
        WHEN 'company_connector_oauth_state_events' THEN 'connector_oauth_state'
        ELSE NULL END;
    raw_causation TEXT := NULLIF(current_setting('hsm.event_causation_id', true), '');
    raw_correlation TEXT := NULLIF(current_setting('hsm.event_correlation_id', true), '');
    raw_idempotency TEXT := NULLIF(btrim(current_setting('hsm.event_idempotency_key', true)), '');
BEGIN
    IF v_aggregate_kind IS NULL THEN
        RAISE EXCEPTION 'unsupported connector event table %', TG_TABLE_NAME
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.causation_id IS NULL AND raw_causation IS NOT NULL THEN NEW.causation_id := raw_causation::UUID; END IF;
    IF NEW.correlation_id IS NULL AND raw_correlation IS NOT NULL THEN NEW.correlation_id := raw_correlation::UUID; END IF;
    IF NEW.idempotency_key IS NULL AND raw_idempotency IS NOT NULL THEN
        NEW.idempotency_key := raw_idempotency;
    ELSIF NEW.idempotency_key IS NOT NULL THEN
        NEW.idempotency_key := btrim(NEW.idempotency_key);
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.company_event_schema_registry AS schema
         WHERE schema.aggregate_kind = v_aggregate_kind
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION 'unsupported connector event schema: %, version %',
            NEW.event_type, NEW.schema_version USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_account_append_baseline(
    p_company_id UUID, p_account_id UUID, p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE normalized JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('connector_account') THEN RETURN; END IF;
    normalized := public.company_connector_account_snapshot_normalize(p_snapshot);
    IF NOT public.company_connector_account_snapshot_is_valid(normalized)
       OR NOT public.company_replay_snapshot_identity_matches(normalized, p_company_id, p_account_id, 'id') THEN
        RAISE EXCEPTION 'connector-account baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_connector_account_events(
        company_id, account_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_account_id, 1, 'connector_account_baseline.v1', 1, NULL, normalized,
        COALESCE(NULLIF(current_setting('hsm.connector_account_event_actor', true), ''),
                 NULLIF(current_setting('hsm.event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.connector_account_event_reason', true), ''),
        NULLIF(current_setting('hsm.connector_account_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_account_append_transition(
    p_company_id UUID, p_account_id UUID, p_from_snapshot JSONB, p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE previous_event RECORD; normalized_from JSONB; normalized_to JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('connector_account') THEN RETURN; END IF;
    normalized_from := public.company_connector_account_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_connector_account_snapshot_normalize(p_to_snapshot);
    IF p_to_snapshot IS NOT NULL AND normalized_to IS NOT DISTINCT FROM normalized_from THEN RETURN; END IF;
    IF NOT public.company_connector_account_snapshot_is_valid(normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(normalized_from, p_company_id, p_account_id, 'id')
       OR (p_to_snapshot IS NOT NULL AND (
           NOT public.company_connector_account_snapshot_is_valid(normalized_to)
           OR NOT public.company_replay_snapshot_identity_matches(normalized_to, p_company_id, p_account_id, 'id')
       )) THEN
        RAISE EXCEPTION 'connector-account transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot INTO previous_event
      FROM public.company_connector_account_events AS event
     WHERE event.company_id = p_company_id AND event.account_id = p_account_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    IF NOT FOUND THEN RAISE EXCEPTION 'connector-account history has no baseline' USING ERRCODE = 'check_violation'; END IF;
    IF previous_event.event_type = 'connector_account_deleted.v1' THEN
        RAISE EXCEPTION 'deleted connector-account history cannot be extended' USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION 'connector-account projection drift at event version %', previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_connector_account_events(
        company_id, account_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_account_id, previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL THEN 'connector_account_deleted.v1'
             ELSE 'connector_account_changed.v1' END,
        1, normalized_from, CASE WHEN p_to_snapshot IS NULL THEN NULL ELSE normalized_to END,
        COALESCE(NULLIF(current_setting('hsm.connector_account_event_actor', true), ''),
                 NULLIF(current_setting('hsm.event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.connector_account_event_reason', true), ''),
        NULLIF(current_setting('hsm.connector_account_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_oauth_state_append_baseline(
    p_company_id UUID, p_state_id UUID, p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE normalized JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('connector_oauth_state') THEN RETURN; END IF;
    normalized := public.company_connector_oauth_state_snapshot_normalize(p_snapshot);
    IF NOT public.company_connector_oauth_state_snapshot_is_valid(normalized)
       OR NOT public.company_replay_snapshot_identity_matches(normalized, p_company_id, p_state_id, 'id') THEN
        RAISE EXCEPTION 'connector OAuth-state baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_connector_oauth_state_events(
        company_id, oauth_state_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_state_id, 1, 'connector_oauth_state_baseline.v1', 1, NULL, normalized,
        COALESCE(NULLIF(current_setting('hsm.connector_oauth_state_event_actor', true), ''),
                 NULLIF(current_setting('hsm.event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.connector_oauth_state_event_reason', true), ''),
        NULLIF(current_setting('hsm.connector_oauth_state_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_oauth_state_append_transition(
    p_company_id UUID, p_state_id UUID, p_from_snapshot JSONB, p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE previous_event RECORD; normalized_from JSONB; normalized_to JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('connector_oauth_state') THEN RETURN; END IF;
    normalized_from := public.company_connector_oauth_state_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_connector_oauth_state_snapshot_normalize(p_to_snapshot);
    IF p_to_snapshot IS NOT NULL AND normalized_to IS NOT DISTINCT FROM normalized_from THEN RETURN; END IF;
    IF NOT public.company_connector_oauth_state_snapshot_is_valid(normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(normalized_from, p_company_id, p_state_id, 'id')
       OR (p_to_snapshot IS NOT NULL AND (
           NOT public.company_connector_oauth_state_snapshot_is_valid(normalized_to)
           OR NOT public.company_replay_snapshot_identity_matches(normalized_to, p_company_id, p_state_id, 'id')
       )) THEN
        RAISE EXCEPTION 'connector OAuth-state transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot INTO previous_event
      FROM public.company_connector_oauth_state_events AS event
     WHERE event.company_id = p_company_id AND event.oauth_state_id = p_state_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    IF NOT FOUND THEN RAISE EXCEPTION 'connector OAuth-state history has no baseline' USING ERRCODE = 'check_violation'; END IF;
    IF previous_event.event_type = 'connector_oauth_state_deleted.v1' THEN
        RAISE EXCEPTION 'deleted connector OAuth-state history cannot be extended' USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION 'connector OAuth-state projection drift at event version %', previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_connector_oauth_state_events(
        company_id, oauth_state_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_state_id, previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL THEN 'connector_oauth_state_deleted.v1'
             ELSE 'connector_oauth_state_changed.v1' END,
        1, normalized_from, CASE WHEN p_to_snapshot IS NULL THEN NULL ELSE normalized_to END,
        COALESCE(NULLIF(current_setting('hsm.connector_oauth_state_event_actor', true), ''),
                 NULLIF(current_setting('hsm.event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.connector_oauth_state_event_reason', true), ''),
        NULLIF(current_setting('hsm.connector_oauth_state_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_account_baseline_before_insert()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_connector_account_append_baseline(
        NEW.company_id, NEW.id, public.company_connector_account_snapshot_from_row(to_jsonb(NEW))
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_account_before_update()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('connector_account') THEN RETURN NEW; END IF;
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.provider IS DISTINCT FROM OLD.provider OR NEW.account_ref IS DISTINCT FROM OLD.account_ref THEN
        RAISE EXCEPTION 'connector-account identity is immutable' USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_connector_account_append_transition(
        OLD.company_id, OLD.id,
        public.company_connector_account_snapshot_from_row(to_jsonb(OLD)),
        public.company_connector_account_snapshot_from_row(to_jsonb(NEW))
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_account_before_delete()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('connector_account') THEN RETURN OLD; END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN RETURN OLD; END IF;
    PERFORM public.company_connector_account_append_transition(
        OLD.company_id, OLD.id, public.company_connector_account_snapshot_from_row(to_jsonb(OLD)), NULL
    );
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_oauth_state_baseline_before_insert()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_connector_oauth_state_append_baseline(
        NEW.company_id, NEW.id, public.company_connector_oauth_state_snapshot_from_row(to_jsonb(NEW))
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_oauth_state_before_update()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('connector_oauth_state') THEN RETURN NEW; END IF;
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.state_id IS DISTINCT FROM OLD.state_id THEN
        RAISE EXCEPTION 'connector OAuth-state identity is immutable' USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_connector_oauth_state_append_transition(
        OLD.company_id, OLD.id,
        public.company_connector_oauth_state_snapshot_from_row(to_jsonb(OLD)),
        public.company_connector_oauth_state_snapshot_from_row(to_jsonb(NEW))
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_oauth_state_before_delete()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('connector_oauth_state') THEN RETURN OLD; END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN RETURN OLD; END IF;
    PERFORM public.company_connector_oauth_state_append_transition(
        OLD.company_id, OLD.id,
        public.company_connector_oauth_state_snapshot_from_row(to_jsonb(OLD)), NULL
    );
    RETURN OLD;
END
$$;

DROP TRIGGER IF EXISTS company_connector_account_events_provenance_before_insert
    ON public.company_connector_account_events;
CREATE TRIGGER company_connector_account_events_provenance_before_insert
    BEFORE INSERT ON public.company_connector_account_events FOR EACH ROW
    EXECUTE FUNCTION public.company_connector_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_connector_account_events_append_only ON public.company_connector_account_events;
CREATE TRIGGER company_connector_account_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_connector_account_events FOR EACH ROW
    EXECUTE FUNCTION public.company_connector_events_forbid_mutation();
DROP TRIGGER IF EXISTS company_connector_oauth_state_events_provenance_before_insert
    ON public.company_connector_oauth_state_events;
CREATE TRIGGER company_connector_oauth_state_events_provenance_before_insert
    BEFORE INSERT ON public.company_connector_oauth_state_events FOR EACH ROW
    EXECUTE FUNCTION public.company_connector_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_connector_oauth_state_events_append_only ON public.company_connector_oauth_state_events;
CREATE TRIGGER company_connector_oauth_state_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_connector_oauth_state_events FOR EACH ROW
    EXECUTE FUNCTION public.company_connector_events_forbid_mutation();

DROP TRIGGER IF EXISTS company_connector_account_baseline_before_insert ON public.connector_accounts;
CREATE TRIGGER company_connector_account_baseline_before_insert
    BEFORE INSERT ON public.connector_accounts FOR EACH ROW
    EXECUTE FUNCTION public.company_connector_account_baseline_before_insert();
DROP TRIGGER IF EXISTS company_connector_account_before_update ON public.connector_accounts;
CREATE TRIGGER company_connector_account_before_update
    BEFORE UPDATE ON public.connector_accounts FOR EACH ROW
    EXECUTE FUNCTION public.company_connector_account_before_update();
DROP TRIGGER IF EXISTS company_connector_account_before_delete ON public.connector_accounts;
CREATE TRIGGER company_connector_account_before_delete
    BEFORE DELETE ON public.connector_accounts FOR EACH ROW
    EXECUTE FUNCTION public.company_connector_account_before_delete();

DROP TRIGGER IF EXISTS company_connector_oauth_state_baseline_before_insert
    ON public.company_connector_oauth_states;
CREATE TRIGGER company_connector_oauth_state_baseline_before_insert
    BEFORE INSERT ON public.company_connector_oauth_states FOR EACH ROW
    EXECUTE FUNCTION public.company_connector_oauth_state_baseline_before_insert();
DROP TRIGGER IF EXISTS company_connector_oauth_state_before_update ON public.company_connector_oauth_states;
CREATE TRIGGER company_connector_oauth_state_before_update
    BEFORE UPDATE ON public.company_connector_oauth_states FOR EACH ROW
    EXECUTE FUNCTION public.company_connector_oauth_state_before_update();
DROP TRIGGER IF EXISTS company_connector_oauth_state_before_delete ON public.company_connector_oauth_states;
CREATE TRIGGER company_connector_oauth_state_before_delete
    BEFORE DELETE ON public.company_connector_oauth_states FOR EACH ROW
    EXECUTE FUNCTION public.company_connector_oauth_state_before_delete();

ALTER TABLE public.company_connector_account_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_connector_account_events;
CREATE POLICY company_isolation ON public.company_connector_account_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
ALTER TABLE public.company_connector_oauth_state_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_connector_oauth_state_events;
CREATE POLICY company_isolation ON public.company_connector_oauth_state_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
REVOKE INSERT, UPDATE, DELETE ON public.company_connector_account_events FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_connector_oauth_state_events FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_replay_connector_account(
    p_company_id UUID, p_account_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE event_row RECORD; expected_version BIGINT := 1; accumulated_snapshot JSONB;
DECLARE saw_event BOOLEAN := FALSE; saw_tombstone BOOLEAN := FALSE;
BEGIN
    FOR event_row IN
        SELECT event.aggregate_version, event.event_type, event.from_snapshot, event.snapshot
          FROM public.company_connector_account_events AS event
         WHERE event.company_id = p_company_id AND event.account_id = p_account_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'connector-account event version gap: expected %, found %', expected_version,
                event_row.aggregate_version USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_connector_account_snapshot_is_valid(event_row.from_snapshot) THEN
            RAISE EXCEPTION 'connector-account predecessor shape is invalid' USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_connector_account_snapshot_is_valid(event_row.snapshot) THEN
            RAISE EXCEPTION 'connector-account snapshot shape is invalid' USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_account_id, 'id', 'connector-account predecessor');
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_account_id, 'id', 'connector-account snapshot');
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'connector_account_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'connector-account version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'connector-account history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'connector-account predecessor mismatch at version %', event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'connector_account_changed.v1' AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'connector_account_deleted.v1' AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL; saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported connector-account event shape at version %', event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN RAISE EXCEPTION 'connector-account history not found' USING ERRCODE = 'no_data_found'; END IF;
    snapshot := accumulated_snapshot; aggregate_version := expected_version - 1; deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_connector_oauth_state(
    p_company_id UUID, p_state_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE event_row RECORD; expected_version BIGINT := 1; accumulated_snapshot JSONB;
DECLARE saw_event BOOLEAN := FALSE; saw_tombstone BOOLEAN := FALSE;
BEGIN
    FOR event_row IN
        SELECT event.aggregate_version, event.event_type, event.from_snapshot, event.snapshot
          FROM public.company_connector_oauth_state_events AS event
         WHERE event.company_id = p_company_id AND event.oauth_state_id = p_state_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'connector OAuth-state event version gap: expected %, found %', expected_version,
                event_row.aggregate_version USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_connector_oauth_state_snapshot_is_valid(event_row.from_snapshot) THEN
            RAISE EXCEPTION 'connector OAuth-state predecessor shape is invalid' USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_connector_oauth_state_snapshot_is_valid(event_row.snapshot) THEN
            RAISE EXCEPTION 'connector OAuth-state snapshot shape is invalid' USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_state_id, 'id', 'connector OAuth-state predecessor');
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_state_id, 'id', 'connector OAuth-state snapshot');
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'connector_oauth_state_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'connector OAuth-state version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'connector OAuth-state history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'connector OAuth-state predecessor mismatch at version %', event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'connector_oauth_state_changed.v1' AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'connector_oauth_state_deleted.v1' AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL; saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported connector OAuth-state event shape at version %', event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN RAISE EXCEPTION 'connector OAuth-state history not found' USING ERRCODE = 'no_data_found'; END IF;
    snapshot := accumulated_snapshot; aggregate_version := expected_version - 1; deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_account_projection_drift(
    p_company_id UUID, p_account_id UUID
) RETURNS TABLE(company_id UUID, account_id UUID, projected_snapshot JSONB,
                replayed_snapshot JSONB, aggregate_version BIGINT, has_drift BOOLEAN, drift_kind TEXT)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE replay_row RECORD;
BEGIN
    SELECT replay.* INTO replay_row FROM public.company_replay_connector_account(p_company_id, p_account_id) AS replay;
    SELECT public.company_connector_account_current_snapshot(p_company_id, p_account_id) INTO projected_snapshot;
    company_id := p_company_id; account_id := p_account_id; replayed_snapshot := replay_row.snapshot;
    aggregate_version := replay_row.aggregate_version;
    has_drift := CASE WHEN replay_row.deleted AND projected_snapshot IS NULL THEN FALSE
        WHEN NOT replay_row.deleted AND projected_snapshot IS NOT NULL
             AND projected_snapshot IS NOT DISTINCT FROM replay_row.snapshot THEN FALSE ELSE TRUE END;
    drift_kind := CASE WHEN replay_row.deleted AND projected_snapshot IS NULL THEN 'deleted_in_sync'
        WHEN replay_row.deleted THEN 'deleted_projection_present' WHEN projected_snapshot IS NULL THEN 'projection_missing'
        WHEN projected_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch' ELSE 'in_sync' END;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_oauth_state_projection_drift(
    p_company_id UUID, p_state_id UUID
) RETURNS TABLE(company_id UUID, state_id UUID, projected_snapshot JSONB,
                replayed_snapshot JSONB, aggregate_version BIGINT, has_drift BOOLEAN, drift_kind TEXT)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE replay_row RECORD;
BEGIN
    SELECT replay.* INTO replay_row FROM public.company_replay_connector_oauth_state(p_company_id, p_state_id) AS replay;
    SELECT public.company_connector_oauth_state_current_snapshot(p_company_id, p_state_id) INTO projected_snapshot;
    company_id := p_company_id; state_id := p_state_id; replayed_snapshot := replay_row.snapshot;
    aggregate_version := replay_row.aggregate_version;
    has_drift := CASE WHEN replay_row.deleted AND projected_snapshot IS NULL THEN FALSE
        WHEN NOT replay_row.deleted AND projected_snapshot IS NOT NULL
             AND projected_snapshot IS NOT DISTINCT FROM replay_row.snapshot THEN FALSE ELSE TRUE END;
    drift_kind := CASE WHEN replay_row.deleted AND projected_snapshot IS NULL THEN 'deleted_in_sync'
        WHEN replay_row.deleted THEN 'deleted_projection_present' WHEN projected_snapshot IS NULL THEN 'projection_missing'
        WHEN projected_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch' ELSE 'in_sync' END;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_connector_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS TABLE(checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
                deleted BOOLEAN, source_event_id UUID)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE checkpoint RECORD; head_version BIGINT; head_id UUID;
BEGIN
    IF p_aggregate_kind NOT IN ('connector_account', 'connector_oauth_state') THEN
        RAISE EXCEPTION 'unsupported connector checkpoint aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT candidate.* INTO checkpoint FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id AND candidate.aggregate_kind = p_aggregate_kind
       AND candidate.aggregate_id = p_aggregate_id
     ORDER BY candidate.aggregate_version DESC LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;
    IF p_aggregate_kind = 'connector_account' THEN
        SELECT event.aggregate_version, event.id INTO head_version, head_id
          FROM public.company_connector_account_events AS event
         WHERE event.company_id = p_company_id AND event.account_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSE
        SELECT event.aggregate_version, event.id INTO head_version, head_id
          FROM public.company_connector_oauth_state_events AS event
         WHERE event.company_id = p_company_id AND event.oauth_state_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    END IF;
    IF head_version IS NULL OR checkpoint.aggregate_version IS DISTINCT FROM head_version
       OR checkpoint.source_event_id IS DISTINCT FROM head_id THEN RETURN; END IF;
    checkpoint_id := checkpoint.id; snapshot := checkpoint.snapshot;
    aggregate_version := checkpoint.aggregate_version; deleted := checkpoint.deleted;
    source_event_id := checkpoint.source_event_id; RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_connector_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE existing RECORD; replay_snapshot JSONB; replay_version BIGINT; replay_deleted BOOLEAN; source_event_id UUID;
BEGIN
    IF p_aggregate_kind NOT IN ('connector_account', 'connector_oauth_state') THEN
        RAISE EXCEPTION 'unsupported connector checkpoint aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording connector checkpoints requires hsm_admin' USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'connector checkpoint request_id is required' USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtext(p_company_id::TEXT), hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT));
    SELECT checkpoint.* INTO existing FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object('checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', TRUE);
    END IF;
    IF p_aggregate_kind = 'connector_account' THEN
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_connector_account(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id INTO source_event_id FROM public.company_connector_account_events AS event
         WHERE event.company_id = p_company_id AND event.account_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSE
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_connector_oauth_state(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id INTO source_event_id FROM public.company_connector_oauth_state_events AS event
         WHERE event.company_id = p_company_id AND event.oauth_state_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    END IF;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint connector history without canonical events' USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (p_company_id, p_aggregate_kind, p_aggregate_id, replay_version,
              source_event_id, replay_snapshot, replay_deleted, p_request_id, session_user)
    ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id AND checkpoint.request_id = p_request_id;
    IF existing.aggregate_version IS DISTINCT FROM replay_version
       OR existing.snapshot IS DISTINCT FROM replay_snapshot OR existing.deleted IS DISTINCT FROM replay_deleted THEN
        RAISE EXCEPTION 'connector checkpoint request is bound to a different replay' USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object('checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', FALSE);
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_connector_projection(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing_receipt RECORD; replay_snapshot JSONB; replay_version BIGINT; replay_deleted BOOLEAN;
    projection_exists BOOLEAN; source_event_id UUID; current_snapshot JSONB; result JSONB;
BEGIN
    IF p_aggregate_kind NOT IN ('connector_account', 'connector_oauth_state') THEN
        RAISE EXCEPTION 'unsupported connector repair aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'connector projection repair requires hsm_admin' USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'connector repair request_id is required' USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtext(p_company_id::TEXT), hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT));
    SELECT receipt.* INTO existing_receipt FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id AND receipt.aggregate_kind = p_aggregate_kind
       AND receipt.aggregate_id = p_aggregate_id AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object('receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', TRUE);
    END IF;
    IF p_aggregate_kind = 'connector_account' THEN
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_connector_account(p_company_id, p_aggregate_id) AS replay;
        SELECT public.company_connector_account_current_snapshot(p_company_id, p_aggregate_id) INTO current_snapshot;
        SELECT EXISTS (SELECT 1 FROM public.connector_accounts AS account
                        WHERE account.company_id = p_company_id AND account.id = p_aggregate_id)
          INTO projection_exists;
        SELECT event.id INTO source_event_id FROM public.company_connector_account_events AS event
         WHERE event.company_id = p_company_id AND event.account_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSE
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_connector_oauth_state(p_company_id, p_aggregate_id) AS replay;
        SELECT public.company_connector_oauth_state_current_snapshot(p_company_id, p_aggregate_id) INTO current_snapshot;
        SELECT EXISTS (SELECT 1 FROM public.company_connector_oauth_states AS state
                        WHERE state.company_id = p_company_id AND state.id = p_aggregate_id)
          INTO projection_exists;
        SELECT event.id INTO source_event_id FROM public.company_connector_oauth_state_events AS event
         WHERE event.company_id = p_company_id AND event.oauth_state_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    END IF;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair connector projection without canonical history' USING ERRCODE = 'no_data_found';
    END IF;
    IF replay_deleted THEN
        IF projection_exists THEN
            RAISE EXCEPTION 'deleted connector history still has a live projection' USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        IF NOT projection_exists THEN
            RAISE EXCEPTION 'connector projection is missing' USING ERRCODE = 'no_data_found';
        END IF;
        IF current_snapshot ->> 'auth_state_digest' IS DISTINCT FROM replay_snapshot ->> 'auth_state_digest'
           OR current_snapshot ->> 'refresh_token_digest' IS DISTINCT FROM replay_snapshot ->> 'refresh_token_digest'
           OR current_snapshot ->> 'oauth_state_digest' IS DISTINCT FROM replay_snapshot ->> 'oauth_state_digest'
           OR current_snapshot ->> 'auth_state_present' IS DISTINCT FROM replay_snapshot ->> 'auth_state_present'
           OR current_snapshot ->> 'refresh_token_present' IS DISTINCT FROM replay_snapshot ->> 'refresh_token_present'
           OR current_snapshot ->> 'oauth_state_present' IS DISTINCT FROM replay_snapshot ->> 'oauth_state_present'
           OR current_snapshot ->> 'access_token_hint_present' IS DISTINCT FROM replay_snapshot ->> 'access_token_hint_present'
           OR current_snapshot ->> 'callback_error_digest' IS DISTINCT FROM replay_snapshot ->> 'callback_error_digest'
           OR current_snapshot ->> 'callback_error_present' IS DISTINCT FROM replay_snapshot ->> 'callback_error_present' THEN
            RAISE EXCEPTION 'connector credential escrow digest drift; refusing safe projection repair'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM set_config('hsm.projection_rebuild_kind', p_aggregate_kind, TRUE);
        IF p_aggregate_kind = 'connector_account' THEN
            UPDATE public.connector_accounts AS account
               SET status = replay_snapshot ->> 'status',
                   config_meta = replay_snapshot -> 'config_meta',
                   connector_key = replay_snapshot ->> 'connector_key',
                   user_ref = replay_snapshot ->> 'user_ref',
                   account_label = replay_snapshot ->> 'account_label',
                   credential_provider_key = replay_snapshot ->> 'credential_provider_key',
                   scopes = replay_snapshot -> 'scopes',
                   token_refresh_status = replay_snapshot ->> 'token_refresh_status',
                   token_expires_at = (replay_snapshot ->> 'token_expires_at')::TIMESTAMPTZ,
                   token_last_refreshed_at = (replay_snapshot ->> 'token_last_refreshed_at')::TIMESTAMPTZ,
                   token_refresh_generation = (replay_snapshot ->> 'token_refresh_generation')::BIGINT,
                   last_success_at = (replay_snapshot ->> 'last_success_at')::TIMESTAMPTZ,
                   last_failure_at = (replay_snapshot ->> 'last_failure_at')::TIMESTAMPTZ,
                   last_error = replay_snapshot ->> 'last_error',
                   updated_at = (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ
             WHERE account.company_id = p_company_id AND account.id = p_aggregate_id;
        ELSE
            UPDATE public.company_connector_oauth_states AS state
               SET connector_id = (replay_snapshot ->> 'connector_id')::UUID,
                   callback_verified = (replay_snapshot ->> 'callback_verified')::BOOLEAN,
                   connected = (replay_snapshot ->> 'connected')::BOOLEAN,
                   expires_at = (replay_snapshot ->> 'expires_at')::TIMESTAMPTZ,
                   token_meta = replay_snapshot -> 'token_meta',
                   updated_at = (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ
             WHERE state.company_id = p_company_id AND state.id = p_aggregate_id;
        END IF;
    END IF;
    result := jsonb_build_object('projection_exists_before', projection_exists, 'repaired', TRUE,
        'deleted', replay_deleted, 'aggregate_version', replay_version, 'source_event_id', source_event_id,
        'credential_fields_preserved', TRUE);
    INSERT INTO public.company_projection_repair_receipts(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, request_id, deleted, result, created_by
    ) VALUES (p_company_id, p_aggregate_kind, p_aggregate_id, replay_version,
              source_event_id, p_request_id, replay_deleted, result, session_user);
    SELECT receipt.* INTO existing_receipt FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id AND receipt.aggregate_kind = p_aggregate_kind
       AND receipt.aggregate_id = p_aggregate_id AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object('receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', FALSE);
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_connector_account_projection(
    p_company_id UUID, p_account_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RETURN public.company_rebuild_connector_projection(p_company_id, 'connector_account', p_account_id, p_request_id);
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_connector_oauth_state_projection(
    p_company_id UUID, p_state_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RETURN public.company_rebuild_connector_projection(p_company_id, 'connector_oauth_state', p_state_id, p_request_id);
END
$$;

CREATE OR REPLACE FUNCTION public.company_export_connector_event_stream_head(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE event_row RECORD; expected_version BIGINT := 1; event_count BIGINT := 0;
DECLARE source_event_id UUID; head_hash TEXT := repeat('0', 64); frame JSONB;
BEGIN
    IF p_aggregate_kind NOT IN ('connector_account', 'connector_oauth_state') THEN
        RAISE EXCEPTION 'unsupported connector event-stream aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_aggregate_kind = 'connector_account' THEN
        FOR event_row IN
            SELECT event.id AS event_id, event.aggregate_version, to_jsonb(event) AS event_json
              FROM public.company_connector_account_events AS event
             WHERE event.company_id = p_company_id AND event.account_id = p_aggregate_id
             ORDER BY event.aggregate_version
        LOOP
            IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
                RAISE EXCEPTION 'connector-account event-stream version gap: expected %, found %',
                    expected_version, event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
            frame := jsonb_build_array('company_os.event_stream_head.v1', p_aggregate_kind,
                p_aggregate_id::TEXT, head_hash, event_row.event_json);
            head_hash := encode(sha256(convert_to(frame::TEXT, 'UTF8')), 'hex');
            source_event_id := event_row.event_id; expected_version := expected_version + 1; event_count := event_count + 1;
        END LOOP;
    ELSE
        FOR event_row IN
            SELECT event.id AS event_id, event.aggregate_version, to_jsonb(event) AS event_json
              FROM public.company_connector_oauth_state_events AS event
             WHERE event.company_id = p_company_id AND event.oauth_state_id = p_aggregate_id
             ORDER BY event.aggregate_version
        LOOP
            IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
                RAISE EXCEPTION 'connector OAuth-state event-stream version gap: expected %, found %',
                    expected_version, event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
            frame := jsonb_build_array('company_os.event_stream_head.v1', p_aggregate_kind,
                p_aggregate_id::TEXT, head_hash, event_row.event_json);
            head_hash := encode(sha256(convert_to(frame::TEXT, 'UTF8')), 'hex');
            source_event_id := event_row.event_id; expected_version := expected_version + 1; event_count := event_count + 1;
        END LOOP;
    END IF;
    IF event_count = 0 THEN
        RAISE EXCEPTION 'connector event-stream history not found' USING ERRCODE = 'no_data_found';
    END IF;
    RETURN jsonb_build_object('schema', 'company_os.event_stream_head.v1', 'company_id', p_company_id,
        'aggregate_kind', p_aggregate_kind, 'aggregate_id', p_aggregate_id,
        'aggregate_version', expected_version - 1, 'event_count', event_count,
        'source_event_id', source_event_id, 'head_hash', head_hash);
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_connector_event_schema(
    p_aggregate_kind TEXT, p_event_type TEXT, p_schema_version INTEGER,
    p_decoder_ref TEXT, p_compatibility_mode TEXT, p_predecessor_schema_version INTEGER,
    p_upcaster_ref TEXT, p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE existing RECORD; normalized_event_type TEXT := btrim(p_event_type);
DECLARE normalized_decoder TEXT := btrim(p_decoder_ref); normalized_mode TEXT := lower(btrim(p_compatibility_mode));
DECLARE normalized_upcaster TEXT := NULLIF(btrim(p_upcaster_ref), ''); normalized_migration TEXT := btrim(p_migration_ref);
BEGIN
    IF p_aggregate_kind NOT IN ('connector_account', 'connector_oauth_state') THEN
        RAISE EXCEPTION 'unsupported connector schema aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'registering event schemas requires hsm_admin' USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_schema_version IS NULL OR p_schema_version <= 0 OR COALESCE(normalized_event_type, '') = ''
       OR COALESCE(normalized_decoder, '') = '' OR COALESCE(normalized_migration, '') = ''
       OR normalized_mode IS NULL OR normalized_mode NOT IN ('baseline', 'compatible', 'upcast', 'breaking') THEN
        RAISE EXCEPTION 'connector schema identity or compatibility is invalid' USING ERRCODE = 'check_violation';
    END IF;
    SELECT schema.* INTO existing FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = p_aggregate_kind AND schema.event_type = normalized_event_type
       AND schema.schema_version = p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster
           OR existing.migration_ref IS DISTINCT FROM normalized_migration THEN
            RAISE EXCEPTION 'connector schema identity is already bound to different evidence'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN jsonb_build_object('aggregate_kind', existing.aggregate_kind, 'event_type', existing.event_type,
            'schema_version', existing.schema_version, 'decoder_ref', existing.decoder_ref,
            'compatibility_mode', existing.compatibility_mode,
            'predecessor_schema_version', existing.predecessor_schema_version,
            'upcaster_ref', existing.upcaster_ref, 'migration_ref', existing.migration_ref, 'idempotent', TRUE);
    END IF;
    IF p_schema_version = 1 THEN
        IF normalized_mode <> 'baseline' OR p_predecessor_schema_version IS NOT NULL OR normalized_upcaster IS NOT NULL THEN
            RAISE EXCEPTION 'connector schema version 1 must be a baseline' USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        IF normalized_mode = 'baseline' OR p_predecessor_schema_version IS NULL
           OR p_predecessor_schema_version <= 0 OR p_predecessor_schema_version >= p_schema_version
           OR (normalized_mode = 'upcast' AND normalized_upcaster IS NULL)
           OR (normalized_mode <> 'upcast' AND normalized_upcaster IS NOT NULL)
           OR NOT EXISTS (
               SELECT 1 FROM public.company_event_schema_registry AS predecessor
                WHERE predecessor.aggregate_kind = p_aggregate_kind
                  AND regexp_replace(predecessor.event_type, E'\\.v[0-9]+$', '') =
                      regexp_replace(normalized_event_type, E'\\.v[0-9]+$', '')
                  AND predecessor.schema_version = p_predecessor_schema_version
           ) THEN
            RAISE EXCEPTION 'connector schema predecessor or upcaster is invalid' USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    INSERT INTO public.company_event_schema_registry(
        aggregate_kind, event_type, schema_version, decoder_ref, compatibility_mode,
        predecessor_schema_version, upcaster_ref, migration_ref
    ) VALUES (p_aggregate_kind, normalized_event_type, p_schema_version::SMALLINT, normalized_decoder,
              normalized_mode, p_predecessor_schema_version::SMALLINT, normalized_upcaster, normalized_migration);
    RETURN jsonb_build_object('aggregate_kind', p_aggregate_kind, 'event_type', normalized_event_type,
        'schema_version', p_schema_version, 'decoder_ref', normalized_decoder,
        'compatibility_mode', normalized_mode, 'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster, 'migration_ref', normalized_migration, 'idempotent', FALSE);
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_connector_account_replay_checkpoint(
    p_company_id UUID, p_account_id UUID
) RETURNS TABLE(checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
                deleted BOOLEAN, source_event_id UUID)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT * FROM public.company_current_connector_replay_checkpoint(
        p_company_id, 'connector_account', p_account_id
    )
$$;

CREATE OR REPLACE FUNCTION public.company_current_connector_oauth_state_replay_checkpoint(
    p_company_id UUID, p_state_id UUID
) RETURNS TABLE(checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
                deleted BOOLEAN, source_event_id UUID)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT * FROM public.company_current_connector_replay_checkpoint(
        p_company_id, 'connector_oauth_state', p_state_id
    )
$$;

CREATE OR REPLACE FUNCTION public.company_record_connector_account_replay_checkpoint(
    p_company_id UUID, p_account_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_record_connector_replay_checkpoint(
        p_company_id, 'connector_account', p_account_id, p_request_id
    )
$$;

CREATE OR REPLACE FUNCTION public.company_record_connector_oauth_state_replay_checkpoint(
    p_company_id UUID, p_state_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_record_connector_replay_checkpoint(
        p_company_id, 'connector_oauth_state', p_state_id, p_request_id
    )
$$;

CREATE OR REPLACE FUNCTION public.company_export_connector_account_event_stream_head(
    p_company_id UUID, p_account_id UUID
) RETURNS JSONB LANGUAGE sql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_export_connector_event_stream_head(p_company_id, 'connector_account', p_account_id)
$$;

CREATE OR REPLACE FUNCTION public.company_export_connector_oauth_state_event_stream_head(
    p_company_id UUID, p_state_id UUID
) RETURNS JSONB LANGUAGE sql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_export_connector_event_stream_head(p_company_id, 'connector_oauth_state', p_state_id)
$$;

ALTER FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID)
    RENAME TO company_export_event_stream_head_legacy_v14;
ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_legacy_v14;
ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_legacy_v14;
ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_legacy_v14;
ALTER FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
    RENAME TO company_register_event_schema_legacy_v14;

CREATE OR REPLACE FUNCTION public.company_export_event_stream_head(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS JSONB LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('connector_account', 'connector_oauth_state') THEN
        RETURN public.company_export_connector_event_stream_head(p_company_id, p_aggregate_kind, p_aggregate_id);
    END IF;
    RETURN public.company_export_event_stream_head_legacy_v14(p_company_id, p_aggregate_kind, p_aggregate_id);
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS TABLE(checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
                deleted BOOLEAN, source_event_id UUID)
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('connector_account', 'connector_oauth_state') THEN
        RETURN QUERY SELECT * FROM public.company_current_connector_replay_checkpoint(
            p_company_id, p_aggregate_kind, p_aggregate_id);
        RETURN;
    END IF;
    RETURN QUERY SELECT legacy.checkpoint_id, legacy.snapshot, legacy.aggregate_version,
           legacy.deleted, legacy.source_event_id
      FROM public.company_current_replay_checkpoint_legacy_v14(
          p_company_id, p_aggregate_kind, p_aggregate_id) AS legacy;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('connector_account', 'connector_oauth_state') THEN
        RETURN public.company_record_connector_replay_checkpoint(
            p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id);
    END IF;
    RETURN public.company_record_replay_checkpoint_legacy_v14(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id);
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_projection(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('connector_account', 'connector_oauth_state') THEN
        RETURN public.company_rebuild_connector_projection(
            p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id);
    END IF;
    RETURN public.company_rebuild_projection_legacy_v14(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id);
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_event_schema(
    p_aggregate_kind TEXT, p_event_type TEXT, p_schema_version INTEGER,
    p_decoder_ref TEXT, p_compatibility_mode TEXT, p_predecessor_schema_version INTEGER,
    p_upcaster_ref TEXT, p_migration_ref TEXT
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('connector_account', 'connector_oauth_state') THEN
        RETURN public.company_register_connector_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version, p_upcaster_ref, p_migration_ref);
    END IF;
    RETURN public.company_register_event_schema_legacy_v14(
        p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
        p_compatibility_mode, p_predecessor_schema_version, p_upcaster_ref, p_migration_ref);
END
$$;

REVOKE ALL ON FUNCTION public.company_connector_secret_digest(TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_json_digest(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_safe_json(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_account_snapshot_normalize(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_account_snapshot_is_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_account_snapshot_from_row(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_account_current_snapshot(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_oauth_state_snapshot_normalize(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_oauth_state_snapshot_is_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_oauth_state_snapshot_from_row(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_oauth_state_current_snapshot(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_event_provenance_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_events_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_account_append_baseline(UUID, UUID, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_account_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_oauth_state_append_baseline(UUID, UUID, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_oauth_state_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_account_baseline_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_account_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_account_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_oauth_state_baseline_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_oauth_state_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_oauth_state_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_connector_account(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_connector_oauth_state(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_account_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_oauth_state_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_connector_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_connector_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_connector_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_connector_account_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_connector_oauth_state_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_connector_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_connector_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_connector_account_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_connector_oauth_state_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_connector_account_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_connector_oauth_state_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_connector_account_event_stream_head(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_connector_oauth_state_event_stream_head(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_connector_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_connector_projection(UUID, TEXT, UUID, UUID),
            public.company_register_connector_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_connector_account_events, public.company_connector_oauth_state_events
            TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_connector_account(UUID, UUID),
            public.company_replay_connector_oauth_state(UUID, UUID),
            public.company_connector_account_projection_drift(UUID, UUID),
            public.company_connector_oauth_state_projection_drift(UUID, UUID),
            public.company_current_connector_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_connector_event_stream_head(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_connector_account_events, public.company_connector_oauth_state_events
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_connector_account(UUID, UUID),
            public.company_replay_connector_oauth_state(UUID, UUID),
            public.company_connector_account_projection_drift(UUID, UUID),
            public.company_connector_oauth_state_projection_drift(UUID, UUID),
            public.company_current_connector_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_connector_event_stream_head(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_replay_connector_account(UUID, UUID) IS
    'Deterministic replay of safe connector-account state; credential bytes stay in the encrypted escrow projection.';
COMMENT ON FUNCTION public.company_replay_connector_oauth_state(UUID, UUID) IS
    'Deterministic replay of OAuth callback lifecycle; oauth_state and token metadata bytes stay outside the ledger.';
COMMENT ON FUNCTION public.company_rebuild_connector_projection(UUID, TEXT, UUID, UUID) IS
    'Admin-only repair of connector safe fields; credential escrow digest drift fails closed.';
