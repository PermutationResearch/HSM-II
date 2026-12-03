-- Bead hsm-company-retention-policies-unenforced-bil, first slice: make the
-- retention policy surface enforceable.
--
-- company_retention_policies was created in 20260413170000 as the storage half
-- of the "retention policy engine" the enterprise readiness pack lists as a P1
-- deliverable (docs/company-os/enterprise-90-day-readiness-pack.md). The worker
-- half was never built, and the table has zero references in any Rust file. It
-- reads as a guarantee that data ages out. It does not.
--
-- Before any engine can exist, two things have to stop being undefined:
--
--   1. subject_type and action carried NO check constraints. Their vocabularies
--      lived only in a trailing SQL comment, so a policy could name any subject
--      at all and nothing would reject it.
--   2. "artifacts" was ambiguous. Both company_blob_artifacts and
--      memory_artifacts exist, both carry company_id and created_at, and
--      nothing said which one a retention policy governs.
--
-- This migration pins both vocabularies and fixes the subject -> table mapping
-- authoritatively, then ships the resolver every enforcement strategy needs.
-- It deliberately enforces nothing on its own: no read path changes here.
--
-- The mapping this migration fixes (age is measured on the named column):
--
--   subject_type        table                   age column
--   memory              company_memory_entries  created_at
--                       memory_artifacts        created_at
--   runs                agent_runs              started_at
--   governance_events   governance_events       created_at
--   artifacts           company_blob_artifacts  created_at
--   messages            agent_channel_messages  created_at
--
-- memory_artifacts is deliberately grouped under 'memory' rather than
-- 'artifacts': it belongs to the memory subsystem, whereas 'artifacts' governs
-- the blob store. This is a decision, not a discovery -- the original schema
-- did not say.
--
-- Safe to constrain: the table holds zero rows.

ALTER TABLE company_retention_policies
    ADD CONSTRAINT company_retention_policies_subject_type_chk
    CHECK (subject_type IN ('memory', 'runs', 'governance_events', 'artifacts', 'messages'));

ALTER TABLE company_retention_policies
    ADD CONSTRAINT company_retention_policies_action_chk
    CHECK (action IN ('delete', 'archive', 'anonymize'));

-- Resolve the expiry boundary for one company and subject.
--
-- Returns NULL to mean "retain everything", which is the safe default in both
-- of the cases that produce it: no enabled policy exists, or a legal hold is in
-- force. Callers therefore filter with
--
--     (cutoff IS NULL OR <age column> > cutoff)
--
-- so a missing policy and a held policy both fall open to full retention, and a
-- caller that forgets the NULL branch fails toward showing data rather than
-- hiding it.
--
-- uq_company_retention_policy is UNIQUE (company_id, policy_key), NOT
-- (company_id, subject_type), so several policies may govern one subject. The
-- most restrictive enabled policy wins (smallest retention_days), and any
-- enabled legal hold on the subject suppresses expiry entirely regardless of
-- what the other policies say.
--
-- This function is action-agnostic on purpose. Read-time expiry is a strictly
-- weaker enforcement than 'delete' or 'anonymize': hiding a row after N days is
-- implied by any policy that would have destroyed it after N days, so applying
-- this cutoff is sound for every action in the vocabulary. Actually destroying
-- or anonymizing rows is separate work and collides with the append-only
-- ledgers (task_events forbids DELETE outright), which is a governance decision
-- and not this migration's to make.
CREATE OR REPLACE FUNCTION public.company_retention_cutoff(
    p_company_id UUID,
    p_subject_type TEXT
) RETURNS TIMESTAMPTZ
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT CASE
        WHEN EXISTS (
            SELECT 1 FROM public.company_retention_policies
             WHERE company_id = p_company_id
               AND subject_type = p_subject_type
               AND enabled
               AND legal_hold
        ) THEN NULL
        ELSE (
            SELECT now() - make_interval(days => min(retention_days))
              FROM public.company_retention_policies
             WHERE company_id = p_company_id
               AND subject_type = p_subject_type
               AND enabled
        )
    END
$$;

GRANT EXECUTE ON FUNCTION public.company_retention_cutoff(UUID, TEXT)
    TO hsm_company_runtime;

-- Fail closed on the contract this slice establishes.
DO $$
DECLARE
    cutoff TIMESTAMPTZ;
    probe_company UUID;
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid = 'public.company_retention_policies'::regclass
           AND conname = 'company_retention_policies_subject_type_chk'
    ) OR NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid = 'public.company_retention_policies'::regclass
           AND conname = 'company_retention_policies_action_chk'
    ) THEN
        RAISE EXCEPTION 'retention policy vocabulary constraints are missing';
    END IF;

    -- No policy must resolve to "retain everything", not to "expire everything".
    probe_company := gen_random_uuid();
    cutoff := public.company_retention_cutoff(probe_company, 'memory');
    IF cutoff IS NOT NULL THEN
        RAISE EXCEPTION
            'company_retention_cutoff must return NULL when no policy exists, got %', cutoff;
    END IF;

    -- An unknown subject must be rejected by the check, not silently stored.
    BEGIN
        INSERT INTO public.company_retention_policies
            (company_id, policy_key, subject_type, retention_days)
        VALUES (probe_company, 'guard-probe', 'not_a_real_subject', 30);
        RAISE EXCEPTION 'subject_type check accepted an unknown subject';
    EXCEPTION
        WHEN check_violation THEN NULL;
        WHEN foreign_key_violation THEN NULL;
    END;
END
$$;
