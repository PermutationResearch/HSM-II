-- Company-branded document setup is a reviewed Passport decision. The request
-- is not an approved document profile: reference invoices and custom-format
-- notes remain pending until an authorized profile override is applied.

ALTER TABLE public.company_passport_sessions
    ADD COLUMN IF NOT EXISTS document_branding_request jsonb
        NOT NULL DEFAULT jsonb_build_object(
            'schema', 'company_os.document_branding_request.v1',
            'mode', 'baseline_adapted',
            'status', 'ready',
            'base_format', 'gestion_velora',
            'notes', '',
            'reference_evidence_names', '[]'::jsonb
        )
        CHECK (jsonb_typeof(document_branding_request) = 'object');

COMMENT ON COLUMN public.company_passport_sessions.document_branding_request IS
    'Passport choice to use the adapted Gestion Velora invoice baseline, submit an invoice/template for review, or describe a preferred format; not an approved override.';
