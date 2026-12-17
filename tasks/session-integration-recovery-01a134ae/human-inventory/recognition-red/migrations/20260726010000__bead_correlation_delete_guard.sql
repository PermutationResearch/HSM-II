-- Correlation rows are settlement evidence. Refuse direct deletion while
-- retaining company-level erasure through the existing ON DELETE CASCADE.
CREATE OR REPLACE FUNCTION bead_task_correlations_forbid_update() RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        -- A parent-company cascade observes the parent row as already absent
        -- in this transaction and remains the sole supported deletion path.
        IF EXISTS (SELECT 1 FROM companies WHERE id = OLD.company_id) THEN
            RAISE EXCEPTION 'bead_task_correlations is append-only; deletion is forbidden';
        END IF;
        RETURN OLD;
    END IF;

    RAISE EXCEPTION 'bead_task_correlations is append-only; corrections are new rows';
END $$ LANGUAGE plpgsql;

DROP TRIGGER bead_task_correlations_append_only ON bead_task_correlations;
CREATE TRIGGER bead_task_correlations_append_only
    BEFORE UPDATE OR DELETE ON bead_task_correlations
    FOR EACH ROW EXECUTE FUNCTION bead_task_correlations_forbid_update();
