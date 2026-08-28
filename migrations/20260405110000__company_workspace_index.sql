-- Searchable index of all agent workspace files under companies.hsmii_home.
-- Rebuilt on-demand via POST /api/company/companies/:id/workspace/reindex.

CREATE TABLE IF NOT EXISTS company_workspace_files (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    agent_name      TEXT NOT NULL,
    rel_path        TEXT NOT NULL,   -- relative to hsmii_home
    abs_path        TEXT NOT NULL,
    file_name       TEXT NOT NULL,
    extension       TEXT,
    size_bytes      BIGINT NOT NULL DEFAULT 0,
    snippet         TEXT,            -- first ~160 chars of content for preview
    content_hash    TEXT,
    indexed_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (company_id, abs_path)
);

CREATE INDEX IF NOT EXISTS idx_cwf_company
    ON company_workspace_files(company_id);
CREATE INDEX IF NOT EXISTS idx_cwf_agent
    ON company_workspace_files(company_id, agent_name);
CREATE INDEX IF NOT EXISTS idx_cwf_ext
    ON company_workspace_files(company_id, extension);
CREATE INDEX IF NOT EXISTS idx_cwf_fts
    ON company_workspace_files
    USING GIN(to_tsvector('english',
        coalesce(file_name, '') || ' ' || coalesce(snippet, '')));

COMMENT ON TABLE company_workspace_files IS
    'Searchable index of agent workspace files. Rebuilt via POST .../workspace/reindex.';
