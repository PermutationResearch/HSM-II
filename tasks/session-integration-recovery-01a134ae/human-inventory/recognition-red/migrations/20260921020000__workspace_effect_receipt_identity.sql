-- One sealed WorkspaceEffect invocation has one governance receipt identity.
--
-- The executor first looks up this row on retries, and treats duplicate or
-- malformed history as reconciliation-required.  Enforce that shape in the
-- ledger as well: the deterministic `effect_id` is not an attempt counter.
-- Existing duplicate data deliberately makes this migration fail rather than
-- silently picking one receipt as authoritative.

CREATE UNIQUE INDEX workspace_effect_receipt_identity_uq
    ON public.governance_events_stored (company_id, subject_type, subject_id)
    WHERE subject_type = 'workspace_effect';
