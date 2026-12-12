ALTER TABLE public.company_world_failure_context
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;
ALTER TABLE public.company_world_repair_intake
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;
ALTER TABLE public.company_world_repair_verifications
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;
ALTER TABLE public.company_world_projection
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;
ALTER TABLE public.company_world_repair_publications
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;
ALTER TABLE public.company_world_repair_dependencies
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;
ALTER TABLE public.company_world_repair_gate_publications
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;
ALTER TABLE public.company_world_repair_reconciliations
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;
ALTER TABLE public.company_world_repair_reproduction_reviews
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;
ALTER TABLE public.company_world_repair_close_bindings
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;
ALTER TABLE public.company_world_repair_claim_bindings
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE;

ALTER TABLE public.company_erasure_outbox
    DROP CONSTRAINT company_erasure_outbox_kind_chk,
    DROP CONSTRAINT company_erasure_outbox_shape_chk,
    ADD CONSTRAINT company_erasure_outbox_kind_chk
        CHECK (target_kind IN ('object', 'managed_directory', 'managed_root_scan')),
    ADD CONSTRAINT company_erasure_outbox_shape_chk CHECK (
        (target_kind = 'object'
            AND btrim(coalesce(bucket, '')) <> ''
            AND btrim(coalesce(object_key, '')) <> ''
            AND root_kind IS NULL AND entry IS NULL)
        OR
        (root_kind IS NOT NULL AND root_kind IN ('appliance_workspaces','trace_exports','model_release_tenants')
            AND bucket IS NULL AND object_key IS NULL
            AND ((target_kind = 'managed_directory' AND entry IS NOT NULL AND entry ~ '^[A-Za-z0-9_-]{1,160}$')
                 OR (target_kind = 'managed_root_scan' AND entry IS NULL)))
    );
