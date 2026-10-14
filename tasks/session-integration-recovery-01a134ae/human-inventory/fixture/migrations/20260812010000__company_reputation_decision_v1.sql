ALTER TABLE company_reputation_events
    DROP CONSTRAINT IF EXISTS company_reputation_events_score_check;

ALTER TABLE company_reputation_events
    ADD CONSTRAINT company_reputation_events_score_check
    CHECK (score IS NULL OR (score >= -100.0 AND score <= 100.0));

ALTER TABLE company_reputation_events
    ADD COLUMN IF NOT EXISTS confidence DOUBLE PRECISION,
    ADD COLUMN IF NOT EXISTS evidence_status TEXT,
    ADD COLUMN IF NOT EXISTS reason_codes TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    ADD COLUMN IF NOT EXISTS model_version TEXT,
    ADD COLUMN IF NOT EXISTS shadow_route TEXT;

ALTER TABLE company_reputation_events
    ADD CONSTRAINT company_reputation_events_confidence_check
    CHECK (confidence IS NULL OR (confidence >= 0.0 AND confidence <= 1.0)),
    ADD CONSTRAINT company_reputation_events_evidence_status_check
    CHECK (evidence_status IS NULL OR evidence_status IN ('cold_start','thin_file','developing','established')),
    ADD CONSTRAINT company_reputation_events_shadow_route_check
    CHECK (shadow_route IS NULL OR shadow_route IN ('normal','review','approval','block','unavailable'));

ALTER TABLE company_reputation_events
    DROP CONSTRAINT IF EXISTS company_reputation_events_subject_type_check;

ALTER TABLE company_reputation_events
    ADD CONSTRAINT company_reputation_events_subject_type_check
    CHECK (subject_type IN ('agent','task','tool','connector','domain','run','approval','company','external'));

ALTER TABLE company_terminal_receipts
    ADD CONSTRAINT company_terminal_receipts_company_id_id_key UNIQUE (company_id, id);

CREATE TABLE company_reputation_outbox (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    subject TEXT NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID,
    terminal_receipt_id UUID NOT NULL,
    terminal_receipt_hash TEXT NOT NULL CHECK (terminal_receipt_hash ~ '^[0-9a-f]{64}$'),
    evidence_hash TEXT NOT NULL CHECK (evidence_hash ~ '^[0-9a-f]{64}$'),
    human_correction_ids UUID[] NOT NULL DEFAULT ARRAY[]::UUID[],
    outcome TEXT NOT NULL CHECK (outcome IN ('verified_success','verified_failure','human_corrected')),
    idempotency_key TEXT NOT NULL UNIQUE,
    payload JSONB NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    available_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    delivered_at TIMESTAMPTZ,
    delivery_receipt_id TEXT,
    last_error TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT company_reputation_outbox_receipt_fk
        FOREIGN KEY (company_id, terminal_receipt_id)
        REFERENCES company_terminal_receipts(company_id, id),
    CONSTRAINT company_reputation_outbox_task_fk
        FOREIGN KEY (company_id, task_id) REFERENCES tasks(company_id, id),
    CONSTRAINT company_reputation_outbox_run_fk
        FOREIGN KEY (company_id, run_id) REFERENCES agent_runs_stored(company_id, id)
);

CREATE INDEX company_reputation_outbox_ready_idx
    ON company_reputation_outbox(available_at, created_at)
    WHERE delivered_at IS NULL;

CREATE OR REPLACE FUNCTION company_enqueue_verified_reputation_outcome()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    agent_id UUID;
    correction_ids UUID[];
    subject_value TEXT;
    outcome_value TEXT;
    evidence_value TEXT;
    idempotency_value TEXT;
    payload_value JSONB;
