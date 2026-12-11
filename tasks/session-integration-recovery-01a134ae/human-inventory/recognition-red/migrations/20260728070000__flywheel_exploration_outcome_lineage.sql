-- Exact, append-only exploration outcome lineage. These tables are analytical
-- evidence only: they never grant selection, claim, run, or settlement authority.

-- `created_at` on the original outbox event table used transaction-start
-- `now()`. Preserve it as historical observation metadata, but persist a
-- volatile insertion-time clock for every new definitive effect. Existing
-- events predate this contract: preserve their best available timestamp for
-- diagnostics but mark it untrusted so it can never create exact lineage.
ALTER TABLE company_bead_outbox_events
    ADD COLUMN effect_at TIMESTAMPTZ,
    ADD COLUMN effect_time_trusted BOOLEAN NOT NULL DEFAULT false;
UPDATE company_bead_outbox_events event
   SET effect_at=CASE
       WHEN event.kind IN ('applied','reconciled_applied','refused','reconciled_refused')
           THEN operation.updated_at
       ELSE event.created_at
   END
  FROM company_bead_outbox_operations operation
 WHERE operation.id=event.operation_id AND event.effect_at IS NULL;
ALTER TABLE company_bead_outbox_events
    ALTER COLUMN effect_at SET DEFAULT clock_timestamp(),
    ALTER COLUMN effect_at SET NOT NULL;
ALTER TABLE company_bead_outbox_events
    ALTER COLUMN effect_time_trusted SET DEFAULT true;

CREATE TABLE company_flywheel_exploration_offers (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    exploration_decision_id UUID NOT NULL,
    selection_decision_id UUID NOT NULL,
    task_id UUID NOT NULL,
    bead_id TEXT,
    schema_version TEXT NOT NULL DEFAULT 'hsm.flywheel.outcome-horizon.v1',
    issued_at TIMESTAMPTZ NOT NULL,
    claim_not_before TIMESTAMPTZ NOT NULL,
    claim_not_after TIMESTAMPTZ NOT NULL,
    outcome_horizon_at TIMESTAMPTZ NOT NULL,
    advisory_only BOOLEAN NOT NULL DEFAULT true,
    changes_admission BOOLEAN NOT NULL DEFAULT false,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,exploration_decision_id),
    UNIQUE(company_id,selection_decision_id),
    CONSTRAINT company_flywheel_outcome_offer_decision_fk
        FOREIGN KEY(company_id,exploration_decision_id)
        REFERENCES company_flywheel_exploration_decisions(company_id,id),
    CONSTRAINT company_flywheel_outcome_offer_selection_fk
        FOREIGN KEY(company_id,selection_decision_id)
        REFERENCES company_flywheel_selection_decisions(company_id,id),
    CONSTRAINT company_flywheel_outcome_offer_task_fk
        FOREIGN KEY(company_id,task_id) REFERENCES tasks(company_id,id),
    CONSTRAINT company_flywheel_outcome_offer_schema_chk
        CHECK (schema_version='hsm.flywheel.outcome-horizon.v1'),
    CONSTRAINT company_flywheel_outcome_offer_bead_chk
        CHECK (bead_id IS NULL OR bead_id ~ '^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$'),
    CONSTRAINT company_flywheel_outcome_offer_window_chk CHECK (
        issued_at=claim_not_before
        AND claim_not_after>claim_not_before
        AND outcome_horizon_at=claim_not_after+interval '7 days'
    ),
    CONSTRAINT company_flywheel_outcome_offer_authority_chk
        CHECK (advisory_only AND NOT changes_admission)
);

CREATE UNIQUE INDEX uq_company_flywheel_exploration_offers_scope
    ON company_flywheel_exploration_offers(company_id,task_id,id);
CREATE INDEX idx_company_flywheel_exploration_offers_window
    ON company_flywheel_exploration_offers(company_id,claim_not_after,outcome_horizon_at);

CREATE OR REPLACE FUNCTION company_flywheel_register_outcome_offer()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE sealed_bead_id TEXT;
BEGIN
    SELECT NULLIF(btrim(decision.recommendation->'bead_evidence'->>'bead_id'),'')
      INTO sealed_bead_id
      FROM public.company_flywheel_selection_decisions decision
     WHERE decision.company_id=NEW.company_id
       AND decision.id=NEW.selection_decision_id;
    INSERT INTO public.company_flywheel_exploration_offers(
        company_id,exploration_decision_id,selection_decision_id,task_id,bead_id,
        issued_at,claim_not_before,claim_not_after,outcome_horizon_at
    ) VALUES (
        NEW.company_id,NEW.id,NEW.selection_decision_id,NEW.chosen_task_id,sealed_bead_id,
        NEW.decision_time,NEW.decision_time,NEW.expires_at,NEW.expires_at+interval '7 days'
    );
    RETURN NEW;
EXCEPTION WHEN OTHERS THEN
    RAISE WARNING 'advisory flywheel offer capture failed [%]: %',SQLSTATE,SQLERRM;
    RETURN NEW;
END $$;

CREATE TRIGGER company_flywheel_exploration_register_outcome_offer
AFTER INSERT ON company_flywheel_exploration_decisions
FOR EACH ROW EXECUTE FUNCTION company_flywheel_register_outcome_offer();

