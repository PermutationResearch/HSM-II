-- AI News Digest: on-demand governed RSS digest capability.
--
-- `company_news_feed_policy` is fail-closed by absence: a company without a
-- row has no configured feed and cannot run digests. Modeled on
-- `company_web_run_egress_policy` (20260724010000), including the
-- receipt_id-without-FK linkage convention.

CREATE TABLE IF NOT EXISTS company_news_feed_policy (
    company_id  UUID PRIMARY KEY REFERENCES companies(id) ON DELETE CASCADE,
    feed_url    TEXT NOT NULL,
    enabled     BOOLEAN NOT NULL DEFAULT true,
    model_id    TEXT,
    updated_by  TEXT NOT NULL,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    receipt_id  UUID
);

-- One row per digest run. `status='fallback'` records the deterministic
-- mechanical digest stored when the model output failed the strict-JSON
-- contract; a hard fetch failure stores nothing at all.
CREATE TABLE IF NOT EXISTS company_news_digests (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    status              TEXT NOT NULL CHECK (status IN ('completed','fallback')),
    source_url          TEXT NOT NULL,
    feed_title          TEXT,
    fetched_item_count  INTEGER NOT NULL,
    title               TEXT NOT NULL,
    lead_markdown       TEXT NOT NULL,
    digest              JSONB NOT NULL,
    model_id            TEXT,
    generation_receipt  JSONB,
    receipt_id          UUID,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_company_news_digests_company_created
    ON company_news_digests (company_id, created_at DESC);
