-- Postgres index for Fil One / S3 blob artifacts (cold storage; operational graph stays in Postgres).

CREATE TABLE IF NOT EXISTS company_blob_artifacts (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    artifact_type   TEXT NOT NULL,
    fil_one_bucket  TEXT NOT NULL,
    fil_one_key     TEXT NOT NULL,
    byte_size       INTEGER NOT NULL DEFAULT 0,
    content_type    TEXT,
    task_id         UUID REFERENCES tasks(id) ON DELETE SET NULL,
    run_id          UUID,
    trace_id        UUID REFERENCES agent_run_traces(id) ON DELETE SET NULL,
    host_id         TEXT,
    run_label       TEXT,
    metadata        JSONB NOT NULL DEFAULT '{}',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (fil_one_bucket, fil_one_key)
);

CREATE INDEX IF NOT EXISTS idx_cba_company_type_created
    ON company_blob_artifacts (company_id, artifact_type, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_cba_trace
    ON company_blob_artifacts (trace_id)
    WHERE trace_id IS NOT NULL;

COMMENT ON TABLE company_blob_artifacts IS
    'Index of objects in Fil One / S3-compatible storage. Postgres holds pointers + metadata; blobs hold bulky turn/trace/harness payloads.';