-- The migration is additive. Existing sealed decisions receive the exact
-- horizon derivable from their immutable decision and expiry timestamps.
INSERT INTO company_flywheel_exploration_offers(
    company_id,exploration_decision_id,selection_decision_id,task_id,bead_id,
    issued_at,claim_not_before,claim_not_after,outcome_horizon_at
)
SELECT exploration.company_id,exploration.id,exploration.selection_decision_id,
       exploration.chosen_task_id,
       NULLIF(btrim(selection.recommendation->'bead_evidence'->>'bead_id'),''),
       exploration.decision_time,exploration.decision_time,exploration.expires_at,
       exploration.expires_at+interval '7 days'
  FROM company_flywheel_exploration_decisions exploration
  JOIN company_flywheel_selection_decisions selection
    ON selection.company_id=exploration.company_id
   AND selection.id=exploration.selection_decision_id
ON CONFLICT DO NOTHING;

CREATE TABLE company_flywheel_exploration_claim_lineage (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    offer_id UUID NOT NULL,
    exploration_decision_id UUID NOT NULL,
    selection_decision_id UUID NOT NULL,
    task_id UUID NOT NULL,
    claim_operation_id UUID NOT NULL,
    claim_ledger_sequence BIGINT NOT NULL CHECK (claim_ledger_sequence>0),
    claim_event_id UUID NOT NULL REFERENCES company_bead_outbox_events(id),
    claim_event_sequence BIGINT NOT NULL CHECK (claim_event_sequence>=0),
    claim_event_kind TEXT NOT NULL CHECK (claim_event_kind IN ('applied','reconciled_applied')),
    claim_effect_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,offer_id),
    UNIQUE(company_id,exploration_decision_id),
    UNIQUE(company_id,selection_decision_id),
    UNIQUE(company_id,claim_operation_id),
    CONSTRAINT company_flywheel_claim_lineage_offer_fk
        FOREIGN KEY(company_id,task_id,offer_id)
        REFERENCES company_flywheel_exploration_offers(company_id,task_id,id),
    CONSTRAINT company_flywheel_claim_lineage_operation_fk
        FOREIGN KEY(company_id,task_id,claim_operation_id)
        REFERENCES company_bead_outbox_operations(company_id,task_id,id)
);

CREATE UNIQUE INDEX uq_company_flywheel_claim_lineage_scope
    ON company_flywheel_exploration_claim_lineage(company_id,task_id,claim_operation_id);
CREATE UNIQUE INDEX uq_company_flywheel_claim_lineage_full_identity
    ON company_flywheel_exploration_claim_lineage(
        company_id,exploration_decision_id,offer_id,task_id,claim_operation_id
    );

CREATE OR REPLACE FUNCTION company_flywheel_bind_guided_claim()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE offer_row public.company_flywheel_exploration_offers%ROWTYPE;
        operation_row public.company_bead_outbox_operations%ROWTYPE;
        event_row public.company_bead_outbox_events%ROWTYPE;
BEGIN
    SELECT * INTO offer_row
      FROM public.company_flywheel_exploration_offers offer
     WHERE offer.company_id=NEW.company_id
       AND offer.selection_decision_id=NEW.decision_id;
    IF NOT FOUND THEN RETURN NEW; END IF;
    SELECT * INTO operation_row
      FROM public.company_bead_outbox_operations operation
     WHERE operation.company_id=NEW.company_id
       AND operation.id=NEW.operation_id;
    IF NOT FOUND OR operation_row.operation<>'claim'
       OR operation_row.task_id<>offer_row.task_id
       OR (offer_row.bead_id IS NOT NULL AND operation_row.bead_id<>offer_row.bead_id) THEN
        RETURN NEW;
    END IF;
    SELECT event.* INTO event_row
      FROM public.company_bead_outbox_events event
     WHERE event.operation_id=operation_row.id
       AND event.kind IN ('applied','reconciled_applied')
     ORDER BY event.sequence DESC LIMIT 1;
    IF NOT FOUND OR NOT event_row.effect_time_trusted
       OR event_row.effect_at<offer_row.claim_not_before
       OR event_row.effect_at>=offer_row.claim_not_after THEN RETURN NEW; END IF;
    INSERT INTO public.company_flywheel_exploration_claim_lineage(
        company_id,offer_id,exploration_decision_id,selection_decision_id,
        task_id,claim_operation_id,claim_ledger_sequence,claim_event_id,
        claim_event_sequence,claim_event_kind,claim_effect_at
    ) VALUES (
        NEW.company_id,offer_row.id,offer_row.exploration_decision_id,NEW.decision_id,
        offer_row.task_id,NEW.operation_id,operation_row.ledger_sequence,event_row.id,
        event_row.sequence,event_row.kind,event_row.effect_at
    ) ON CONFLICT DO NOTHING;
    RETURN NEW;
EXCEPTION WHEN OTHERS THEN
    RAISE WARNING 'advisory flywheel handoff capture failed [%]: %',SQLSTATE,SQLERRM;
    RETURN NEW;
END $$;

CREATE TRIGGER company_flywheel_claim_handoff_bind_exploration
AFTER INSERT ON company_flywheel_claim_handoffs
FOR EACH ROW EXECUTE FUNCTION company_flywheel_bind_guided_claim();

