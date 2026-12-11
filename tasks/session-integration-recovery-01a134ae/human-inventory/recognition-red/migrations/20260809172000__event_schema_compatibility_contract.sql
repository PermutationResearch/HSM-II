-- Explicit, append-only compatibility metadata for immutable event schemas.
-- Registering a v2 decoder is not itself a table migration: the event ledger's
-- CHECK constraint must be changed in a separate reviewed migration before it
-- can accept v2 rows.

ALTER TABLE public.company_event_schema_registry
    ADD COLUMN IF NOT EXISTS compatibility_mode TEXT NOT NULL DEFAULT 'baseline',
    ADD COLUMN IF NOT EXISTS predecessor_schema_version SMALLINT,
    ADD COLUMN IF NOT EXISTS upcaster_ref TEXT,
    ADD COLUMN IF NOT EXISTS migration_ref TEXT NOT NULL DEFAULT 'legacy:20260809130000';

ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_compatibility_mode_chk
        CHECK (compatibility_mode IN ('baseline', 'compatible', 'upcast', 'breaking')),
    ADD CONSTRAINT company_event_schema_registry_predecessor_chk
        CHECK (
            (compatibility_mode = 'baseline'
                AND schema_version = 1
                AND predecessor_schema_version IS NULL
                AND upcaster_ref IS NULL)
            OR
            (compatibility_mode IN ('compatible', 'upcast', 'breaking')
                AND schema_version > 1
                AND predecessor_schema_version IS NOT NULL
                AND predecessor_schema_version > 0
                AND predecessor_schema_version < schema_version)
        ),
    ADD CONSTRAINT company_event_schema_registry_upcaster_chk
        CHECK (
            (compatibility_mode = 'upcast'
                AND upcaster_ref IS NOT NULL
                AND btrim(upcaster_ref) <> ''
                AND char_length(upcaster_ref) <= 512)
            OR
            (compatibility_mode <> 'upcast' AND upcaster_ref IS NULL)
        ),
    ADD CONSTRAINT company_event_schema_registry_migration_ref_chk
        CHECK (btrim(migration_ref) <> '' AND char_length(migration_ref) <= 512);

COMMENT ON COLUMN public.company_event_schema_registry.compatibility_mode IS
    'Immutable evolution contract: baseline v1, compatible decoder, explicit upcast, or breaking decoder.';
COMMENT ON COLUMN public.company_event_schema_registry.predecessor_schema_version IS
    'The older event schema this version supersedes; required for every version after v1.';
COMMENT ON COLUMN public.company_event_schema_registry.upcaster_ref IS
    'Named deterministic upcaster required when compatibility_mode=upcast; code ownership remains outside the registry row.';
COMMENT ON COLUMN public.company_event_schema_registry.migration_ref IS
    'Reviewed migration or contract reference that made this schema version available.';

