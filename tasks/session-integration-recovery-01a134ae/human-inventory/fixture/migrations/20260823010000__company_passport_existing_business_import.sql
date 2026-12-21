-- Durable, review-first import state for existing-business Company Passports.
-- The draft is caller-editable recommendation state. The import result is
-- server-owned evidence/receipt state and cannot be forged through the generic
-- Passport session update route.

ALTER TABLE public.company_passport_sessions
    ADD COLUMN IF NOT EXISTS existing_business_draft jsonb
        CHECK (existing_business_draft IS NULL OR jsonb_typeof(existing_business_draft) = 'object'),
    ADD COLUMN IF NOT EXISTS existing_business_import jsonb
        CHECK (existing_business_import IS NULL OR jsonb_typeof(existing_business_import) = 'object');

ALTER TABLE public.company_passport_receipts
    DROP CONSTRAINT IF EXISTS company_passport_receipts_kind_check;

ALTER TABLE public.company_passport_receipts
    ADD CONSTRAINT company_passport_receipts_kind_check CHECK (kind IN (
        'session_created', 'session_updated', 'evidence_extracted',
        'evidence_failed', 'evidence_removed', 'draft_generated', 'policy_normalized',
        'commissioning_refused', 'onboarding_applied',
        'import_review_approved', 'import_rolled_back'
    ));

COMMENT ON COLUMN public.company_passport_sessions.existing_business_draft IS
    'Non-authoritative folder metadata, recommendations, selection, duplicate disposition, and explicit approval state.';
COMMENT ON COLUMN public.company_passport_sessions.existing_business_import IS
    'Server-owned selective-import evidence IDs, aggregate receipt hash, rollback state, and timestamps.';