-- A guided handoff is normally prepared before the external claim settles.
-- This trigger mirrors the later definitive event into analytics; it never
-- rejects or changes the authoritative event.
CREATE OR REPLACE FUNCTION company_flywheel_bind_settled_guided_claim()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE operation_row public.company_bead_outbox_operations%ROWTYPE;
        handoff_row public.company_flywheel_claim_handoffs%ROWTYPE;
        offer_row public.company_flywheel_exploration_offers%ROWTYPE;
BEGIN
    IF NEW.kind NOT IN ('applied','reconciled_applied') THEN RETURN NEW; END IF;
    SELECT * INTO operation_row FROM public.company_bead_outbox_operations operation
     WHERE operation.id=NEW.operation_id AND operation.operation='claim';
    IF NOT FOUND THEN RETURN NEW; END IF;
    SELECT * INTO handoff_row FROM public.company_flywheel_claim_handoffs handoff
     WHERE handoff.company_id=operation_row.company_id
       AND handoff.operation_id=operation_row.id;
    IF NOT FOUND THEN RETURN NEW; END IF;
    SELECT * INTO offer_row FROM public.company_flywheel_exploration_offers offer
     WHERE offer.company_id=handoff_row.company_id
       AND offer.selection_decision_id=handoff_row.decision_id;
    IF NOT FOUND OR operation_row.task_id<>offer_row.task_id
       OR (offer_row.bead_id IS NOT NULL AND operation_row.bead_id<>offer_row.bead_id)
       OR NOT NEW.effect_time_trusted
       OR NEW.effect_at<offer_row.claim_not_before
       OR NEW.effect_at>=offer_row.claim_not_after THEN RETURN NEW; END IF;
    INSERT INTO public.company_flywheel_exploration_claim_lineage(
        company_id,offer_id,exploration_decision_id,selection_decision_id,
        task_id,claim_operation_id,claim_ledger_sequence,claim_event_id,
        claim_event_sequence,claim_event_kind,claim_effect_at
    ) VALUES (
        operation_row.company_id,offer_row.id,offer_row.exploration_decision_id,
        handoff_row.decision_id,offer_row.task_id,operation_row.id,
        operation_row.ledger_sequence,NEW.id,NEW.sequence,NEW.kind,NEW.effect_at
    ) ON CONFLICT DO NOTHING;
    RETURN NEW;
EXCEPTION WHEN OTHERS THEN
    RAISE WARNING 'advisory flywheel claim settlement capture failed [%]: %',SQLSTATE,SQLERRM;
    RETURN NEW;
END $$;

CREATE TRIGGER company_bead_outbox_event_bind_flywheel_claim
AFTER INSERT ON company_bead_outbox_events
FOR EACH ROW EXECUTE FUNCTION company_flywheel_bind_settled_guided_claim();

-- Existing exact handoffs are safe to bind only when their immutable operation
-- effect falls inside the sealed half-open claim window.
INSERT INTO company_flywheel_exploration_claim_lineage(
    company_id,offer_id,exploration_decision_id,selection_decision_id,
    task_id,claim_operation_id,claim_ledger_sequence,claim_event_id,
    claim_event_sequence,claim_event_kind,claim_effect_at
)
SELECT offer.company_id,offer.id,offer.exploration_decision_id,offer.selection_decision_id,
       offer.task_id,operation.id,operation.ledger_sequence,event.id,
       event.sequence,event.kind,event.effect_at
  FROM company_flywheel_exploration_offers offer
  JOIN company_flywheel_claim_handoffs handoff
    ON handoff.company_id=offer.company_id AND handoff.decision_id=offer.selection_decision_id
  JOIN company_bead_outbox_operations operation
    ON operation.company_id=offer.company_id AND operation.id=handoff.operation_id
  JOIN LATERAL (
      SELECT settled.* FROM company_bead_outbox_events settled
       WHERE settled.operation_id=operation.id
         AND settled.kind IN ('applied','reconciled_applied')
       ORDER BY settled.sequence DESC LIMIT 1
  ) event ON true
 WHERE operation.operation='claim' AND operation.task_id=offer.task_id
   AND (offer.bead_id IS NULL OR operation.bead_id=offer.bead_id)
   AND event.effect_time_trusted
   AND event.effect_at>=offer.claim_not_before
   AND event.effect_at<offer.claim_not_after
ON CONFLICT DO NOTHING;

CREATE TABLE company_flywheel_run_claim_lineage (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    exploration_decision_id UUID NOT NULL,
    offer_id UUID NOT NULL,
    claim_operation_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    attempt_number INTEGER NOT NULL CHECK (attempt_number>0),
    claim_ledger_sequence BIGINT NOT NULL CHECK (claim_ledger_sequence>0),
    bound_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,run_id),
    UNIQUE(company_id,claim_operation_id,attempt_number),
    CONSTRAINT company_flywheel_run_lineage_claim_fk
        FOREIGN KEY(company_id,exploration_decision_id,offer_id,task_id,claim_operation_id)
        REFERENCES company_flywheel_exploration_claim_lineage(
            company_id,exploration_decision_id,offer_id,task_id,claim_operation_id
        ),
    CONSTRAINT company_flywheel_run_lineage_run_fk
        FOREIGN KEY(company_id,task_id,run_id) REFERENCES agent_runs(company_id,task_id,id)
);

