-- Admit 'operator_release' to the closed wait-predicate set
-- (docs/plans/2026-08-27-run-pause-resume.md).
--
-- The predicate backs operator pause/resume: a run parked on
-- 'operator_release' resumes when the governed resume surface records the
-- release on the condition's own args (never as a run event, which would
-- advance the run generation and abandon the condition). The set stays
-- closed: an unknown predicate still fails at the database, not only in the
-- registry.

DO $run_wait_conditions_operator_release$
DECLARE
    current_definition TEXT;
BEGIN
    SELECT pg_get_constraintdef(oid, false)
    INTO current_definition
    FROM pg_constraint
    WHERE conrelid = 'public.run_wait_conditions'::regclass
      AND conname = 'run_wait_conditions_predicate_chk'
      AND contype = 'c';

    IF current_definition IS NULL THEN
        RAISE EXCEPTION 'run_wait_conditions_predicate_chk is missing';
    END IF;

    IF current_definition =
       'CHECK ((predicate = ANY (ARRAY[''task_reaches_state''::text, ''http_probe''::text, ''workspace_artifact''::text, ''human_approval''::text, ''operator_release''::text])))' THEN
        RETURN;
    END IF;

    IF current_definition <>
       'CHECK ((predicate = ANY (ARRAY[''task_reaches_state''::text, ''http_probe''::text, ''workspace_artifact''::text, ''human_approval''::text])))' THEN
        RAISE EXCEPTION 'run_wait_conditions_predicate_chk exists with an incompatible definition: %',
            current_definition;
    END IF;

    ALTER TABLE run_wait_conditions DROP CONSTRAINT run_wait_conditions_predicate_chk;
    ALTER TABLE run_wait_conditions
        ADD CONSTRAINT run_wait_conditions_predicate_chk CHECK (
            predicate IN (
                'task_reaches_state', 'http_probe', 'workspace_artifact',
                'human_approval', 'operator_release'
            )
        );

    SELECT pg_get_constraintdef(oid, false)
    INTO current_definition
    FROM pg_constraint
    WHERE conrelid = 'public.run_wait_conditions'::regclass
      AND conname = 'run_wait_conditions_predicate_chk'
      AND contype = 'c';

    IF current_definition <>
       'CHECK ((predicate = ANY (ARRAY[''task_reaches_state''::text, ''http_probe''::text, ''workspace_artifact''::text, ''human_approval''::text, ''operator_release''::text])))' THEN
        RAISE EXCEPTION 'run_wait_conditions_predicate_chk operator_release definition is incompatible: %',
            current_definition;
    END IF;
END
$run_wait_conditions_operator_release$;
