-- Correct the skill-version trigger on databases that already recorded the
-- original 20260901070000 migration. PostgreSQL otherwise resolves
-- `text[] || unknown` ambiguously on some supported server versions.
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
        IF NEW.body IS DISTINCT FROM OLD.body THEN changed := changed || 'body'::text; END IF;
        IF NEW.lifecycle IS DISTINCT FROM OLD.lifecycle THEN changed := changed || 'lifecycle'::text; END IF;
        IF NEW.version IS DISTINCT FROM OLD.version THEN changed := changed || 'version'::text; END IF;
        IF NEW.content_sha256 IS DISTINCT FROM OLD.content_sha256 THEN changed := changed || 'content_sha256'::text; END IF;
        IF NEW.governance_class IS DISTINCT FROM OLD.governance_class THEN changed := changed || 'governance_class'::text; END IF;
        IF NEW.permissions IS DISTINCT FROM OLD.permissions THEN changed := changed || 'permissions'::text; END IF;
        IF NEW.required_tools IS DISTINCT FROM OLD.required_tools THEN changed := changed || 'required_tools'::text; END IF;
        IF NEW.expected_artifacts IS DISTINCT FROM OLD.expected_artifacts THEN changed := changed || 'expected_artifacts'::text; END IF;
        IF NEW.eval_fixtures IS DISTINCT FROM OLD.eval_fixtures THEN changed := changed || 'eval_fixtures'::text; END IF;
        IF NEW.promotion_evidence IS DISTINCT FROM OLD.promotion_evidence THEN changed := changed || 'promotion_evidence'::text; END IF;
        IF NEW.metadata IS DISTINCT FROM OLD.metadata THEN changed := changed || 'metadata'::text; END IF;
        IF NEW.name IS DISTINCT FROM OLD.name OR NEW.description IS DISTINCT FROM OLD.description THEN
            changed := changed || 'text'::text;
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