CREATE UNIQUE INDEX uq_company_flywheel_run_lineage_scope
    ON company_flywheel_run_claim_lineage(company_id,task_id,run_id);
CREATE UNIQUE INDEX uq_company_flywheel_run_lineage_full_identity
    ON company_flywheel_run_claim_lineage(
        company_id,exploration_decision_id,offer_id,claim_operation_id,task_id,run_id
    );

-- The authoritative dispatch transaction must name the exact claim operation.
-- There is deliberately no agent_runs trigger: observational or unrelated runs
-- cannot author causal lineage merely by sharing a task id.
CREATE OR REPLACE FUNCTION company_flywheel_bind_authoritative_run(
    p_company_id UUID,p_task_id UUID,p_run_id UUID,p_claim_operation_id UUID
) RETURNS BOOLEAN LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE claim_row public.company_flywheel_exploration_claim_lineage%ROWTYPE;
        run_row public.agent_runs%ROWTYPE; latest_claim_id UUID;
        next_attempt INTEGER;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id
       AND NOT pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
       AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                        WHERE rolname=session_user AND rolsuper) THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    PERFORM 1 FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=p_task_id FOR UPDATE;
    IF NOT FOUND THEN RETURN FALSE; END IF;
    SELECT * INTO claim_row FROM public.company_flywheel_exploration_claim_lineage lineage
     WHERE lineage.company_id=p_company_id AND lineage.task_id=p_task_id
       AND lineage.claim_operation_id=p_claim_operation_id;
    IF NOT FOUND THEN RETURN FALSE; END IF;
    SELECT * INTO run_row FROM public.agent_runs run
     WHERE run.company_id=p_company_id AND run.task_id=p_task_id AND run.id=p_run_id
       AND run.external_system IN ('hsm','hsm_auto','external_adapter')
       AND COALESCE(run.meta->>'task_lifecycle_authority','canonical')<>'none';
    IF NOT FOUND THEN RETURN FALSE; END IF;
    SELECT operation.id INTO latest_claim_id
      FROM public.company_bead_outbox_operations operation
      JOIN LATERAL (
          SELECT event.kind,event.effect_at,event.sequence
            FROM public.company_bead_outbox_events event
           WHERE event.operation_id=operation.id
           ORDER BY event.sequence DESC LIMIT 1
      ) terminal ON terminal.kind IN ('applied','reconciled_applied')
     WHERE operation.company_id=p_company_id AND operation.task_id=p_task_id
       AND operation.operation='claim'
     ORDER BY operation.ledger_sequence DESC,terminal.effect_at DESC,operation.id DESC
     LIMIT 1;
    IF latest_claim_id IS DISTINCT FROM p_claim_operation_id THEN RETURN FALSE; END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::text),hashtext(p_claim_operation_id::text));
    SELECT count(*)::integer+1 INTO next_attempt
      FROM public.company_flywheel_run_claim_lineage lineage
     WHERE lineage.company_id=p_company_id
       AND lineage.claim_operation_id=p_claim_operation_id;
    INSERT INTO public.company_flywheel_run_claim_lineage(
        company_id,exploration_decision_id,offer_id,claim_operation_id,
        task_id,run_id,attempt_number,claim_ledger_sequence
    ) VALUES (
        p_company_id,claim_row.exploration_decision_id,claim_row.offer_id,
        p_claim_operation_id,p_task_id,p_run_id,next_attempt,
        claim_row.claim_ledger_sequence
    ) ON CONFLICT(company_id,run_id) DO NOTHING;
    RETURN FOUND;
END $$;

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_terminal_receipts_company_id
    ON company_terminal_receipts(company_id,id);

CREATE OR REPLACE FUNCTION company_flywheel_verify_terminal_receipt_prefix(
    p_company_id UUID,p_through_sequence BIGINT
) RETURNS BOOLEAN LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE receipt RECORD; prior_hash TEXT:=repeat('0',64); expected_sequence BIGINT:=1;
        computed_hash TEXT;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id
       AND NOT pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
       AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                        WHERE rolname=session_user AND rolsuper) THEN RETURN FALSE; END IF;
    IF p_through_sequence IS NULL OR p_through_sequence<1 THEN RETURN FALSE; END IF;
    FOR receipt IN
        SELECT id,company_id,sequence,task_id,run_id,terminal_generation,
               terminal_state,receipt_kind,previous_hash,receipt_hash,payload
          FROM public.company_terminal_receipts
         WHERE company_id=p_company_id AND sequence<=p_through_sequence
         ORDER BY sequence
    LOOP
        IF receipt.sequence<>expected_sequence OR receipt.previous_hash<>prior_hash THEN
            RETURN FALSE;
        END IF;
        computed_hash:=public.company_terminal_receipt_hash(
            receipt.id,receipt.company_id,receipt.sequence,receipt.task_id,
            receipt.run_id,receipt.terminal_generation,receipt.terminal_state,
            receipt.receipt_kind,receipt.previous_hash,receipt.payload
        );
        IF computed_hash<>receipt.receipt_hash THEN RETURN FALSE; END IF;
        prior_hash:=receipt.receipt_hash;
        expected_sequence:=expected_sequence+1;
    END LOOP;
    RETURN expected_sequence=p_through_sequence+1;
