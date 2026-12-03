-- Repair a second ambiguous column reference: `fork_id` in the run-fork
-- finalization policy guard.
--
-- WHAT WAS BROKEN. `company_flywheel_choice_run_fork_finalization_policy_guard`
-- declares a PL/pgSQL variable `fork_id`, which is also a column on
-- `company_flywheel_choice_run_fork_gates`. Both of its lookups compare
--
--     AND gate.fork_id = fork_id
--
-- and PostgreSQL cannot tell the variable from the column, aborting with 42702
-- `column reference "fork_id" is ambiguous`. The guard is a trigger on
-- `company_flywheel_choice_class_policies`, so *every* choice-class policy
-- insert failed -- and `choice_classes::db_error` collapsed the SQLSTATE into a
-- generic 500 "choice-class policy request refused", which reads as a policy
-- decision rather than a schema defect. This is the same defect class as
-- `terminal_generation` in 20260830020000.
--
-- Renaming the variable to `target_fork_id` removes the ambiguity; every
-- qualified reference (`gate.fork_id`, `NEW.run_fork_id`, `policy.run_fork_id`)
-- is left exactly as it was. Body otherwise verbatim from 20260812060000.

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_finalization_policy_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    target_fork_id UUID;
BEGIN
    IF TG_TABLE_NAME = 'company_flywheel_choice_class_policies' THEN
        IF (NEW.choice_class = 'decomposition' OR NEW.consequential)
           AND NEW.run_fork_id IS NULL THEN
            RAISE EXCEPTION 'consequential choice policy requires a selected run-fork Gate'
                USING ERRCODE = '22023';
        END IF;
        target_fork_id := NEW.run_fork_id;
    ELSE
        SELECT policy.run_fork_id INTO target_fork_id
          FROM public.company_flywheel_choice_class_policies policy
         WHERE policy.company_id = NEW.company_id
           AND policy.id = NEW.policy_id;
        IF NEW.action = 'approve' AND target_fork_id IS NOT NULL THEN
            IF NOT EXISTS (
                SELECT 1
                  FROM public.company_flywheel_choice_run_fork_gates gate
                 WHERE gate.company_id = NEW.company_id
                   AND gate.fork_id = target_fork_id
                   AND gate.budget_finalization_id IS NOT NULL
            ) THEN
                RAISE EXCEPTION 'legacy run-fork Gate cannot authorize consequential policy approval'
                    USING ERRCODE = '23514';
            END IF;
        END IF;
        RETURN NEW;
    END IF;
    IF target_fork_id IS NOT NULL AND NOT EXISTS (
        SELECT 1
          FROM public.company_flywheel_choice_run_fork_gates gate
         WHERE gate.company_id = NEW.company_id
           AND gate.fork_id = target_fork_id
           AND gate.budget_finalization_id IS NOT NULL
    ) THEN
        RAISE EXCEPTION 'consequential policy must bind an immutable v4 Gate finalization'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END
$$;
