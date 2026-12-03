-- Versioned skill artifacts with promotion history.
--
-- `company_skills` rows were mutated in place: import, lifecycle edits, and
-- trace2skill promotion all rewrote the same row, so "which version of this
-- skill did that run use" and "when was it promoted, by whom, on what
-- evidence" had no durable answer. The self-improvement lane already keeps
-- one row per (proposal, version) with a promotion state
-- (si_patch_versions); skills now get the same shape.
--
-- History is written by a trigger on company_skills, so every writer, present
-- and future, produces a version row without Rust changes. The version table
-- is append-only.

CREATE TABLE company_skill_versions (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    skill_id            UUID NOT NULL REFERENCES company_skills(id) ON DELETE CASCADE,
    version_seq         INTEGER NOT NULL,
    declared_version    TEXT NOT NULL,
    lifecycle           TEXT NOT NULL,
    governance_class    TEXT NOT NULL,
    content_sha256      TEXT NOT NULL,
    body_sha256         TEXT NOT NULL,
    change_kind         TEXT NOT NULL,
    changed_fields      TEXT[] NOT NULL DEFAULT '{}'::text[],
    actor               TEXT NOT NULL,
    snapshot            JSONB NOT NULL,
    promotion_evidence  JSONB NOT NULL DEFAULT 'null'::jsonb,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_skill_versions_seq_chk CHECK (version_seq > 0),
    CONSTRAINT company_skill_versions_seq_uq UNIQUE (skill_id, version_seq),
    CONSTRAINT company_skill_versions_lifecycle_chk
        CHECK (lifecycle IN ('imported','candidate','promoted','retired')),
    CONSTRAINT company_skill_versions_change_kind_chk
        CHECK (change_kind IN ('created','body_changed','lifecycle_changed','contract_changed','metadata_changed')),
    CONSTRAINT company_skill_versions_body_sha_chk CHECK (char_length(body_sha256) = 64),
    CONSTRAINT company_skill_versions_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_skill_versions_snapshot_chk CHECK (jsonb_typeof(snapshot) = 'object')
);

CREATE INDEX company_skill_versions_skill_idx
    ON company_skill_versions (company_id, skill_id, version_seq DESC);
CREATE INDEX company_skill_versions_promoted_idx
    ON company_skill_versions (company_id, created_at DESC)
    WHERE lifecycle = 'promoted';

CREATE OR REPLACE FUNCTION public.company_skill_versions_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (SELECT 1 FROM companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_skill_versions is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_skill_versions_forbid_mutation() FROM PUBLIC;
CREATE TRIGGER company_skill_versions_append_only
    BEFORE UPDATE OR DELETE ON company_skill_versions
    FOR EACH ROW EXECUTE FUNCTION public.company_skill_versions_forbid_mutation();

-- Snapshot of the contract-bearing columns; the body itself is addressed by
-- its digest and lives on the skill row (bounded history, exact identity).
CREATE OR REPLACE FUNCTION public.company_skill_version_snapshot(skill public.company_skills)
RETURNS JSONB
LANGUAGE sql
IMMUTABLE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'slug', skill.slug,
        'name', skill.name,
        'description', skill.description,
        'skill_path', skill.skill_path,
        'source', skill.source,
        'contract_version', skill.contract_version,
        'owner_ref', skill.owner_ref,
        'metadata', skill.metadata,
        'permissions', skill.permissions,
        'required_tools', to_jsonb(skill.required_tools),
        'expected_artifacts', skill.expected_artifacts,
        'eval_fixtures', skill.eval_fixtures,
        'import_format', skill.import_format
    )
$$;

CREATE OR REPLACE FUNCTION public.company_skills_record_version()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    next_seq INTEGER;
    kind TEXT;
    changed TEXT[] := '{}'::text[];
    body_digest TEXT;
    version_actor TEXT;
