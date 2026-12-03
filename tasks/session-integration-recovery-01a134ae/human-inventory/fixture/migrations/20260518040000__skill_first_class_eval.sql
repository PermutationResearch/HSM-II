-- Skill as a first-class eval subject — S0: identity + provenance.
--
-- Until now the eval unit was {persona, prompt, scorer}; a skill was only
-- evaluated incidentally when a prompt happened to trigger it, with no
-- skill-keyed history and no way to detect that a skill's body changed
-- between runs. This makes the skill a tracked, attributable subject:
--
--   * a pack task may name the skill it is about (company_eval_packs.skill_slug)
--   * every run records which skill + which skill body revision it exercised
--     (company_eval_runs.skill_slug / skill_version)
--
-- skill_version is a content hash of company_skills.body at run time — the
-- exact discipline as company_eval_runs.scorer_version (git sha) and
-- company_memory_entries.policy_version: a subject is only governable if you
-- know the revision that produced a score. Scores across skill_versions are
-- not directly comparable (drift), enabling the same scorer-drift banner.
--
-- S0 is identity/provenance only. Skill-scoped kill-criteria and
-- pack-driven (vs prompt-triggered) dispatch are later phases — not faked here.

ALTER TABLE company_eval_packs
    ADD COLUMN IF NOT EXISTS skill_slug TEXT;  -- optional: this task evaluates this skill

ALTER TABLE company_eval_runs
    ADD COLUMN IF NOT EXISTS skill_slug    TEXT,  -- the skill subject this run exercised
    ADD COLUMN IF NOT EXISTS skill_version TEXT;  -- sha of company_skills.body at run time (drift unit)

COMMENT ON COLUMN company_eval_runs.skill_version IS
    'Content hash of the skill body at run time. Runs across different skill_version are not directly comparable (skill drifted). Mirrors scorer_version / memory policy_version — a subject is only governable if attributable to its revision.';
COMMENT ON COLUMN company_eval_packs.skill_slug IS
    'When set, this eval task is ABOUT this skill (soft ref to company_skills.slug for the same company). Dispatch remains prompt-triggered in S0; this makes the skill a first-class tracked subject.';

-- Access pattern: skill-keyed history/trend per company.
CREATE INDEX IF NOT EXISTS idx_company_eval_runs_skill
    ON company_eval_runs (company_id, skill_slug, finished_at DESC);
