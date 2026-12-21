-- Learned deterministic marker-inventory rules for the compaction admission
-- gate (ACON surface, bead hsm-lcm-frontier-compaction-08o5.5).
--
-- A rule is (kind, pattern): any line containing the pattern is inventoried
-- as a marker of that kind. Rules only ADD markers, so an active rule can
-- only make the semantic-quality gate stricter. Activation is governed by
-- the self_improvement_proposals lifecycle (surface 'compaction_guideline');
-- rollback deactivates the row and marks the proposal rolled_back.

CREATE TABLE IF NOT EXISTS compaction_guidelines (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id     UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    proposal_id    UUID NOT NULL REFERENCES self_improvement_proposals(id) ON DELETE CASCADE,
    rule_kind      TEXT NOT NULL,
    rule_pattern   TEXT NOT NULL,
    active         BOOLEAN NOT NULL DEFAULT true,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    deactivated_at TIMESTAMPTZ,
    CONSTRAINT compaction_guidelines_pattern_nonempty CHECK (length(rule_pattern) >= 3)
);

CREATE INDEX IF NOT EXISTS compaction_guidelines_company_active_idx
    ON compaction_guidelines (company_id) WHERE active;

CREATE UNIQUE INDEX IF NOT EXISTS compaction_guidelines_company_rule_active_uq
    ON compaction_guidelines (company_id, rule_kind, rule_pattern) WHERE active;

GRANT SELECT, INSERT, UPDATE ON compaction_guidelines TO hsm_company_runtime;