END $$;

CREATE TABLE company_flywheel_outcome_settlements (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    exploration_decision_id UUID NOT NULL,
    offer_id UUID NOT NULL,
    claim_operation_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    terminal_receipt_id UUID NOT NULL,
    terminal_sequence BIGINT NOT NULL CHECK (terminal_sequence>0),
    terminal_generation BIGINT NOT NULL CHECK (terminal_generation>=0),
    close_operation_id UUID,
    outcome_code TEXT NOT NULL CHECK (outcome_code IN ('success','error','cancelled')),
    break_glass BOOLEAN NOT NULL,
    receipt_hash TEXT NOT NULL CHECK (receipt_hash ~ '^[0-9a-f]{64}$'),
    observed_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT uq_flywheel_settlement_terminal_receipt
        UNIQUE(company_id,terminal_receipt_id),
    UNIQUE(company_id,exploration_decision_id,terminal_sequence),
    CONSTRAINT company_flywheel_outcome_settlement_lineage_fk
        FOREIGN KEY(company_id,exploration_decision_id,offer_id,claim_operation_id,task_id,run_id)
        REFERENCES company_flywheel_run_claim_lineage(
            company_id,exploration_decision_id,offer_id,claim_operation_id,task_id,run_id
        ),
    CONSTRAINT company_flywheel_outcome_settlement_receipt_fk
        FOREIGN KEY(company_id,terminal_receipt_id)
        REFERENCES company_terminal_receipts(company_id,id),
    CONSTRAINT company_flywheel_outcome_settlement_close_fk
        FOREIGN KEY(company_id,task_id,close_operation_id)
        REFERENCES company_bead_outbox_operations(company_id,task_id,id)
);

CREATE OR REPLACE FUNCTION company_flywheel_bind_terminal_outcome()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE lineage public.company_flywheel_run_claim_lineage%ROWTYPE;
        v_close_operation_id UUID; v_break_glass BOOLEAN; v_bead_id TEXT;
BEGIN
    IF NEW.run_id IS NULL THEN RETURN NEW; END IF;
    SELECT * INTO lineage FROM public.company_flywheel_run_claim_lineage bound
     WHERE bound.company_id=NEW.company_id AND bound.run_id=NEW.run_id;
    IF NOT FOUND THEN RETURN NEW; END IF;
    v_close_operation_id:=CASE
        WHEN NEW.payload->>'outbox_operation_id'~
             '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-5][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$'
        THEN (NEW.payload->>'outbox_operation_id')::uuid ELSE NULL END;
    SELECT offer.bead_id INTO v_bead_id
      FROM public.company_flywheel_exploration_offers offer
     WHERE offer.company_id=lineage.company_id AND offer.id=lineage.offer_id;
    IF v_close_operation_id IS NULL THEN
        SELECT operation.id INTO v_close_operation_id
          FROM public.company_bead_outbox_operations operation
         WHERE operation.company_id=NEW.company_id AND operation.task_id=NEW.task_id
           AND operation.run_id=NEW.run_id AND operation.operation='close'
           AND (v_bead_id IS NULL OR operation.bead_id=v_bead_id)
         ORDER BY operation.ledger_sequence DESC,operation.id DESC LIMIT 1;
    END IF;
    SELECT EXISTS (
        SELECT 1 FROM public.company_task_terminal_break_glass evidence
         WHERE evidence.company_id=NEW.company_id AND evidence.task_id=NEW.task_id
           AND evidence.expected_run_id=NEW.run_id
           AND evidence.terminal_generation=NEW.terminal_generation
    ) INTO v_break_glass;
    INSERT INTO public.company_flywheel_outcome_settlements(
        company_id,exploration_decision_id,offer_id,claim_operation_id,task_id,run_id,
        terminal_receipt_id,terminal_sequence,terminal_generation,close_operation_id,
        outcome_code,break_glass,receipt_hash,observed_at
    ) VALUES (
        NEW.company_id,lineage.exploration_decision_id,lineage.offer_id,
        lineage.claim_operation_id,NEW.task_id,NEW.run_id,NEW.id,NEW.sequence,
        NEW.terminal_generation,v_close_operation_id,'success',v_break_glass,
        NEW.receipt_hash,clock_timestamp()
    );
    RETURN NEW;
EXCEPTION WHEN OTHERS THEN
    RAISE WARNING 'advisory flywheel terminal capture failed [%]: %',SQLSTATE,SQLERRM;
    RETURN NEW;
END $$;

CREATE TRIGGER company_terminal_receipts_bind_flywheel_outcome
AFTER INSERT ON company_terminal_receipts FOR EACH ROW
EXECUTE FUNCTION company_flywheel_bind_terminal_outcome();

