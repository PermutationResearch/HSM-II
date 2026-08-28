-- Company-scoped queryable knowledge pool.
-- Replaces the flat `companies.context_markdown` blob with per-entry rows that
-- can be reconstructed into a HybridMemory for semantic + keyword recall.

CREATE TABLE IF NOT EXISTS company_knowledge_entries (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    content         TEXT NOT NULL,
    abstract_l0     TEXT,
    overview_l1     TEXT,
    network         TEXT NOT NULL DEFAULT 'WorldFact'
                    CHECK (network IN ('WorldFact','Experience','EntitySummary','Belief')),
    entities        JSONB NOT NULL DEFAULT '[]',
    tags            JSONB NOT NULL DEFAULT '[]',
    importance      DOUBLE PRECISION NOT NULL DEFAULT 0.6,
    embedding       JSONB,          -- serialized Vec<f32>, nullable until embedded
    tick            BIGINT NOT NULL DEFAULT 0,
    access_count    INT NOT NULL DEFAULT 0,
    last_accessed   BIGINT NOT NULL DEFAULT 0,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_ckp_company
    ON company_knowledge_entries(company_id);
CREATE INDEX IF NOT EXISTS idx_ckp_network
    ON company_knowledge_entries(company_id, network);
CREATE INDEX IF NOT EXISTS idx_ckp_importance
    ON company_knowledge_entries(company_id, importance DESC);
CREATE INDEX IF NOT EXISTS idx_ckp_tags
    ON company_knowledge_entries USING GIN(tags);

-- Cache-bust signal so in-process HybridMemory can avoid full reloads.
ALTER TABLE companies
    ADD COLUMN IF NOT EXISTS knowledge_pool_version BIGINT NOT NULL DEFAULT 0;

COMMENT ON TABLE company_knowledge_entries IS
    'HybridMemory entries partitioned by company_id. Replaces flat context_markdown for queryable knowledge retrieval.';
COMMENT ON COLUMN companies.knowledge_pool_version IS
    'Monotonically increasing; incremented whenever knowledge entries are added or removed.';
