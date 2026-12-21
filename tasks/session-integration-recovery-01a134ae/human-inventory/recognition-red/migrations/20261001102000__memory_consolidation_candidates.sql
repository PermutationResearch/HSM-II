-- Memory consolidation as governed agent work.
-- Bead: hsm-memory-consolidation-worker-vlce.
-- Design: docs/plans/2026-10-01-memory-consolidation.md
--
-- A nightly worker selects groups of first-generation memories (no model call)
-- and records each group once here; a task asks an agent to draft the
-- consolidation, and the draft goes through memory_arbitrator's admission with
-- mandatory review, so a human approves every consolidated memory.

CREATE TABLE IF NOT EXISTS public.company_memory_consolidation_candidates (
    id                       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id               UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    -- Idempotency: one candidate per exact parent set.
    parent_set_hash          TEXT NOT NULL,
    parent_ids               UUID[] NOT NULL,
    group_key                TEXT NOT NULL CHECK (char_length(group_key) BETWEEN 1 AND 300),
    scope                    TEXT NOT NULL,
    company_agent_id         UUID,
    project_id               UUID,
    -- open: waiting for a draft. drafted: a draft is in quarantine for human
    -- review. merged: the draft matched an existing memory exactly.
    -- superseded: a parent changed before a draft arrived.
    status                   TEXT NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'drafted', 'merged', 'superseded')),
    task_id                  UUID,
    quarantine_candidate_id  UUID,
    memory_id                UUID,
    drafted_by               TEXT,
    last_error               TEXT,
    created_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_memory_consolidation_candidates_parent_bounds_chk
        CHECK (cardinality(parent_ids) BETWEEN 2 AND 64
               AND array_position(parent_ids, NULL) IS NULL),
    CONSTRAINT company_memory_consolidation_candidates_set_uq
        UNIQUE (company_id, parent_set_hash),
    CONSTRAINT company_memory_consolidation_candidates_company_id_key
        UNIQUE (company_id, id)
);

CREATE INDEX IF NOT EXISTS company_memory_consolidation_candidates_status_idx
    ON public.company_memory_consolidation_candidates(company_id, status, created_at DESC);

-- One row per company: when the worker last ran and when it may run next.
CREATE TABLE IF NOT EXISTS public.company_memory_consolidation_state (
    company_id   UUID PRIMARY KEY REFERENCES public.companies(id) ON DELETE CASCADE,
    last_run_at  TIMESTAMPTZ,
    next_run_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_error   TEXT,
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

ALTER TABLE public.company_memory_consolidation_candidates ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_memory_consolidation_candidates FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_memory_consolidation_candidates
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

ALTER TABLE public.company_memory_consolidation_state ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_memory_consolidation_state FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_memory_consolidation_state
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_memory_consolidation_candidates FROM PUBLIC;
REVOKE ALL ON public.company_memory_consolidation_state FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_memory_consolidation_candidates TO hsm_company_runtime;
        GRANT SELECT, INSERT, UPDATE ON public.company_memory_consolidation_state TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_memory_consolidation_candidates TO hsm_company_readonly;
        GRANT SELECT ON public.company_memory_consolidation_state TO hsm_company_readonly;
    END IF;
END $$;