CREATE TABLE company_flywheel_task_reopens (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    task_id UUID NOT NULL,
    terminal_receipt_id UUID NOT NULL,
    previous_run_id UUID,
    terminal_generation BIGINT NOT NULL CHECK (terminal_generation>=0),
    from_state TEXT NOT NULL CHECK (from_state IN ('done','closed')),
    to_state TEXT NOT NULL CHECK (to_state NOT IN ('done','closed')),
    reopened_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,terminal_receipt_id),
    CONSTRAINT company_flywheel_reopen_task_fk
        FOREIGN KEY(company_id,task_id) REFERENCES tasks(company_id,id),
    CONSTRAINT company_flywheel_reopen_receipt_fk
        FOREIGN KEY(company_id,terminal_receipt_id)
        REFERENCES company_terminal_receipts(company_id,id)
);

CREATE OR REPLACE FUNCTION company_flywheel_record_task_reopen()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE receipt_id UUID;
BEGIN
    IF OLD.state NOT IN ('done','closed') OR NEW.state IN ('done','closed') THEN RETURN NEW; END IF;
    SELECT receipt.id INTO STRICT receipt_id
      FROM public.company_terminal_receipts receipt
     WHERE receipt.company_id=OLD.company_id AND receipt.task_id=OLD.id
       AND receipt.run_id IS NOT DISTINCT FROM OLD.terminal_run_id
       AND receipt.terminal_generation=OLD.terminal_generation
     ORDER BY receipt.sequence DESC LIMIT 1;
    INSERT INTO public.company_flywheel_task_reopens(
        company_id,task_id,terminal_receipt_id,previous_run_id,terminal_generation,
        from_state,to_state
    ) VALUES (
        OLD.company_id,OLD.id,receipt_id,OLD.terminal_run_id,OLD.terminal_generation,
        OLD.state,NEW.state
    );
    RETURN NEW;
EXCEPTION WHEN OTHERS THEN
    RAISE WARNING 'advisory flywheel reopen capture failed [%]: %',SQLSTATE,SQLERRM;
    RETURN NEW;
END $$;

CREATE TRIGGER company_tasks_record_flywheel_reopen
AFTER UPDATE OF state ON tasks FOR EACH ROW
EXECUTE FUNCTION company_flywheel_record_task_reopen();