BEGIN
    body_digest := encode(digest(convert_to(NEW.body, 'UTF8'), 'sha256'), 'hex');
    version_actor := COALESCE(
        NULLIF(current_setting('hsm.task_event_actor', true), ''),
        NULLIF(current_setting('hsm.company_actor', true), ''),
        session_user::text
    );
    IF TG_OP = 'INSERT' THEN
        kind := 'created';
    ELSE
        IF NEW.body IS DISTINCT FROM OLD.body THEN changed := changed || 'body'; END IF;
        IF NEW.lifecycle IS DISTINCT FROM OLD.lifecycle THEN changed := changed || 'lifecycle'; END IF;
        IF NEW.version IS DISTINCT FROM OLD.version THEN changed := changed || 'version'; END IF;
        IF NEW.content_sha256 IS DISTINCT FROM OLD.content_sha256 THEN changed := changed || 'content_sha256'; END IF;
        IF NEW.governance_class IS DISTINCT FROM OLD.governance_class THEN changed := changed || 'governance_class'; END IF;
        IF NEW.permissions IS DISTINCT FROM OLD.permissions THEN changed := changed || 'permissions'; END IF;
        IF NEW.required_tools IS DISTINCT FROM OLD.required_tools THEN changed := changed || 'required_tools'; END IF;
        IF NEW.expected_artifacts IS DISTINCT FROM OLD.expected_artifacts THEN changed := changed || 'expected_artifacts'; END IF;
        IF NEW.eval_fixtures IS DISTINCT FROM OLD.eval_fixtures THEN changed := changed || 'eval_fixtures'; END IF;
        IF NEW.promotion_evidence IS DISTINCT FROM OLD.promotion_evidence THEN changed := changed || 'promotion_evidence'; END IF;
        IF NEW.metadata IS DISTINCT FROM OLD.metadata THEN changed := changed || 'metadata'; END IF;
        IF NEW.name IS DISTINCT FROM OLD.name OR NEW.description IS DISTINCT FROM OLD.description THEN
            changed := changed || 'text';
        END IF;
        IF cardinality(changed) = 0 THEN
            RETURN NEW;
        END IF;
        kind := CASE
            WHEN 'lifecycle' = ANY(changed) THEN 'lifecycle_changed'
            WHEN 'body' = ANY(changed) OR 'content_sha256' = ANY(changed) THEN 'body_changed'
            WHEN 'metadata' = ANY(changed) OR 'text' = ANY(changed) THEN 'metadata_changed'
            ELSE 'contract_changed'
        END;
    END IF;
    SELECT COALESCE(MAX(version_seq), 0) + 1 INTO next_seq
    FROM company_skill_versions WHERE skill_id = NEW.id;
    INSERT INTO company_skill_versions (
        company_id, skill_id, version_seq, declared_version, lifecycle,
        governance_class, content_sha256, body_sha256, change_kind,
        changed_fields, actor, snapshot, promotion_evidence
    ) VALUES (
        NEW.company_id, NEW.id, next_seq, NEW.version, NEW.lifecycle,
        NEW.governance_class, NEW.content_sha256, body_digest, kind,
        changed, version_actor, public.company_skill_version_snapshot(NEW),
        NEW.promotion_evidence
    );
    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_skills_record_version() FROM PUBLIC;
CREATE TRIGGER company_skills_record_version
    AFTER INSERT OR UPDATE ON company_skills
    FOR EACH ROW EXECUTE FUNCTION public.company_skills_record_version();

-- Honest baseline: existing rows get version 1 as they stand today. Earlier
-- history is not invented.
INSERT INTO company_skill_versions (
    company_id, skill_id, version_seq, declared_version, lifecycle,
    governance_class, content_sha256, body_sha256, change_kind,
    changed_fields, actor, snapshot, promotion_evidence
)
SELECT skill.company_id, skill.id, 1, skill.version, skill.lifecycle,
       skill.governance_class, skill.content_sha256,
       encode(digest(convert_to(skill.body, 'UTF8'), 'sha256'), 'hex'),
       'created', '{}'::text[], 'migration:20260901070000',
       public.company_skill_version_snapshot(skill), skill.promotion_evidence
FROM company_skills skill
WHERE NOT EXISTS (
    SELECT 1 FROM company_skill_versions existing WHERE existing.skill_id = skill.id
);

REVOKE ALL ON company_skill_versions FROM PUBLIC;
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON company_skill_versions TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON company_skill_versions TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON company_skill_versions TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON company_skill_versions TO hsm_admin;
    END IF;
END
$do$;
