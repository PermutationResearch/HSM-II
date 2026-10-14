-- Per-company web.run egress policy (bead hsm-nanocodex-web-search-verticals-aua,
-- WEB_RUN_SEARCH_CONTRACT.md §6).
--
-- Fail-closed by absence: a company without a row has NOT consented to
-- conversation egress and authorizes NO model-supplied domain filters. One
-- row per company, refreshed in place; every configuration change carries a
-- governance receipt (receipt_id).
CREATE TABLE IF NOT EXISTS company_web_run_egress_policy (
    company_id                  UUID PRIMARY KEY REFERENCES companies(id) ON DELETE CASCADE,
    -- §6.1: sending recent conversation turns to the search provider is
    -- third-party data egress; OFF until an operator explicitly consents.
    conversation_egress_consent BOOLEAN NOT NULL DEFAULT false,
    -- §6.2: the ONLY domains a model-supplied `domains` filter may name.
    allowed_domains             TEXT[] NOT NULL DEFAULT '{}',
    updated_by                  TEXT NOT NULL,
    updated_at                  TIMESTAMPTZ NOT NULL DEFAULT now(),
    receipt_id                  UUID
);