CREATE OR REPLACE FUNCTION company_flywheel_exploration_outcomes(
    p_company_id UUID,p_as_of TIMESTAMPTZ
) RETURNS TABLE(
    exploration_decision_id UUID,outcome_state TEXT,outcome_reason TEXT,
    score DOUBLE PRECISION,scorable BOOLEAN,censored BOOLEAN,
    offer_id UUID,claim_operation_id UUID,run_id UUID,terminal_receipt_id UUID
) LANGUAGE sql STABLE SET search_path=pg_catalog,public AS $$
WITH outcome_source AS (
    SELECT decision.company_id,decision.id AS exploration_decision_id,
           decision.chosen_task_id AS task_id,
           decision.decision_time AS issued_at,
           decision.decision_time AS claim_not_before,
           decision.expires_at AS claim_not_after,
           decision.expires_at+interval '7 days' AS outcome_horizon_at,
           offer.id AS offer_id,offer.bead_id
      FROM public.company_flywheel_exploration_decisions decision
      LEFT JOIN public.company_flywheel_exploration_offers offer
        ON offer.company_id=decision.company_id
       AND offer.exploration_decision_id=decision.id
     WHERE decision.company_id=p_company_id AND decision.decision_time<=p_as_of
), evidence AS (
    SELECT source.*,
           claim.claim_operation_id,claim.claim_ledger_sequence,
           claim.claim_event_kind,claim.claim_effect_at,
           latest_claim.id AS latest_claim_id,
           COALESCE(settlement.run_id,run_lineage.run_id) AS run_id,
           COALESCE(settlement.settlement_bound_at,run_lineage.bound_at) AS bound_at,
           settlement.terminal_receipt_id,settlement.terminal_sequence,
           settlement.terminal_generation,settlement.close_operation_id,
           settlement.outcome_code,settlement.break_glass,
           settlement.receipt_hash,settlement.observed_at,
           terminal.id AS verified_receipt_id,
           receipt_prefix.valid AS receipt_prefix_valid,
           current_task.state AS current_task_state,
           current_task.terminal_run_id AS current_terminal_run_id,
           current_task.terminal_generation AS current_terminal_generation,
           reopen.id AS reopen_id,
           EXISTS (
               SELECT 1 FROM public.company_bead_outbox_events event
                WHERE event.operation_id=settlement.close_operation_id
                  AND event.kind IN ('applied','reconciled_applied')
                  AND event.effect_at>settlement.observed_at
                  AND event.effect_at<=p_as_of
           ) AS break_glass_reconciled,
           EXISTS (
               SELECT 1 FROM public.bead_task_correlations completion
                WHERE completion.company_id=source.company_id
                  AND completion.task_id=source.task_id
                  AND completion.phase='completed'
                  AND (source.bead_id IS NULL OR completion.bead_id=source.bead_id)
                  AND completion.created_at<=p_as_of
           ) AS partial_completion,
           EXISTS (
               SELECT 1 FROM public.company_bead_outbox_operations close_operation
                WHERE close_operation.company_id=source.company_id
                  AND close_operation.task_id=source.task_id
                  AND close_operation.operation='close'
                  AND (source.bead_id IS NULL OR close_operation.bead_id=source.bead_id)
                  AND close_operation.created_at<=p_as_of
           ) AS partial_close
      FROM outcome_source source
      LEFT JOIN public.company_flywheel_exploration_claim_lineage claim
        ON claim.company_id=source.company_id AND claim.offer_id=source.offer_id
       AND claim.claim_effect_at<=p_as_of
      LEFT JOIN LATERAL (
          SELECT operation.id,operation.ledger_sequence
            FROM public.company_bead_outbox_operations operation
            JOIN LATERAL (
                SELECT event.kind,event.effect_at,event.effect_time_trusted,event.sequence
                  FROM public.company_bead_outbox_events event
                 WHERE event.operation_id=operation.id
                   AND (NOT event.effect_time_trusted OR event.effect_at<=p_as_of)
                 ORDER BY event.sequence DESC LIMIT 1
            ) terminal ON terminal.kind IN ('applied','reconciled_applied')
           WHERE operation.company_id=source.company_id
             AND operation.task_id=source.task_id AND operation.operation='claim'
           ORDER BY operation.ledger_sequence DESC,terminal.effect_at DESC,operation.id DESC
           LIMIT 1
      ) latest_claim ON true
      LEFT JOIN LATERAL (
          SELECT lineage.* FROM public.company_flywheel_run_claim_lineage lineage
           WHERE lineage.company_id=source.company_id
             AND lineage.exploration_decision_id=source.exploration_decision_id
             AND lineage.bound_at<=p_as_of
           ORDER BY lineage.attempt_number DESC,lineage.id DESC LIMIT 1
      ) run_lineage ON true
      LEFT JOIN LATERAL (
          SELECT bound.*,lineage.bound_at AS settlement_bound_at
            FROM public.company_flywheel_outcome_settlements bound
            JOIN public.company_flywheel_run_claim_lineage lineage
              ON lineage.company_id=bound.company_id AND lineage.run_id=bound.run_id
           WHERE bound.company_id=source.company_id
             AND bound.exploration_decision_id=source.exploration_decision_id
             AND bound.observed_at<=p_as_of
           ORDER BY bound.terminal_sequence DESC LIMIT 1
      ) settlement ON true
      LEFT JOIN public.company_terminal_receipts terminal
        ON terminal.company_id=settlement.company_id
       AND terminal.id=settlement.terminal_receipt_id
       AND terminal.sequence=settlement.terminal_sequence
       AND terminal.task_id=source.task_id AND terminal.run_id=settlement.run_id
       AND terminal.terminal_generation=settlement.terminal_generation
       AND terminal.receipt_hash=settlement.receipt_hash
      LEFT JOIN LATERAL (
          SELECT public.company_flywheel_verify_terminal_receipt_prefix(
              settlement.company_id,settlement.terminal_sequence
          ) AS valid
      ) receipt_prefix ON terminal.id IS NOT NULL
      LEFT JOIN public.tasks current_task
        ON current_task.company_id=source.company_id AND current_task.id=source.task_id
      LEFT JOIN LATERAL (
          SELECT reopened.id FROM public.company_flywheel_task_reopens reopened
           WHERE reopened.company_id=settlement.company_id
             AND reopened.terminal_receipt_id=settlement.terminal_receipt_id
             AND reopened.reopened_at<=p_as_of LIMIT 1
      ) reopen ON true
), classified AS (
    SELECT evidence.*,
      CASE
        WHEN offer_id IS NULL THEN 'offer_capture_missing'
        WHEN claim_operation_id IS NULL AND p_as_of<claim_not_after THEN 'pending'
        WHEN claim_operation_id IS NULL THEN 'expired'
        WHEN latest_claim_id IS DISTINCT FROM claim_operation_id THEN 'censored'
        WHEN run_id IS NULL AND p_as_of<outcome_horizon_at THEN 'pending'
        WHEN run_id IS NULL THEN 'censored'
        WHEN bound_at>=outcome_horizon_at THEN 'censored'
        WHEN terminal_receipt_id IS NULL
             AND (partial_completion OR partial_close) THEN 'ambiguous'
        WHEN terminal_receipt_id IS NULL AND p_as_of<outcome_horizon_at THEN 'pending'
        WHEN terminal_receipt_id IS NULL THEN 'censored'
        WHEN observed_at>=outcome_horizon_at THEN 'censored'
        -- The append-only reopen row is preferred because it preserves exact
        -- event time. If its advisory capture failed, fail closed from the
        -- authoritative task projection: an exited terminal state, cleared
        -- run, or later generation proves the old settlement cannot remain
        -- scorable. This may censor an older as-of view conservatively, but it
        -- can never resurrect a stale success.
        WHEN reopen_id IS NOT NULL
             OR current_task_state NOT IN ('done','closed')
             OR current_terminal_run_id IS DISTINCT FROM run_id
             OR current_terminal_generation>terminal_generation THEN 'reopened'
        WHEN verified_receipt_id IS NULL OR receipt_prefix_valid IS DISTINCT FROM true
             THEN 'ambiguous'
        WHEN break_glass AND NOT break_glass_reconciled THEN 'ambiguous'
        WHEN break_glass OR claim_event_kind='reconciled_applied' THEN 'reconciled'
        WHEN outcome_code IN ('success','error','cancelled') THEN 'mature'
        ELSE 'ambiguous'
      END AS state
    FROM evidence
)
SELECT exploration_decision_id,state,
       CASE
         WHEN state='offer_capture_missing' THEN 'offer_capture_missing'
         WHEN state='pending' AND claim_operation_id IS NULL THEN 'offer_unconsumed'
         WHEN state='expired' THEN 'claim_window_expired'
         WHEN state='censored' AND latest_claim_id IS DISTINCT FROM claim_operation_id
              THEN 'claim_superseded_by_later_ledger_operation'
         WHEN state='censored' AND (run_id IS NULL OR bound_at>=outcome_horizon_at)
              THEN 'no_exact_run_before_horizon'
         WHEN state='censored' THEN 'no_definitive_settlement_before_horizon'
         WHEN state='ambiguous' AND terminal_receipt_id IS NULL THEN 'partial_settlement_evidence'
         WHEN state='ambiguous' AND break_glass THEN 'break_glass_not_reconciled'
         WHEN state='ambiguous' THEN 'terminal_evidence_not_definitive'
         WHEN state='reopened' THEN 'terminal_generation_reopened'
         WHEN state='reconciled' THEN 'definitive_reconciled_settlement'
         ELSE 'definitive_terminal_settlement'
       END,
       CASE WHEN state IN ('mature','reconciled') AND outcome_code='success' THEN 1.0
            WHEN state IN ('mature','reconciled') AND outcome_code IN ('error','cancelled') THEN 0.0
            ELSE NULL END,
       state IN ('mature','reconciled'),state NOT IN ('mature','reconciled'),
       offer_id,claim_operation_id,run_id,terminal_receipt_id
  FROM classified;
