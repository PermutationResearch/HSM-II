-- Prior applied claims remain immutable history after an exact human-reviewed
-- repair retry. Only its current deterministic generation key and same reviewed
-- builder may pass this existing task-serialized guard. Ordinary and unresolved
-- claims retain the original refusal behavior.
CREATE OR REPLACE FUNCTION company_bead_outbox_single_live_claim_guard()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.operation <> 'claim' THEN
        RETURN NEW;
    END IF;
    PERFORM id
    FROM tasks
    WHERE company_id=NEW.company_id AND id=NEW.task_id
    FOR UPDATE;
    IF EXISTS (
        SELECT 1
        FROM company_bead_outbox_operations existing
        WHERE existing.company_id=NEW.company_id
          AND existing.task_id=NEW.task_id
          AND existing.bead_id=NEW.bead_id
          AND existing.operation='claim'
          AND existing.status <> 'refused'
          AND NOT (
              public.company_world_repair_claim_historical(NEW.company_id,existing.id)
              AND NEW.created_by=existing.created_by
              AND EXISTS (
                  SELECT 1 FROM public.company_world_repair_episodes repair
                  WHERE repair.company_id=NEW.company_id AND repair.task_id=NEW.task_id
                    AND repair.bead_id=NEW.bead_id
                    AND NEW.idempotency_key=format('world-repair-claim:%s:%s',repair.id,repair.generation)
              )
          )
    ) THEN
        RAISE EXCEPTION 'claim_operation_active';
    END IF;
    RETURN NEW;
END;
$$;
