-- Durable, resumable Company Passport commissioning.
-- Sessions exist before a tenant/company row does, so they are protected by the
-- authenticated onboarding API perimeter and unguessable UUIDs. Once applied,
-- company_id permanently binds the Passport to the commissioned tenant.

CREATE TABLE IF NOT EXISTS public.company_passport_sessions (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    version bigint NOT NULL DEFAULT 1 CHECK (version > 0),
    status text NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'ready', 'applying', 'commissioned', 'abandoned')),
    mode text NOT NULL DEFAULT 'self_serve'
        CHECK (mode IN ('self_serve', 'assisted', 'import')),
    current_stage text NOT NULL DEFAULT 'identity'
        CHECK (current_stage IN ('identity', 'evidence', 'operating', 'controls', 'verify')),
    identity jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(identity) = 'object'),
    operating_notes text NOT NULL DEFAULT '',
    decisions jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(decisions) = 'object'),
    draft jsonb,
    authority_confirmed boolean NOT NULL DEFAULT false,
    change_set_confirmed boolean NOT NULL DEFAULT false,
    source_freshness jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(source_freshness) = 'array'),
    industry_pack_id text,
    industry_pack_version integer,
    company_id uuid REFERENCES public.companies(id) ON DELETE RESTRICT,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    commissioned_at timestamptz,
    expires_at timestamptz NOT NULL DEFAULT (now() + interval '90 days'),
    CHECK (draft IS NULL OR jsonb_typeof(draft) = 'object'),
    CHECK (status <> 'commissioned' OR (company_id IS NOT NULL AND commissioned_at IS NOT NULL))
);

CREATE INDEX IF NOT EXISTS company_passport_sessions_status_updated_idx
    ON public.company_passport_sessions(status, updated_at DESC);
CREATE UNIQUE INDEX IF NOT EXISTS company_passport_sessions_company_uidx
    ON public.company_passport_sessions(company_id) WHERE company_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS public.company_passport_evidence (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id uuid NOT NULL REFERENCES public.company_passport_sessions(id) ON DELETE CASCADE,
    file_name text NOT NULL CHECK (length(file_name) BETWEEN 1 AND 255),
    media_type text NOT NULL,
    extension text NOT NULL,
    byte_size integer NOT NULL CHECK (byte_size BETWEEN 1 AND 5242880),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    content bytea NOT NULL,
    extraction_status text NOT NULL
        CHECK (extraction_status IN ('pending', 'extracted', 'failed')),
    extraction_engine text,
    extracted_text text,
    failure_code text,
    created_at timestamptz NOT NULL DEFAULT now(),
    extracted_at timestamptz,
    UNIQUE (session_id, sha256)
);

CREATE INDEX IF NOT EXISTS company_passport_evidence_session_idx
    ON public.company_passport_evidence(session_id, created_at);

CREATE TABLE IF NOT EXISTS public.company_passport_receipts (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id uuid NOT NULL REFERENCES public.company_passport_sessions(id) ON DELETE RESTRICT,
    sequence bigint NOT NULL CHECK (sequence > 0),
    kind text NOT NULL CHECK (kind IN (
        'session_created', 'session_updated', 'evidence_extracted',
        'evidence_failed', 'evidence_removed', 'draft_generated', 'policy_normalized',
        'commissioning_refused', 'onboarding_applied'
    )),
    outcome text NOT NULL CHECK (outcome IN ('ok', 'failed', 'refused')),
    payload jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(payload) = 'object'),
    previous_hash text NOT NULL CHECK (previous_hash ~ '^[0-9a-f]{64}$'),
    receipt_hash text NOT NULL CHECK (receipt_hash ~ '^[0-9a-f]{64}$'),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (session_id, sequence),
    UNIQUE (session_id, receipt_hash)
);

CREATE INDEX IF NOT EXISTS company_passport_receipts_session_idx
    ON public.company_passport_receipts(session_id, sequence);

CREATE OR REPLACE FUNCTION public.company_passport_receipts_append_only_guard()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'company_passport_receipts is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END;
$$;

DROP TRIGGER IF EXISTS company_passport_receipts_append_only
    ON public.company_passport_receipts;
CREATE TRIGGER company_passport_receipts_append_only
BEFORE UPDATE OR DELETE ON public.company_passport_receipts
FOR EACH ROW EXECUTE FUNCTION public.company_passport_receipts_append_only_guard();

COMMENT ON TABLE public.company_passport_sessions IS
    'Optimistically versioned onboarding state. Browser storage is only an offline fallback.';
COMMENT ON TABLE public.company_passport_evidence IS
    'Bounded source files, content hashes, extraction state, and recovered text for a Passport.';
COMMENT ON TABLE public.company_passport_receipts IS
    'Hash-chained, append-only evidence for onboarding and commissioning decisions.';
