-- Immutable, tenant-scoped evidence used by the Workflow Economics calculator.
-- These ledgers are analytics inputs only. They grant no execution, approval,
-- settlement, or dispatch authority.

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_workflow_states_company_id_id
    ON company_workflow_states(company_id,id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_spend_events_company_id_id
    ON spend_events(company_id,id);

CREATE TABLE company_workflow_economics_run_events (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    workflow_id         UUID NOT NULL,
    workflow_version    TEXT NOT NULL,
    task_id             UUID NOT NULL,
    run_id              UUID NOT NULL,
    terminal_generation BIGINT NOT NULL,
    event_kind          TEXT NOT NULL,
    outcome_code        TEXT,
    source_table        TEXT NOT NULL,
    source_id           UUID NOT NULL,
    source_digest       TEXT NOT NULL,
    idempotency_key     TEXT NOT NULL,
    occurred_at         TIMESTAMPTZ NOT NULL,
    recorded_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    metadata            JSONB NOT NULL DEFAULT '{}'::jsonb,

    CONSTRAINT workflow_economics_run_event_workflow_fk
        FOREIGN KEY(company_id,workflow_id)
        REFERENCES company_workflow_states(company_id,id) ON DELETE CASCADE,
    CONSTRAINT workflow_economics_run_event_task_fk
        FOREIGN KEY(company_id,task_id)
        REFERENCES tasks(company_id,id) ON DELETE CASCADE,
    CONSTRAINT workflow_economics_run_event_run_fk
        FOREIGN KEY(company_id,task_id,run_id)
        REFERENCES agent_runs(company_id,task_id,id) ON DELETE CASCADE,
    CONSTRAINT workflow_economics_run_event_version_chk
        CHECK (btrim(workflow_version)<>'' AND workflow_version=btrim(workflow_version)),
    CONSTRAINT workflow_economics_run_event_generation_chk
        CHECK (terminal_generation>=0),
    CONSTRAINT workflow_economics_run_event_kind_chk
        CHECK (event_kind IN (
            'admitted','attempt_started','retry','recovery','terminal_success',
            'terminal_failure','cancelled','reconciled','reopened','censored'
        )),
    CONSTRAINT workflow_economics_terminal_outcome_chk CHECK (
        (event_kind IN ('terminal_success','terminal_failure','cancelled')
            AND outcome_code IS NOT NULL AND btrim(outcome_code)<>'')
        OR
        (event_kind NOT IN ('terminal_success','terminal_failure','cancelled')
            AND outcome_code IS NULL)
    ),
    CONSTRAINT workflow_economics_run_event_source_chk CHECK (
        source_table IN (
            'agent_runs','run_execution_events','company_terminal_receipts',
            'bead_task_correlations','company_flywheel_task_reopens'
        )
        AND source_digest ~ '^[0-9a-f]{64}$'
    ),
    CONSTRAINT workflow_economics_run_event_idempotency_chk
        CHECK (btrim(idempotency_key)<>'' AND char_length(idempotency_key)<=256),
    CONSTRAINT workflow_economics_run_event_metadata_chk
        CHECK (jsonb_typeof(metadata)='object'),
    CONSTRAINT uq_workflow_economics_run_event_idempotency
        UNIQUE(company_id,idempotency_key),
    CONSTRAINT uq_workflow_economics_run_event_company_id
        UNIQUE(company_id,id),
    CONSTRAINT uq_workflow_economics_run_event_source
        UNIQUE(company_id,source_table,source_id,event_kind,terminal_generation)
);

CREATE INDEX idx_workflow_economics_run_events_window
    ON company_workflow_economics_run_events(
        company_id,workflow_id,workflow_version,occurred_at,run_id
    );
CREATE INDEX idx_workflow_economics_run_events_task_generation
    ON company_workflow_economics_run_events(
        company_id,task_id,terminal_generation,occurred_at
    );

CREATE OR REPLACE FUNCTION company_workflow_economics_validate_run_event()
RETURNS trigger AS $$
BEGIN
    IF NEW.event_kind='terminal_success' THEN
        IF NEW.source_table<>'company_terminal_receipts' OR NOT EXISTS(
            SELECT 1 FROM company_terminal_receipts receipt
             WHERE receipt.company_id=NEW.company_id AND receipt.id=NEW.source_id
               AND receipt.task_id=NEW.task_id AND receipt.run_id=NEW.run_id
               AND receipt.terminal_generation=NEW.terminal_generation
               AND receipt.receipt_hash=NEW.source_digest
               AND receipt.terminal_state IN ('done','closed')
        ) THEN
            RAISE EXCEPTION 'terminal success requires an exact canonical terminal receipt'
                USING ERRCODE='23514';
        END IF;
    ELSIF NEW.event_kind IN ('terminal_failure','cancelled') THEN
        IF NEW.source_table<>'agent_runs' OR NEW.source_id<>NEW.run_id OR NOT EXISTS(
            SELECT 1 FROM agent_runs run
             WHERE run.company_id=NEW.company_id AND run.task_id=NEW.task_id
               AND run.id=NEW.run_id AND run.finished_at IS NOT NULL
               AND run.status=CASE WHEN NEW.event_kind='cancelled' THEN 'cancelled' ELSE 'error' END
        ) THEN
            RAISE EXCEPTION 'terminal failure/cancellation requires the exact final run'
                USING ERRCODE='23514';
        END IF;
    ELSIF NEW.event_kind='reopened' THEN
        IF NEW.source_table<>'company_flywheel_task_reopens' OR NOT EXISTS(
            SELECT 1 FROM company_flywheel_task_reopens reopened
             WHERE reopened.company_id=NEW.company_id AND reopened.id=NEW.source_id
               AND reopened.task_id=NEW.task_id
               AND reopened.previous_run_id IS NOT DISTINCT FROM NEW.run_id
               AND reopened.terminal_generation=NEW.terminal_generation
        ) THEN
            RAISE EXCEPTION 'reopen requires exact append-only reopen evidence'
                USING ERRCODE='23514';
        END IF;
    ELSIF NEW.event_kind='reconciled' THEN
        IF NEW.source_table='bead_task_correlations' AND EXISTS(
            SELECT 1 FROM bead_task_correlations correlation
             WHERE correlation.company_id=NEW.company_id AND correlation.id=NEW.source_id
               AND correlation.task_id=NEW.task_id AND correlation.run_id=NEW.run_id
               AND correlation.phase='completed'
        ) THEN
            RETURN NEW;
        ELSIF NEW.source_table='company_terminal_receipts' AND EXISTS(
            SELECT 1 FROM company_terminal_receipts receipt
             WHERE receipt.company_id=NEW.company_id AND receipt.id=NEW.source_id
               AND receipt.task_id=NEW.task_id AND receipt.run_id=NEW.run_id
               AND receipt.terminal_generation=NEW.terminal_generation
               AND receipt.receipt_kind='terminal_rewritten'
               AND receipt.receipt_hash=NEW.source_digest
        ) THEN
            RETURN NEW;
        ELSE
            RAISE EXCEPTION 'reconciliation requires exact correction evidence'
                USING ERRCODE='23514';
        END IF;
    ELSIF NEW.source_table='run_execution_events' THEN
        IF NOT EXISTS(
            SELECT 1 FROM run_execution_events event
             WHERE event.company_id=NEW.company_id AND event.id=NEW.source_id
               AND event.task_id=NEW.task_id AND event.run_id=NEW.run_id
               AND event.ts=NEW.occurred_at
        ) THEN
            RAISE EXCEPTION 'run evidence does not match the canonical execution event'
                USING ERRCODE='23514';
        END IF;
    ELSIF NEW.source_table='agent_runs' THEN
        IF NEW.event_kind NOT IN ('admitted','attempt_started','censored')
           OR NEW.source_id<>NEW.run_id OR NOT EXISTS(
            SELECT 1 FROM agent_runs run
             WHERE run.company_id=NEW.company_id AND run.task_id=NEW.task_id
               AND run.id=NEW.run_id
        ) THEN
            RAISE EXCEPTION 'run evidence does not match the canonical run'
                USING ERRCODE='23514';
        END IF;
    ELSE
        RAISE EXCEPTION 'source table is not valid for this economics event'
            USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql SET search_path=pg_catalog,public;

CREATE TRIGGER workflow_economics_run_event_source_guard
    BEFORE INSERT ON company_workflow_economics_run_events
    FOR EACH ROW EXECUTE FUNCTION company_workflow_economics_validate_run_event();

CREATE TABLE company_workflow_economics_spend_links (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    run_event_id    UUID NOT NULL,
    spend_event_id  UUID NOT NULL,
    source_digest   TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    occurred_at     TIMESTAMPTZ NOT NULL,
    recorded_at     TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT workflow_economics_spend_link_run_event_fk
        FOREIGN KEY(company_id,run_event_id)
        REFERENCES company_workflow_economics_run_events(company_id,id) ON DELETE CASCADE,
    CONSTRAINT workflow_economics_spend_link_spend_fk
        FOREIGN KEY(company_id,spend_event_id)
        REFERENCES spend_events(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT workflow_economics_spend_link_digest_chk
        CHECK (source_digest ~ '^[0-9a-f]{64}$'),
    CONSTRAINT workflow_economics_spend_link_idempotency_chk
        CHECK (btrim(idempotency_key)<>'' AND char_length(idempotency_key)<=256),
    CONSTRAINT uq_workflow_economics_spend_link_idempotency
        UNIQUE(company_id,idempotency_key),
    CONSTRAINT uq_workflow_economics_spend_event
        UNIQUE(company_id,spend_event_id)
);

CREATE OR REPLACE FUNCTION company_workflow_economics_validate_spend_link()
RETURNS trigger AS $$
BEGIN
    IF NOT EXISTS(
        SELECT 1
          FROM company_workflow_economics_run_events event
          JOIN spend_events spend
            ON spend.company_id=event.company_id AND spend.id=NEW.spend_event_id
         WHERE event.company_id=NEW.company_id AND event.id=NEW.run_event_id
           AND spend.task_id=event.task_id
    ) THEN
        RAISE EXCEPTION 'spend link requires exact company, task, run-event lineage'
            USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql SET search_path=pg_catalog,public;

CREATE TRIGGER workflow_economics_spend_link_source_guard
    BEFORE INSERT ON company_workflow_economics_spend_links
    FOR EACH ROW EXECUTE FUNCTION company_workflow_economics_validate_spend_link();

CREATE TABLE company_workflow_economics_snapshots (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    workflow_id         UUID NOT NULL,
    workflow_version    TEXT NOT NULL,
    starts_at           TIMESTAMPTZ NOT NULL,
    ends_at             TIMESTAMPTZ NOT NULL,
    as_of               TIMESTAMPTZ NOT NULL,
    cohort_key          TEXT NOT NULL,
    reporting_currency  TEXT NOT NULL,
    request_digest      TEXT NOT NULL,
    evidence_digest     TEXT NOT NULL,
    evidence            JSONB NOT NULL,
    quality             JSONB NOT NULL,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT workflow_economics_snapshot_workflow_fk
        FOREIGN KEY(company_id,workflow_id)
        REFERENCES company_workflow_states(company_id,id) ON DELETE CASCADE,
    CONSTRAINT workflow_economics_snapshot_window_chk
        CHECK (starts_at<ends_at AND ends_at<=as_of),
    CONSTRAINT workflow_economics_snapshot_version_chk
        CHECK (btrim(workflow_version)<>''),
    CONSTRAINT workflow_economics_snapshot_cohort_chk
        CHECK (btrim(cohort_key)<>''),
    CONSTRAINT workflow_economics_snapshot_currency_chk
        CHECK (reporting_currency ~ '^[A-Z]{3}$'),
    CONSTRAINT workflow_economics_snapshot_request_digest_chk
        CHECK (request_digest ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT workflow_economics_snapshot_evidence_digest_chk
        CHECK (evidence_digest ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT workflow_economics_snapshot_evidence_chk
        CHECK (jsonb_typeof(evidence)='object'),
    CONSTRAINT workflow_economics_snapshot_quality_chk
        CHECK (jsonb_typeof(quality)='object'),
    CONSTRAINT uq_workflow_economics_snapshot_request
        UNIQUE(company_id,request_digest)
);

CREATE INDEX idx_workflow_economics_snapshots_lookup
    ON company_workflow_economics_snapshots(
        company_id,workflow_id,workflow_version,as_of DESC
    );

CREATE OR REPLACE FUNCTION company_workflow_economics_forbid_evidence_mutation()
RETURNS trigger AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS(
        SELECT 1 FROM companies WHERE id=OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'workflow economics evidence is append-only'
        USING ERRCODE='23514';
END $$ LANGUAGE plpgsql SET search_path=pg_catalog,public;

CREATE TRIGGER workflow_economics_run_events_append_only
    BEFORE UPDATE OR DELETE ON company_workflow_economics_run_events
    FOR EACH ROW EXECUTE FUNCTION company_workflow_economics_forbid_evidence_mutation();
CREATE TRIGGER workflow_economics_spend_links_append_only
    BEFORE UPDATE OR DELETE ON company_workflow_economics_spend_links
    FOR EACH ROW EXECUTE FUNCTION company_workflow_economics_forbid_evidence_mutation();
CREATE TRIGGER workflow_economics_snapshots_append_only
    BEFORE UPDATE OR DELETE ON company_workflow_economics_snapshots
    FOR EACH ROW EXECUTE FUNCTION company_workflow_economics_forbid_evidence_mutation();

ALTER TABLE company_workflow_economics_run_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_workflow_economics_spend_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_workflow_economics_snapshots ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_workflow_economics_run_events
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_workflow_economics_spend_links
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_workflow_economics_snapshots
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());

REVOKE ALL ON company_workflow_economics_run_events,
    company_workflow_economics_spend_links,company_workflow_economics_snapshots FROM PUBLIC;
GRANT SELECT,INSERT ON company_workflow_economics_run_events,
    company_workflow_economics_spend_links,company_workflow_economics_snapshots
    TO hsm_company_runtime;
GRANT SELECT ON company_workflow_economics_run_events,
    company_workflow_economics_spend_links,company_workflow_economics_snapshots
    TO hsm_company_readonly;
REVOKE ALL ON FUNCTION company_workflow_economics_forbid_evidence_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_workflow_economics_validate_run_event() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_workflow_economics_validate_spend_link() FROM PUBLIC;

COMMENT ON TABLE company_workflow_economics_run_events IS
    'Append-only receipt projection for read-only workflow economics; never execution authority.';
COMMENT ON TABLE company_workflow_economics_snapshots IS
    'Immutable as-of economics evidence snapshots keyed by canonical request digest.';
