-- Bind tenant-routed capability tokens to the exact rollout and provider
-- resolution that authorized minting. Legacy registry-only tokens retain NULL
-- bindings; tenant-routed tokens carry all three fields or none.

ALTER TABLE company_extension_capability_tokens
    ADD COLUMN rollout_id UUID,
    ADD COLUMN rollout_state_version BIGINT,
    ADD COLUMN provider_resolution_receipt_id UUID,
    ADD CONSTRAINT company_extension_tokens_rollout_fk
        FOREIGN KEY (company_id, rollout_id)
        REFERENCES company_extension_tenant_rollouts(company_id, rollout_id)
        ON DELETE RESTRICT,
    ADD CONSTRAINT company_extension_tokens_resolution_receipt_fk
        FOREIGN KEY (company_id, provider_resolution_receipt_id)
        REFERENCES governance_events_stored(company_id, id)
        ON DELETE RESTRICT,
    ADD CONSTRAINT company_extension_tokens_rollout_binding_chk CHECK (
        (rollout_id IS NULL
         AND rollout_state_version IS NULL
         AND provider_resolution_receipt_id IS NULL)
        OR
        (rollout_id IS NOT NULL
         AND rollout_state_version >= 1
         AND provider_resolution_receipt_id IS NOT NULL)
    );

CREATE INDEX idx_company_extension_tokens_rollout
    ON company_extension_capability_tokens
       (company_id, rollout_id, rollout_state_version)
    WHERE rollout_id IS NOT NULL;
