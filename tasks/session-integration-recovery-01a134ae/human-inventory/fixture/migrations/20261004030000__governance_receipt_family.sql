-- Make the governed receipt's `family` a first-class write-side dimension.
--
-- The unified receipt timeline already projects `family` (`governance`,
-- `run_event`, `tool_effect`, …) by deriving it from `action`/`subject_type`.
-- This column lets a producer tag it at write time, so the read projection no
-- longer has to guess, and a new action is correctly family-tagged without a
-- read-side rule change.
--
-- Default is 'governance' so the existing write sites stay correct while the
-- funnel migrates them onto explicit families. The `governance_events` view
-- (SELECT g.*) exposes the column automatically, and the auto-updatable view
-- routes INSERTs through to `governance_events_stored`.
ALTER TABLE public.governance_events_stored
    ADD COLUMN IF NOT EXISTS family TEXT NOT NULL DEFAULT 'governance';

CREATE INDEX IF NOT EXISTS governance_events_stored_family_idx
    ON public.governance_events_stored (company_id, family, created_at DESC);