BEGIN
    IF NEW.run_id IS NULL THEN RETURN NEW; END IF;
    SELECT run.company_agent_id INTO agent_id
      FROM public.agent_runs_stored run
     WHERE run.company_id=NEW.company_id AND run.id=NEW.run_id
       AND run.task_id=NEW.task_id AND run.status IN ('success','error');
    IF agent_id IS NULL THEN RETURN NEW; END IF;

    SELECT COALESCE(array_agg(feedback.id ORDER BY feedback.created_at,feedback.id),ARRAY[]::UUID[])
      INTO correction_ids
      FROM public.run_feedback_events feedback
     WHERE feedback.company_id=NEW.company_id AND feedback.run_id=NEW.run_id
       AND feedback.kind='correction';

    subject_value := format('company:%s:agent:%s',NEW.company_id,agent_id);
    outcome_value := CASE
        WHEN cardinality(correction_ids)>0 THEN 'human_corrected'
        WHEN (SELECT status FROM public.agent_runs_stored WHERE company_id=NEW.company_id AND id=NEW.run_id)='success'
            THEN 'verified_success'
        ELSE 'verified_failure'
    END;
    evidence_value := encode(sha256(convert_to(jsonb_build_object(
        'receipt_id',NEW.id,'receipt_hash',NEW.receipt_hash,'task_id',NEW.task_id,
        'run_id',NEW.run_id,'subject',subject_value,'outcome',outcome_value,
        'human_correction_ids',correction_ids
    )::text,'UTF8')),'hex');
    idempotency_value := format('company-os:%s:%s',NEW.company_id,NEW.receipt_hash);
    payload_value := jsonb_build_object(
        'schema','company_os.verified_reputation_outcome.v1',
        'companyId',NEW.company_id,'subject',subject_value,'taskId',NEW.task_id,
        'runId',NEW.run_id,'terminalReceiptId',NEW.id,
        'terminalReceiptHash',NEW.receipt_hash,'evidenceHash',evidence_value,
        'humanCorrectionIds',correction_ids,'outcome',outcome_value,
        'idempotencyKey',idempotency_value
    );
    INSERT INTO public.company_reputation_outbox(
        company_id,subject,task_id,run_id,terminal_receipt_id,terminal_receipt_hash,
        evidence_hash,human_correction_ids,outcome,idempotency_key,payload
    ) VALUES (
        NEW.company_id,subject_value,NEW.task_id,NEW.run_id,NEW.id,NEW.receipt_hash,
        evidence_value,correction_ids,outcome_value,idempotency_value,payload_value
    ) ON CONFLICT (idempotency_key) DO NOTHING;
    RETURN NEW;
END $$;

CREATE TRIGGER company_terminal_receipt_reputation_outbox
AFTER INSERT ON company_terminal_receipts FOR EACH ROW
EXECUTE FUNCTION company_enqueue_verified_reputation_outcome();

CREATE OR REPLACE FUNCTION company_enqueue_reputation_human_correction()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    receipt RECORD;
    agent_id UUID;
    subject_value TEXT;
    evidence_value TEXT;
    idempotency_value TEXT;
    correction_ids UUID[];
    payload_value JSONB;
BEGIN
    IF NEW.kind<>'correction' THEN RETURN NEW; END IF;
    SELECT terminal.* INTO receipt
      FROM public.company_terminal_receipts terminal
      JOIN public.agent_runs_stored run
        ON run.company_id=terminal.company_id AND run.id=terminal.run_id
       AND run.task_id=terminal.task_id
     WHERE terminal.company_id=NEW.company_id AND terminal.run_id=NEW.run_id
       AND run.status IN ('success','error')
     ORDER BY terminal.sequence DESC LIMIT 1;
    IF NOT FOUND THEN RETURN NEW; END IF;
    SELECT company_agent_id INTO agent_id FROM public.agent_runs_stored
     WHERE company_id=NEW.company_id AND id=NEW.run_id;
    IF agent_id IS NULL THEN RETURN NEW; END IF;
    SELECT array_agg(feedback.id ORDER BY feedback.created_at,feedback.id)
      INTO correction_ids FROM public.run_feedback_events feedback
     WHERE feedback.company_id=NEW.company_id AND feedback.run_id=NEW.run_id
       AND feedback.kind='correction';
    subject_value := format('company:%s:agent:%s',NEW.company_id,agent_id);
    evidence_value := encode(sha256(convert_to(jsonb_build_object(
        'receipt_id',receipt.id,'receipt_hash',receipt.receipt_hash,
        'task_id',receipt.task_id,'run_id',NEW.run_id,'subject',subject_value,
        'outcome','human_corrected','human_correction_ids',correction_ids
    )::text,'UTF8')),'hex');
    idempotency_value := format('company-os-correction:%s:%s',NEW.company_id,NEW.id);
    payload_value := jsonb_build_object(
        'schema','company_os.verified_reputation_outcome.v1',
        'companyId',NEW.company_id,'subject',subject_value,'taskId',receipt.task_id,
        'runId',NEW.run_id,'terminalReceiptId',receipt.id,
        'terminalReceiptHash',receipt.receipt_hash,'evidenceHash',evidence_value,
        'humanCorrectionIds',correction_ids,'outcome','human_corrected',
        'idempotencyKey',idempotency_value
    );
    INSERT INTO public.company_reputation_outbox(
        company_id,subject,task_id,run_id,terminal_receipt_id,terminal_receipt_hash,
        evidence_hash,human_correction_ids,outcome,idempotency_key,payload
    ) VALUES (
        NEW.company_id,subject_value,receipt.task_id,NEW.run_id,receipt.id,
        receipt.receipt_hash,evidence_value,correction_ids,'human_corrected',
        idempotency_value,payload_value
    ) ON CONFLICT (idempotency_key) DO NOTHING;
    RETURN NEW;
END $$;

CREATE TRIGGER company_run_feedback_reputation_correction_outbox
AFTER INSERT ON run_feedback_events FOR EACH ROW
WHEN (NEW.kind='correction')
EXECUTE FUNCTION company_enqueue_reputation_human_correction();
