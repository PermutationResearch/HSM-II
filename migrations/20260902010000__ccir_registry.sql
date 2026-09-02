-- CCIR halt registry (bead hsm-doctrine-ccir-halt-registry-scm3).
--
-- A declared, per-company list of conditions that act when a matching
-- escalation envelope (hsm.company_os.escalation.v1) arrives — replacing
-- halt-authority-as-env-var-folklore. Rows are policy DATA: arming and
-- disarming go through the governed endpoint (policy-scope principal,
-- receipted); nothing here is consulted by ungoverned code paths.
--
-- Actions are a closed set enforced at the database as the last line:
--   advise                  -> receipt only, nothing changes
--   raise_posture_elevated  -> raise the company risk posture to elevated
--   raise_posture_lockdown  -> raise the company risk posture to lockdown
-- Posture raising composes with the existing dial: the dispatch gate and
-- HITL floor already enforce the raised posture, so a tripped CCIR halts
-- through the same receipted mechanism an operator would use. A CCIR trip
-- may only RAISE posture; lowering stays a human act on the posture
-- endpoint.
--
-- Disarming sets armed=false rather than deleting: an audit can always see
-- what was armed, by whom, and when it stopped being armed.
CREATE TABLE IF NOT EXISTS company_ccir_conditions (
    id            UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id    UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    condition_key TEXT        NOT NULL,
    -- Escalation reason slug this condition matches (closed set in
    -- company_os_core::escalation; free TEXT here so a registry row can
    -- outlive a retired reason for audit).
    reason        TEXT        NOT NULL,
    -- Optional escalation source slug filter; NULL matches any source.
    source        TEXT,
    -- For streak reasons: the envelope streak must be >= this. NULL = 1.
    min_streak    BIGINT      CHECK (min_streak IS NULL OR min_streak >= 1),
    action        TEXT        NOT NULL CHECK (action IN
                      ('advise','raise_posture_elevated','raise_posture_lockdown')),
    armed         BOOLEAN     NOT NULL DEFAULT true,
    created_by    TEXT        NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (company_id, condition_key)
);

CREATE INDEX IF NOT EXISTS idx_ccir_company_armed
    ON company_ccir_conditions (company_id, armed);

COMMENT ON TABLE company_ccir_conditions IS
    'CCIR halt registry (hsm-doctrine-ccir-halt-registry-scm3): armed conditions '
    'that act on matching escalation envelopes. Arm/disarm is governed and receipted.';