CREATE OR REPLACE FUNCTION public.company_register_event_schema(
    p_aggregate_kind TEXT,
    p_event_type TEXT,
    p_schema_version INTEGER,
    p_decoder_ref TEXT,
    p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER,
    p_upcaster_ref TEXT,
    p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing RECORD;
    normalized_event_type TEXT := btrim(p_event_type);
    normalized_event_family TEXT := regexp_replace(btrim(p_event_type), E'\\.v[0-9]+$', '');
    normalized_decoder_ref TEXT := btrim(p_decoder_ref);
    normalized_mode TEXT := lower(btrim(p_compatibility_mode));
    normalized_upcaster_ref TEXT := NULLIF(btrim(p_upcaster_ref), '');
    normalized_migration_ref TEXT := btrim(p_migration_ref);
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'registering event schemas requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_schema_version IS NULL OR p_schema_version <= 0
       OR COALESCE(normalized_event_type, '') = '' OR char_length(normalized_event_type) > 256
       OR COALESCE(normalized_decoder_ref, '') = '' OR char_length(normalized_decoder_ref) > 512
       OR COALESCE(normalized_migration_ref, '') = '' OR char_length(normalized_migration_ref) > 512 THEN
        RAISE EXCEPTION 'event schema identity or migration reference is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_aggregate_kind IS NULL OR p_aggregate_kind NOT IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company', 'run',
        'task_run_snapshot', 'run_wait_condition', 'workflow_frame'
    ) THEN
        RAISE EXCEPTION 'unsupported immutable event aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF normalized_mode IS NULL OR normalized_mode NOT IN ('baseline', 'compatible', 'upcast', 'breaking') THEN
        RAISE EXCEPTION 'unsupported event schema compatibility mode %', p_compatibility_mode
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT schema.*
      INTO existing
      FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = p_aggregate_kind
       AND schema.event_type = normalized_event_type
       AND schema.schema_version = p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder_ref
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster_ref
           OR existing.migration_ref IS DISTINCT FROM normalized_migration_ref THEN
            RAISE EXCEPTION 'event schema identity is already bound to different compatibility evidence'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN jsonb_build_object(
            'aggregate_kind', existing.aggregate_kind,
            'event_type', existing.event_type,
            'schema_version', existing.schema_version,
            'decoder_ref', existing.decoder_ref,
            'compatibility_mode', existing.compatibility_mode,
            'predecessor_schema_version', existing.predecessor_schema_version,
            'upcaster_ref', existing.upcaster_ref,
            'migration_ref', existing.migration_ref,
            'idempotent', TRUE
        );
    END IF;

    IF p_schema_version = 1 THEN
        IF normalized_mode <> 'baseline'
           OR p_predecessor_schema_version IS NOT NULL
           OR normalized_upcaster_ref IS NOT NULL THEN
            RAISE EXCEPTION 'schema version 1 must be a baseline without predecessor or upcaster'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        IF normalized_mode = 'baseline'
           OR p_predecessor_schema_version IS NULL
           OR p_predecessor_schema_version >= p_schema_version THEN
            RAISE EXCEPTION 'schema versions after v1 require an older predecessor and non-baseline mode'
                USING ERRCODE = 'check_violation';
        END IF;
        IF NOT EXISTS (
            SELECT 1
             FROM public.company_event_schema_registry AS predecessor
             WHERE predecessor.aggregate_kind = p_aggregate_kind
               AND regexp_replace(predecessor.event_type, E'\\.v[0-9]+$', '') = normalized_event_family
               AND predecessor.schema_version = p_predecessor_schema_version
        ) THEN
            RAISE EXCEPTION 'event schema predecessor %/% v% is not registered',
                p_aggregate_kind, normalized_event_type, p_predecessor_schema_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF normalized_mode = 'upcast' AND normalized_upcaster_ref IS NULL THEN
            RAISE EXCEPTION 'upcast schema versions require an upcaster reference'
                USING ERRCODE = 'check_violation';
        END IF;
        IF normalized_mode <> 'upcast' AND normalized_upcaster_ref IS NOT NULL THEN
            RAISE EXCEPTION 'only upcast schema versions may declare an upcaster reference'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;

    INSERT INTO public.company_event_schema_registry(
        aggregate_kind, event_type, schema_version, decoder_ref,
        compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
    ) VALUES (
        p_aggregate_kind, normalized_event_type, p_schema_version::SMALLINT,
        normalized_decoder_ref, normalized_mode, p_predecessor_schema_version::SMALLINT,
        normalized_upcaster_ref, normalized_migration_ref
    );
    RETURN jsonb_build_object(
        'aggregate_kind', p_aggregate_kind,
        'event_type', normalized_event_type,
        'schema_version', p_schema_version,
        'decoder_ref', normalized_decoder_ref,
        'compatibility_mode', normalized_mode,
        'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster_ref,
        'migration_ref', normalized_migration_ref,
        'idempotent', FALSE
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_event_schema_registry TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_event_schema_registry TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) IS
    'Admin-only append of a versioned immutable-event decoder contract. New event-table CHECK constraints and upcaster code require a separate reviewed migration.';
