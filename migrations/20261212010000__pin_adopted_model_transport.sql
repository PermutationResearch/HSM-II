-- The active-model projection already references a unique verdict for each
-- adoption. Keep its event-sourced row shape intact, including old snapshots.
ALTER TABLE public.model_parity_verdicts
    ADD COLUMN adopted_transport jsonb
    CHECK (adopted_transport IS NULL OR
           (jsonb_typeof(adopted_transport) = 'object'
            AND adopted_transport ?& ARRAY['provider','model','endpoint_sha256']
            AND adopted_transport->>'model' = candidate_model));
