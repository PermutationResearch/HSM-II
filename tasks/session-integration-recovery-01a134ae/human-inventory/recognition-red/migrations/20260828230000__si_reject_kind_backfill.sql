-- Backfill `reject_kind` onto stage-1 rejections recorded before the field existed.
--
-- `PriorAttempt::refutes_rule` treats a missing `reject_kind` as non-refuting, so
-- without this every historical rejection stays invisible to the proposal ladder
-- and the loop keeps re-proposing rules it already buried until fresh rejections
-- accumulate. These three prose forms are the only ones the gate ever wrote, so
-- they classify unambiguously.
--
-- `not_yet_evidenced` is deliberately included even though it does NOT retire a
-- rule: recording it is what lets a later reader tell "this rejection says nothing
-- about the rule" apart from "this row predates the field".

UPDATE si_eval_runs
   SET result = result || jsonb_build_object(
         'reject_kind',
         CASE
           WHEN result->>'reject_reason' LIKE 'hard-blocked:%'
             THEN 'hard_blocked'
           WHEN result->>'reject_reason' = 'proposed_patch missing non-empty ''rule'' field'
             THEN 'malformed_patch'
           WHEN result->>'reject_reason' LIKE 'no prior occurrences of class %'
             THEN 'not_yet_evidenced'
         END)
 WHERE stage = 'statistical'
   -- `->>` rather than the `?` containment operator throughout: `?` is a bind
   -- placeholder in several drivers and this file is executed as raw SQL.
   AND result->>'reject_reason' IS NOT NULL
   AND result->>'reject_kind' IS NULL
   AND (
        result->>'reject_reason' LIKE 'hard-blocked:%'
     OR result->>'reject_reason' = 'proposed_patch missing non-empty ''rule'' field'
     OR result->>'reject_reason' LIKE 'no prior occurrences of class %'
   );
