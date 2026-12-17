-- Pilot metrics evidence: the seven `production_readiness` contract metrics,
-- measured per self-improvement A/B arm.
--
-- Context. `production_readiness_contract()` lists seven `metrics_to_capture` and
-- forbids savings claims without them. Until now those seven names existed only as
-- string literals in the contract and its test -- nothing collected them, so no
-- efficiency claim about Company OS was measurable, only plausible.
--
-- Six of the seven are derivable from durable ledgers already written in
-- production (agent_run_traces, llm_gateway_events, run_failure_events,
-- company_approval_requests), so per-run observations are computed on read
-- rather than duplicated here. This migration adds only what cannot be derived:
--
--   1. company_pilot_manual_baselines -- `manual_baseline_minutes` is operator
--      testimony about how long a human took. It has no ledger to come from, so
--      it gets an explicit OperatorSupplied home with an attributable supplier,
--      rather than being estimated by a model and laundered into an observation.
--
--   2. company_pilot_metric_snapshots -- a pinned, digest-bound comparison
--      report, so a published number stays tied to the window and evidence that
--      produced it and cannot be silently re-derived later against different data.
--
-- Both tables inherit the workflow-economics recorded_at discipline: recorded_at
-- may not precede occurred_at nor sit in the future, and the runtime role's
-- INSERT grant excludes recorded_at so a writer cannot back-date itself into an
-- already-observed as-of window.

CREATE TABLE company_pilot_manual_baselines (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    -- Pairing key: the stratum this baseline describes (failure class or
    -- workflow key). Comparisons are only ever made within a stratum.
    stratum             TEXT NOT NULL,
    manual_baseline_minutes NUMERIC(12,4) NOT NULL,
    -- How the operator arrived at the number. Free text on purpose: an
    -- unverifiable claim should read as one.
    measurement_note    TEXT NOT NULL,
    supplied_by         TEXT NOT NULL,
    occurred_at         TIMESTAMPTZ NOT NULL,
    recorded_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    superseded_at       TIMESTAMPTZ,

    CONSTRAINT pilot_manual_baseline_stratum_chk
        CHECK (btrim(stratum) <> '' AND stratum = btrim(stratum)),
    CONSTRAINT pilot_manual_baseline_minutes_chk
        CHECK (manual_baseline_minutes > 0 AND manual_baseline_minutes < 100000),
    CONSTRAINT pilot_manual_baseline_note_chk
        CHECK (btrim(measurement_note) <> ''),
    CONSTRAINT pilot_manual_baseline_supplier_chk
        CHECK (btrim(supplied_by) <> ''),
    CONSTRAINT pilot_manual_baseline_recorded_chk
        CHECK (occurred_at <= recorded_at)
);

-- At most one live baseline per stratum; history is kept via superseded_at.
CREATE UNIQUE INDEX uq_pilot_manual_baseline_live
    ON company_pilot_manual_baselines(company_id, stratum)
    WHERE superseded_at IS NULL;

COMMENT ON TABLE company_pilot_manual_baselines IS
    'Operator-supplied manual_baseline_minutes per stratum. Provenance is OperatorSupplied, never Observed: this is testimony, not measurement.';

CREATE TABLE company_pilot_metric_snapshots (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    contract_version    TEXT NOT NULL,
    window_starts_at    TIMESTAMPTZ NOT NULL,
    window_ends_at      TIMESTAMPTZ NOT NULL,
    -- Latest event time included by the collector query.
    as_of               TIMESTAMPTZ NOT NULL,
    -- Full per-arm report: metrics, provenance class, completeness grade, and
    -- the reason an effect estimate was or was not emitted.
    report              JSONB NOT NULL,
    -- SHA-256 over the canonical report bytes, so a stored snapshot cannot be
    -- edited in place and still pass as the evidence a claim cited.
    report_digest       TEXT NOT NULL,
    completeness_grade  TEXT NOT NULL,
    -- False whenever the collector refused to emit an effect estimate.
    effect_estimated    BOOLEAN NOT NULL,
    built_by            TEXT NOT NULL,
    occurred_at         TIMESTAMPTZ NOT NULL,
    recorded_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT pilot_snapshot_window_chk
        CHECK (window_starts_at < window_ends_at),
    CONSTRAINT pilot_snapshot_as_of_chk
        CHECK (as_of >= window_starts_at),
    CONSTRAINT pilot_snapshot_digest_chk
        CHECK (report_digest ~ '^[0-9a-f]{64}$'),
    CONSTRAINT pilot_snapshot_report_chk
        CHECK (jsonb_typeof(report) = 'object'),
    CONSTRAINT pilot_snapshot_grade_chk
        CHECK (completeness_grade IN (
            'complete_observed','complete_with_assumptions','partial','insufficient'
        )),
    CONSTRAINT pilot_snapshot_builder_chk
        CHECK (btrim(built_by) <> ''),
    CONSTRAINT pilot_snapshot_recorded_chk
        CHECK (occurred_at <= recorded_at),
    -- An insufficient report may never carry an effect estimate.
    CONSTRAINT pilot_snapshot_insufficient_has_no_effect_chk
        CHECK (NOT (completeness_grade = 'insufficient' AND effect_estimated))
);

CREATE INDEX idx_pilot_metric_snapshots_window
    ON company_pilot_metric_snapshots(company_id, window_ends_at DESC);

COMMENT ON TABLE company_pilot_metric_snapshots IS
    'Pinned A/B comparison reports for the production_readiness metrics_to_capture contract. effect_estimated=false means the collector declined to claim an effect.';

-- Reuse the workflow-economics recorded_at guard: never in the future.
CREATE TRIGGER pilot_manual_baseline_recorded_at_guard
    BEFORE INSERT ON company_pilot_manual_baselines
    FOR EACH ROW EXECUTE FUNCTION workflow_economics_recorded_at_guard();
CREATE TRIGGER pilot_metric_snapshot_recorded_at_guard
    BEFORE INSERT ON company_pilot_metric_snapshots
    FOR EACH ROW EXECUTE FUNCTION workflow_economics_recorded_at_guard();

-- Column-restricted INSERT: recorded_at is deliberately absent from both column
-- lists, so every runtime write takes the clock_timestamp() default. Default
-- privileges in this schema are read-only, so these literal grants are the only
-- write authority these tables ever hold -- no REVOKE is needed first.
GRANT INSERT (id,company_id,stratum,manual_baseline_minutes,measurement_note,
              supplied_by,occurred_at,superseded_at)
    ON company_pilot_manual_baselines TO hsm_company_runtime;
GRANT INSERT (id,company_id,contract_version,window_starts_at,window_ends_at,
              as_of,report,report_digest,completeness_grade,effect_estimated,
              built_by,occurred_at)
    ON company_pilot_metric_snapshots TO hsm_company_runtime;

GRANT SELECT ON company_pilot_manual_baselines,
                company_pilot_metric_snapshots
    TO hsm_company_runtime;
GRANT UPDATE (superseded_at) ON company_pilot_manual_baselines
    TO hsm_company_runtime;