$$;

CREATE OR REPLACE FUNCTION company_flywheel_outcome_evidence_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id=OLD.company_id
    ) THEN RETURN OLD; END IF;
    RAISE EXCEPTION 'flywheel outcome evidence is append-only';
END $$;

CREATE TRIGGER company_flywheel_exploration_offers_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_exploration_offers
FOR EACH ROW EXECUTE FUNCTION company_flywheel_outcome_evidence_forbid_mutation();
CREATE TRIGGER company_flywheel_exploration_claim_lineage_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_exploration_claim_lineage
FOR EACH ROW EXECUTE FUNCTION company_flywheel_outcome_evidence_forbid_mutation();
CREATE TRIGGER company_flywheel_run_claim_lineage_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_run_claim_lineage
FOR EACH ROW EXECUTE FUNCTION company_flywheel_outcome_evidence_forbid_mutation();
CREATE TRIGGER company_flywheel_outcome_settlements_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_outcome_settlements
FOR EACH ROW EXECUTE FUNCTION company_flywheel_outcome_evidence_forbid_mutation();
CREATE TRIGGER company_flywheel_task_reopens_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_task_reopens
FOR EACH ROW EXECUTE FUNCTION company_flywheel_outcome_evidence_forbid_mutation();

ALTER TABLE company_flywheel_exploration_offers ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_flywheel_exploration_claim_lineage ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_flywheel_run_claim_lineage ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_flywheel_outcome_settlements ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_flywheel_task_reopens ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_flywheel_exploration_offers
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_flywheel_exploration_claim_lineage
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_flywheel_run_claim_lineage
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_flywheel_outcome_settlements
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_flywheel_task_reopens
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());

REVOKE ALL ON company_flywheel_exploration_offers,
    company_flywheel_exploration_claim_lineage,company_flywheel_run_claim_lineage,
    company_flywheel_outcome_settlements,company_flywheel_task_reopens FROM PUBLIC;
GRANT SELECT ON company_flywheel_exploration_offers,
    company_flywheel_exploration_claim_lineage,company_flywheel_run_claim_lineage,
    company_flywheel_outcome_settlements,company_flywheel_task_reopens
    TO hsm_company_runtime,hsm_company_readonly;
REVOKE ALL ON FUNCTION company_flywheel_exploration_outcomes(UUID,TIMESTAMPTZ) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_flywheel_verify_terminal_receipt_prefix(UUID,BIGINT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_flywheel_register_outcome_offer() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_flywheel_bind_guided_claim() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_flywheel_bind_settled_guided_claim() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_flywheel_bind_authoritative_run(UUID,UUID,UUID,UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_flywheel_bind_terminal_outcome() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_flywheel_record_task_reopen() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_flywheel_outcome_evidence_forbid_mutation() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_flywheel_exploration_outcomes(UUID,TIMESTAMPTZ)
    TO hsm_company_runtime,hsm_company_readonly;
GRANT EXECUTE ON FUNCTION company_flywheel_verify_terminal_receipt_prefix(UUID,BIGINT)
    TO hsm_company_runtime,hsm_company_readonly;
GRANT EXECUTE ON FUNCTION company_flywheel_bind_authoritative_run(UUID,UUID,UUID,UUID)
    TO hsm_company_runtime;

COMMENT ON TABLE company_flywheel_exploration_offers IS
    'Preregistered shadow-only claim and outcome horizon; never execution authority.';
COMMENT ON TABLE company_flywheel_run_claim_lineage IS
    'Exact append-only guided claim to run-attempt binding recorded at run creation.';
COMMENT ON TABLE company_flywheel_outcome_settlements IS
    'Single-use terminal receipt bindings for exploration outcomes; state and score remain derived.';
