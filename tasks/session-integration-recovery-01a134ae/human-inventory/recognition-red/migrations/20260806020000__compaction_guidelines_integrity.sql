-- Schema hardening for the learned compaction-guideline surface
-- (bead hsm-lcm-frontier-compaction-08o5.6, review follow-ups).
--
-- Two defects in 20260806010000__compaction_guidelines.sql, both of which let
-- the table hold or lose state silently rather than refusing:
--
-- 1. `rule_kind` was unconstrained TEXT. The writer coerced an unserializable
--    MarkerKind to the empty string, and `load_active_rules` deserializes every
--    active row for a company in one pass — so a single malformed row returned
--    Err for the WHOLE company, disabling every guideline it had legitimately
--    adopted. The writer now refuses to produce a non-string kind; this CHECK
--    is the database half of that, so the invariant holds against any writer.
--
-- 2. `proposal_id` cascaded on delete. Deleting a proposal removed its ACTIVE
--    guideline row outright, so a rule silently stopped applying with no
--    deactivated_at and no rollback trace — the one thing
--    `deactivate_guideline` exists to make impossible. RESTRICT forces the
--    governed path: deactivate first, then delete.

-- The enum is MarkerKind (src/lcm/semantic_quality.rs), serde snake_case.
-- Existing rows are validated; the surface is new and only ever writes
-- 'constraint', so this is expected to be a no-op on real data.
ALTER TABLE compaction_guidelines
    DROP CONSTRAINT IF EXISTS compaction_guidelines_rule_kind_chk;

ALTER TABLE compaction_guidelines
    ADD CONSTRAINT compaction_guidelines_rule_kind_chk
    CHECK (rule_kind IN (
        'task_objective',
        'file_reference',
        'decision',
        'constraint',
        'tool_result',
        'governance_receipt',
        'handoff_fact',
        'interruption',
        'truncation_receipt'
    ));

DO $$
DECLARE
    fk_name TEXT;
BEGIN
    SELECT con.conname INTO fk_name
      FROM pg_constraint con
      JOIN pg_class rel ON rel.oid = con.conrelid
     WHERE rel.relname = 'compaction_guidelines'
       AND con.contype = 'f'
       AND con.confrelid = 'self_improvement_proposals'::regclass
     LIMIT 1;

    IF fk_name IS NOT NULL THEN
        EXECUTE format(
            'ALTER TABLE compaction_guidelines DROP CONSTRAINT %I',
            fk_name
        );
    END IF;

    ALTER TABLE compaction_guidelines
        ADD CONSTRAINT compaction_guidelines_proposal_id_fkey
        FOREIGN KEY (proposal_id)
        REFERENCES self_improvement_proposals(id)
        ON DELETE RESTRICT;
END
$$;
