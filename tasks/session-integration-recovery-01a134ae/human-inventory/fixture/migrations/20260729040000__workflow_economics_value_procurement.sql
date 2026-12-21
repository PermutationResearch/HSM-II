-- Append-only customer-value and procurement evidence. An LLM may explain these
-- rows but cannot create willingness-to-pay authority or numeric truth.

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_customers_company_id_id
    ON company_customers(company_id,id);

CREATE TABLE company_workflow_value_events (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id       UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    workflow_id      UUID NOT NULL,
    workflow_version TEXT NOT NULL,
    task_id          UUID,
    customer_id      UUID NOT NULL,
    value_type       TEXT NOT NULL,
    evidence_status  TEXT NOT NULL,
    amount           NUMERIC(24,8) NOT NULL,
    unit             TEXT NOT NULL,
    currency         TEXT,
    provenance       TEXT NOT NULL,
    confidence       TEXT NOT NULL,
    source_type      TEXT NOT NULL,
    source_id        TEXT NOT NULL,
    evidence_ref     TEXT NOT NULL,
    idempotency_key  TEXT NOT NULL,
    supersedes_id    UUID,
    occurred_at      TIMESTAMPTZ NOT NULL,
    recorded_at      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    metadata         JSONB NOT NULL DEFAULT '{}'::jsonb,

    CONSTRAINT workflow_value_event_workflow_fk
        FOREIGN KEY(company_id,workflow_id)
        REFERENCES company_workflow_states(company_id,id) ON DELETE CASCADE,
    CONSTRAINT workflow_value_event_task_fk
        FOREIGN KEY(company_id,task_id) REFERENCES tasks(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT workflow_value_event_customer_fk
        FOREIGN KEY(company_id,customer_id)
        REFERENCES company_customers(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT workflow_value_event_supersedes_fk
        FOREIGN KEY(company_id,supersedes_id)
        REFERENCES company_workflow_value_events(company_id,id),
    CONSTRAINT uq_workflow_value_event_company_id UNIQUE(company_id,id),
    CONSTRAINT uq_workflow_value_event_idempotency UNIQUE(company_id,idempotency_key),
    CONSTRAINT uq_workflow_value_event_source UNIQUE(company_id,source_type,source_id),
    CONSTRAINT workflow_value_event_version_chk CHECK (btrim(workflow_version)<>''),
    CONSTRAINT workflow_value_event_type_chk CHECK (value_type IN (
        'revenue','cost_avoided','cash_accelerated','loss_avoided',
        'time_saved','quality'
    )),
    CONSTRAINT workflow_value_event_status_chk
        CHECK (evidence_status IN ('realized','estimated')),
    CONSTRAINT workflow_value_event_amount_chk CHECK (amount>=0),
    CONSTRAINT workflow_value_event_unit_chk CHECK (
        (value_type IN ('revenue','cost_avoided','cash_accelerated','loss_avoided')
            AND unit='money' AND currency ~ '^[A-Z]{3}$')
        OR
        (value_type='time_saved' AND unit IN ('seconds','minutes','hours') AND currency IS NULL)
        OR
        (value_type='quality' AND unit IN ('count','ratio','basis_points') AND currency IS NULL)
    ),
    CONSTRAINT workflow_value_event_realized_chk CHECK (
        evidence_status<>'realized'
        OR (provenance='observed' AND confidence IN ('verified','high'))
    ),
    CONSTRAINT workflow_value_event_provenance_chk
        CHECK (provenance IN ('observed','operator_supplied','estimated','derived')),
    CONSTRAINT workflow_value_event_confidence_chk
        CHECK (confidence IN ('verified','high','medium','low','unknown')),
    CONSTRAINT workflow_value_event_source_chk CHECK (
        btrim(source_type)<>'' AND source_type<>'llm_score'
        AND btrim(source_id)<>'' AND btrim(evidence_ref)<>''
        AND btrim(idempotency_key)<>'' AND char_length(idempotency_key)<=256
    ),
    CONSTRAINT workflow_value_event_metadata_chk CHECK (jsonb_typeof(metadata)='object'),
    CONSTRAINT workflow_value_event_supersedes_self_chk
        CHECK (supersedes_id IS NULL OR supersedes_id<>id)
);

CREATE INDEX idx_workflow_value_events_window
    ON company_workflow_value_events(
        company_id,workflow_id,workflow_version,occurred_at,customer_id
    );

CREATE TABLE company_workflow_procurement_events (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    workflow_id         UUID NOT NULL,
    workflow_version    TEXT NOT NULL,
    customer_id         UUID NOT NULL,
    sequence            BIGINT NOT NULL,
    stage               TEXT NOT NULL,
    commercial_evidence TEXT,
    amount              NUMERIC(24,8),
    currency            TEXT,
    blocker_code        TEXT,
    blocker_detail      TEXT,
    source_type         TEXT NOT NULL,
    source_id           TEXT NOT NULL,
    evidence_ref        TEXT NOT NULL,
    confidence          TEXT NOT NULL,
    idempotency_key     TEXT NOT NULL,
    supersedes_id       UUID,
    occurred_at         TIMESTAMPTZ NOT NULL,
    recorded_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    metadata            JSONB NOT NULL DEFAULT '{}'::jsonb,

    CONSTRAINT workflow_procurement_event_workflow_fk
        FOREIGN KEY(company_id,workflow_id)
        REFERENCES company_workflow_states(company_id,id) ON DELETE CASCADE,
    CONSTRAINT workflow_procurement_event_customer_fk
        FOREIGN KEY(company_id,customer_id)
        REFERENCES company_customers(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT workflow_procurement_event_supersedes_fk
        FOREIGN KEY(company_id,supersedes_id)
        REFERENCES company_workflow_procurement_events(company_id,id),
    CONSTRAINT uq_workflow_procurement_event_company_id UNIQUE(company_id,id),
    CONSTRAINT uq_workflow_procurement_event_sequence
        UNIQUE(company_id,workflow_id,workflow_version,customer_id,sequence),
    CONSTRAINT uq_workflow_procurement_event_idempotency UNIQUE(company_id,idempotency_key),
    CONSTRAINT uq_workflow_procurement_event_source UNIQUE(company_id,source_type,source_id),
    CONSTRAINT workflow_procurement_event_version_chk CHECK (btrim(workflow_version)<>''),
    CONSTRAINT workflow_procurement_event_sequence_chk CHECK (sequence>0),
    CONSTRAINT workflow_procurement_event_stage_chk CHECK (stage IN (
        'discovery','security','legal','it_integration','pilot',
        'commercial_approval','signed','rejected','renewal','expansion'
    )),
    CONSTRAINT workflow_procurement_event_commercial_chk CHECK (
        commercial_evidence IS NULL
        OR commercial_evidence IN (
            'paid_pilot_accepted','contract_signed','renewal','expansion','explicit_rejection'
        )
    ),
    CONSTRAINT workflow_procurement_event_commercial_stage_chk CHECK (
        commercial_evidence IS NULL
        OR (commercial_evidence='paid_pilot_accepted' AND stage='pilot')
        OR (commercial_evidence='contract_signed' AND stage='signed')
        OR (commercial_evidence='renewal' AND stage='renewal')
        OR (commercial_evidence='expansion' AND stage='expansion')
        OR (commercial_evidence='explicit_rejection' AND stage='rejected')
    ),
    CONSTRAINT workflow_procurement_event_amount_chk CHECK (
        (commercial_evidence IN (
            'paid_pilot_accepted','contract_signed','renewal','expansion'
        ) AND amount IS NOT NULL AND amount>=0 AND currency ~ '^[A-Z]{3}$')
        OR
        ((commercial_evidence IS NULL OR commercial_evidence NOT IN (
            'paid_pilot_accepted','contract_signed','renewal','expansion'
        )) AND amount IS NULL AND currency IS NULL)
    ),
    CONSTRAINT workflow_procurement_event_authority_chk CHECK (
        commercial_evidence IS NULL
        OR (
            confidence IN ('verified','high')
            AND source_type IN (
                'payment_receipt','signed_contract','crm_stage','customer_rejection',
                'renewal_record','expansion_record','paid_pilot_contract'
            )
        )
    ),
    CONSTRAINT workflow_procurement_event_rejection_chk CHECK (
        commercial_evidence<>'explicit_rejection'
        OR (blocker_code IS NOT NULL AND btrim(blocker_code)<>'')
    ),
    CONSTRAINT workflow_procurement_event_source_chk CHECK (
        btrim(source_type)<>'' AND source_type<>'llm_score'
        AND btrim(source_id)<>'' AND btrim(evidence_ref)<>''
        AND btrim(idempotency_key)<>'' AND char_length(idempotency_key)<=256
    ),
    CONSTRAINT workflow_procurement_event_confidence_chk
        CHECK (confidence IN ('verified','high','medium','low','unknown')),
    CONSTRAINT workflow_procurement_event_metadata_chk CHECK (jsonb_typeof(metadata)='object'),
    CONSTRAINT workflow_procurement_event_supersedes_self_chk
        CHECK (supersedes_id IS NULL OR supersedes_id<>id)
);

CREATE INDEX idx_workflow_procurement_events_timeline
    ON company_workflow_procurement_events(
        company_id,workflow_id,workflow_version,customer_id,sequence
    );

CREATE OR REPLACE FUNCTION company_workflow_commercial_evidence_guard()
RETURNS trigger AS $$
DECLARE prior RECORD;
BEGIN
    IF TG_OP IN ('UPDATE','DELETE') THEN
        IF TG_OP='DELETE' AND NOT EXISTS(
            SELECT 1 FROM companies WHERE id=OLD.company_id
        ) THEN RETURN OLD; END IF;
        RAISE EXCEPTION 'workflow commercial evidence is append-only'
            USING ERRCODE='23514';
    END IF;
    IF NEW.supersedes_id IS NOT NULL THEN
        EXECUTE format('SELECT workflow_id,workflow_version,customer_id FROM %I WHERE company_id=$1 AND id=$2',TG_TABLE_NAME)
           INTO STRICT prior USING NEW.company_id,NEW.supersedes_id;
        IF prior.workflow_id<>NEW.workflow_id
           OR prior.workflow_version<>NEW.workflow_version
           OR prior.customer_id<>NEW.customer_id THEN
            RAISE EXCEPTION 'commercial correction must preserve workflow version and customer'
                USING ERRCODE='23514';
        END IF;
        IF EXISTS(
            SELECT 1 FROM company_workflow_value_events correction
             WHERE TG_TABLE_NAME='company_workflow_value_events'
               AND correction.company_id=NEW.company_id
               AND correction.supersedes_id=NEW.supersedes_id
        ) OR EXISTS(
            SELECT 1 FROM company_workflow_procurement_events correction
             WHERE TG_TABLE_NAME='company_workflow_procurement_events'
               AND correction.company_id=NEW.company_id
               AND correction.supersedes_id=NEW.supersedes_id
        ) THEN
            RAISE EXCEPTION 'commercial evidence already has a correction'
                USING ERRCODE='23514';
        END IF;
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql SET search_path=pg_catalog,public;

CREATE TRIGGER workflow_value_events_guard
    BEFORE INSERT OR UPDATE OR DELETE ON company_workflow_value_events
    FOR EACH ROW EXECUTE FUNCTION company_workflow_commercial_evidence_guard();
CREATE TRIGGER workflow_procurement_events_guard
    BEFORE INSERT OR UPDATE OR DELETE ON company_workflow_procurement_events
    FOR EACH ROW EXECUTE FUNCTION company_workflow_commercial_evidence_guard();

ALTER TABLE company_workflow_value_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_workflow_procurement_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_workflow_value_events
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
CREATE POLICY company_isolation ON company_workflow_procurement_events
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
REVOKE ALL ON company_workflow_value_events,company_workflow_procurement_events FROM PUBLIC;
GRANT SELECT,INSERT ON company_workflow_value_events,company_workflow_procurement_events
    TO hsm_company_runtime;
GRANT SELECT ON company_workflow_value_events,company_workflow_procurement_events
    TO hsm_company_readonly;
REVOKE ALL ON FUNCTION company_workflow_commercial_evidence_guard() FROM PUBLIC;

COMMENT ON TABLE company_workflow_value_events IS
    'Realized and estimated customer value remain explicitly distinct.';
COMMENT ON TABLE company_workflow_procurement_events IS
    'Only paid, contracted, renewed, expanded, or rejected events support willingness-to-pay claims.';
