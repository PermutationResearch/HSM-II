-- Server-minted, database-bound capability tokens.
--
-- The wire token is intentionally not a bearer secret. Its random token_id
-- must resolve to this row, and every invocation re-checks trust, grants,
-- generation, tenant scope, expiry, and kill switches. Revocation is an
-- explicit durable state change; trust transitions also invalidate tokens by
-- advancing generation_epoch.

CREATE OR REPLACE FUNCTION company_extension_token_grants_valid(candidate JSONB)
RETURNS BOOLEAN
LANGUAGE SQL
IMMUTABLE
STRICT
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_typeof(candidate) = 'array'
       AND jsonb_array_length(candidate) > 0
       AND NOT EXISTS (
            SELECT 1
              FROM jsonb_array_elements(candidate) grant_row
             WHERE jsonb_typeof(grant_row) <> 'object'
                OR (SELECT count(*) FROM jsonb_object_keys(grant_row)) <> 3
                OR NOT (grant_row ?& ARRAY['capability','effect','resources'])
                OR COALESCE(grant_row ->> 'capability', '')
                   !~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
                OR grant_row ->> 'effect' NOT IN (
                    'pure', 'read_only', 'local_artifact', 'database_mutation',
                    'workspace_mutation', 'external_mutation', 'financial_effect',
                    'communication_effect', 'identity_or_permission_change',
                    'destructive_effect'
                )
                OR jsonb_typeof(grant_row -> 'resources') <> 'array'
                OR jsonb_array_length(grant_row -> 'resources') = 0
                OR EXISTS (
                    SELECT 1
                      FROM jsonb_array_elements(grant_row -> 'resources') resource
                     WHERE jsonb_typeof(resource) <> 'object'
                        OR CASE resource ->> 'scope'
                            WHEN 'invocation' THEN
                                (SELECT count(*) FROM jsonb_object_keys(resource)) <> 1
                            WHEN 'tenant' THEN
                                (SELECT count(*) FROM jsonb_object_keys(resource)) <> 2
                                OR COALESCE(resource ->> 'resourceType', '')
                                   !~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
                            WHEN 'exact' THEN
                                (SELECT count(*) FROM jsonb_object_keys(resource)) <> 3
                                OR COALESCE(resource ->> 'resourceType', '')
                                   !~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
                                OR char_length(COALESCE(resource ->> 'resourceId', ''))
                                   NOT BETWEEN 1 AND 1024
                                OR resource ->> 'resourceId' <> btrim(resource ->> 'resourceId')
                                OR resource ->> 'resourceId' ~ '[*?\[\]{}]'
                                OR resource ->> 'resourceId' ~ '[[:cntrl:]]'
                            ELSE TRUE
                           END
                )
       )
       AND (
            SELECT count(*) = count(DISTINCT lower(grant_row ->> 'capability'))
              FROM jsonb_array_elements(candidate) grant_row
       )
$$;

CREATE TABLE IF NOT EXISTS company_extension_capability_tokens (
    token_id          UUID PRIMARY KEY,
    company_id        UUID NOT NULL,
    extension_row_id  UUID NOT NULL,
    principal_id      UUID NOT NULL,
    task_id           UUID,
    run_id            UUID,
    extension_id      TEXT NOT NULL,
    extension_version TEXT NOT NULL,
    grants            JSONB NOT NULL,
    audience           TEXT NOT NULL,
    issued_at          TIMESTAMPTZ NOT NULL,
    expires_at         TIMESTAMPTZ NOT NULL,
    generation_epoch   BIGINT NOT NULL,
    delegable          BOOLEAN NOT NULL DEFAULT FALSE,
    revoked            BOOLEAN NOT NULL DEFAULT FALSE,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    revoked_at         TIMESTAMPTZ,
    CONSTRAINT company_extension_tokens_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE CASCADE,
    CONSTRAINT company_extension_tokens_run_fk
        FOREIGN KEY (company_id, run_id)
        REFERENCES agent_runs_stored(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_extension_tokens_task_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES tasks(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_extension_tokens_grants_array_chk
        CHECK (company_extension_token_grants_valid(grants)),
    CONSTRAINT company_extension_tokens_window_chk
        CHECK (expires_at > issued_at),
    CONSTRAINT company_extension_tokens_epoch_chk
        CHECK (generation_epoch >= 0),
    CONSTRAINT company_extension_tokens_revocation_chk
        CHECK ((revoked = FALSE AND revoked_at IS NULL) OR (revoked = TRUE AND revoked_at IS NOT NULL))
);

CREATE INDEX IF NOT EXISTS idx_company_extension_tokens_scope
    ON company_extension_capability_tokens (company_id, extension_row_id, run_id, expires_at);

-- The migration role's defaults are deliberately read-only. Token minting,
-- verification, and revocation are host-runtime operations, so their write
-- surface must be granted explicitly.
REVOKE ALL ON company_extension_capability_tokens FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON company_extension_capability_tokens
    TO hsm_company_runtime;
GRANT ALL ON company_extension_capability_tokens TO hsm_admin;
REVOKE ALL ON FUNCTION company_extension_token_grants_valid(JSONB) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_extension_token_grants_valid(JSONB)
    TO hsm_company_runtime, hsm_admin;
