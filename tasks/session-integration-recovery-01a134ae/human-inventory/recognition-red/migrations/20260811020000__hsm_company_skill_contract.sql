-- HSM-II canonical skill contract. Portable SKILL.md/Hermes/AgentSkills rows
-- remain import inputs until governance and promotion evidence are attached.

ALTER TABLE public.company_skills
    ADD COLUMN contract_version TEXT NOT NULL DEFAULT 'hsm.company_skill.v1',
    ADD COLUMN version TEXT NOT NULL DEFAULT '0.0.0-imported',
    ADD COLUMN owner_ref TEXT NOT NULL DEFAULT 'imported',
    ADD COLUMN metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN permissions JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN required_tools TEXT[] NOT NULL DEFAULT '{}'::text[],
    ADD COLUMN expected_artifacts JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN eval_fixtures JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN governance_class TEXT NOT NULL DEFAULT 'read_only',
    ADD COLUMN lifecycle TEXT NOT NULL DEFAULT 'imported',
    ADD COLUMN promotion_evidence JSONB NOT NULL DEFAULT 'null'::jsonb,
    ADD COLUMN import_format TEXT NOT NULL DEFAULT 'skill_md',
    ADD COLUMN content_sha256 TEXT NOT NULL DEFAULT '';

UPDATE public.company_skills
SET import_format = CASE
    WHEN source ILIKE '%hermes%' THEN 'hermes_skill_md'
    WHEN source ILIKE '%agentskill%' THEN 'agentskills'
    WHEN source = 'trace2skill' THEN 'company_skill'
    ELSE 'skill_md'
END,
metadata = jsonb_strip_nulls(jsonb_build_object(
    'contract_version', 'hsm.company_skill.v1',
    'source', source,
    'legacy_import', true
));

ALTER TABLE public.company_skills
    ADD CONSTRAINT company_skills_contract_version_chk
        CHECK (contract_version = 'hsm.company_skill.v1'),
    ADD CONSTRAINT company_skills_governance_class_chk
        CHECK (governance_class IN ('read_only','mutating','external_side_effect','human_gated')),
    ADD CONSTRAINT company_skills_lifecycle_chk
        CHECK (lifecycle IN ('imported','candidate','promoted','retired')),
    ADD CONSTRAINT company_skills_import_format_chk
        CHECK (import_format IN (
            'company_skill','skill_md','hermes_skill_md','agentskills',
            'codex','claude','repo_skill'
        )),
    ADD CONSTRAINT company_skills_contract_json_chk
        CHECK (
            jsonb_typeof(metadata) = 'object'
            AND jsonb_typeof(permissions) = 'array'
            AND jsonb_typeof(expected_artifacts) = 'array'
            AND jsonb_typeof(eval_fixtures) = 'array'
            AND (promotion_evidence = 'null'::jsonb OR jsonb_typeof(promotion_evidence) = 'object')
        ),
    ADD CONSTRAINT company_skills_promoted_evidence_chk
        CHECK (
            lifecycle <> 'promoted'
            OR (
                cardinality(required_tools) > 0
                AND jsonb_array_length(permissions) > 0
                AND jsonb_array_length(expected_artifacts) > 0
                AND jsonb_array_length(eval_fixtures) > 0
                AND jsonb_typeof(promotion_evidence) = 'object'
                AND length(content_sha256) = 64
            )
        );

CREATE INDEX company_skills_lifecycle_idx
    ON public.company_skills(company_id, lifecycle, updated_at DESC);

COMMENT ON TABLE public.company_skills IS
    'Canonical HSM Company Skill registry. Imported skill files remain compatibility inputs until lifecycle=promoted with full governance/eval evidence.';

CREATE OR REPLACE FUNCTION public.company_skill_import_format_normalize()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF NEW.import_format = 'skill_md' THEN
        NEW.import_format := CASE
            WHEN NEW.source ILIKE '%hermes%' THEN 'hermes_skill_md'
            WHEN NEW.source ILIKE '%agentskill%' THEN 'agentskills'
            WHEN NEW.source = 'trace2skill' THEN 'company_skill'
            ELSE NEW.import_format
        END;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_skills_import_format_normalize
BEFORE INSERT OR UPDATE OF source, import_format ON public.company_skills
FOR EACH ROW EXECUTE FUNCTION public.company_skill_import_format_normalize();
