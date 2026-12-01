-- Operating rule "memory loss" (docs/company-os/OPERATING_RULES.md): after any
-- context wipe, an agent reads the current state before doing anything.
--
-- A harness reports a wipe (compaction, resume, clear) as a `context_reset`
-- row for the task it holds; the state-readback endpoint appends a `readback`
-- row when it hands the agent the task's ledger-derived state. Governed tool
-- admission refuses while the latest row for (task, actor) is a reset.
-- `seq` orders the two kinds: two rows written in the same second still sort.
--
-- Append-only by grant: the runtime may insert and read, never rewrite.
CREATE TABLE public.agent_context_continuity (
    seq         BIGSERIAL PRIMARY KEY,
    company_id  UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    task_id     UUID NOT NULL,
    actor       TEXT NOT NULL CHECK (char_length(btrim(actor)) BETWEEN 1 AND 256),
    kind        TEXT NOT NULL CHECK (kind IN ('context_reset', 'readback')),
    source      TEXT NOT NULL CHECK (char_length(source) BETWEEN 1 AND 64),
    state_digest TEXT CHECK (state_digest IS NULL OR state_digest ~ '^[0-9a-f]{64}$'),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (company_id, task_id) REFERENCES public.tasks(company_id, id) ON DELETE CASCADE,
    CHECK ((kind = 'readback') = (state_digest IS NOT NULL))
);
CREATE INDEX agent_context_continuity_latest_idx
    ON public.agent_context_continuity(company_id, task_id, lower(btrim(actor)), seq DESC);

ALTER TABLE public.agent_context_continuity ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.agent_context_continuity FORCE ROW LEVEL SECURITY;
CREATE POLICY agent_context_continuity_tenant
    ON public.agent_context_continuity
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());
REVOKE ALL ON public.agent_context_continuity FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.agent_context_continuity TO hsm_company_runtime;
        GRANT USAGE ON SEQUENCE public.agent_context_continuity_seq_seq TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.agent_context_continuity TO hsm_company_readonly;
    END IF;
END $$;
