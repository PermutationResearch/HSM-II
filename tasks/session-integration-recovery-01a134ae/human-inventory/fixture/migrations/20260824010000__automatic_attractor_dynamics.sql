-- Company-authored measurable attractors and append-only convergence/stability evidence.
-- Measurements are advisory. They create no execution, admission, policy, episode, or recovery authority.

ALTER TABLE public.companies
    DROP CONSTRAINT companies_attractor_definition_shape_chk,
    ADD CONSTRAINT companies_attractor_definition_shape_chk CHECK (
        attractor_definition IS NULL OR (
            jsonb_typeof(attractor_definition) = 'object'
            AND attractor_definition->>'schema' IN (
                'company_attractor_definition.v1',
                'company_attractor_definition.v2'
            )
            AND COALESCE(attractor_definition->>'definitionId','')
                ~ '^[0-9a-fA-F-]{36}$'
            AND btrim(COALESCE(attractor_definition->>'name','')) <> ''
            AND btrim(COALESCE(attractor_definition->>'regimeId','')) <> ''
            AND jsonb_typeof(attractor_definition->'desiredConditions') = 'array'
            AND jsonb_array_length(attractor_definition->'desiredConditions') BETWEEN 1 AND 100
            AND jsonb_typeof(attractor_definition->'stabilityCriteria') = 'array'
            AND jsonb_array_length(attractor_definition->'stabilityCriteria') BETWEEN 1 AND 100
            AND (
                attractor_definition->>'schema' = 'company_attractor_definition.v1'
                OR jsonb_typeof(attractor_definition->'measurementPolicy') = 'object'
            )
        )
    );

CREATE TABLE public.company_attractor_measurements (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    definition_id UUID NOT NULL,
    configuration_version BIGINT NOT NULL,
    observed_at TIMESTAMPTZ NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    sample_interval_seconds BIGINT NOT NULL,
    normalized_distance DOUBLE PRECISION,
    previous_distance DOUBLE PRECISION,
    convergence_velocity_per_hour DOUBLE PRECISION,
    convergence_status TEXT NOT NULL,
    basin_status TEXT NOT NULL,
    stability_status TEXT NOT NULL,
    stable_observation_count BIGINT NOT NULL,
    completeness TEXT NOT NULL,
    payload JSONB NOT NULL,
    idempotency_key TEXT NOT NULL,
    CONSTRAINT company_attractor_measurements_version_chk
        CHECK (configuration_version >= 0),
    CONSTRAINT company_attractor_measurements_interval_chk
        CHECK (sample_interval_seconds BETWEEN 15 AND 86400),
    CONSTRAINT company_attractor_measurements_distance_chk CHECK (
        (normalized_distance IS NULL OR (
            normalized_distance >= 0
            AND normalized_distance NOT IN ('Infinity'::float8,'-Infinity'::float8,'NaN'::float8)
        ))
        AND (previous_distance IS NULL OR (
            previous_distance >= 0
            AND previous_distance NOT IN ('Infinity'::float8,'-Infinity'::float8,'NaN'::float8)
        ))
        AND (convergence_velocity_per_hour IS NULL OR
            convergence_velocity_per_hour NOT IN ('Infinity'::float8,'-Infinity'::float8,'NaN'::float8))
    ),
    CONSTRAINT company_attractor_measurements_convergence_chk CHECK (
        convergence_status IN (
            'insufficient_evidence','converging','diverging','stationary'
        )
    ),
    CONSTRAINT company_attractor_measurements_basin_chk
        CHECK (basin_status IN ('inside','outside','unknown')),
    CONSTRAINT company_attractor_measurements_stability_chk CHECK (
        stability_status IN ('insufficient_evidence','unstable','provisional','stable')
    ),
    CONSTRAINT company_attractor_measurements_completeness_chk
        CHECK (completeness IN ('complete','partial')),
    CONSTRAINT company_attractor_measurements_count_chk
        CHECK (stable_observation_count >= 0),
    CONSTRAINT company_attractor_measurements_shape_chk CHECK (
        jsonb_typeof(payload) = 'object'
        AND payload->>'schema' = 'company_attractor_measurement.v1'
        AND payload->>'definitionId' = definition_id::text
        AND (payload->>'configurationVersion')::bigint = configuration_version
        AND payload->>'convergenceStatus' = convergence_status
        AND payload->>'basinStatus' = basin_status
        AND payload->>'stabilityStatus' = stability_status
        AND payload->>'completeness' = completeness
        AND COALESCE((payload->>'advisoryOnly')::boolean,false)
        AND NOT COALESCE((payload->>'changesExecution')::boolean,true)
        AND NOT COALESCE((payload->>'opensEpisode')::boolean,true)
    ),
    CONSTRAINT company_attractor_measurements_time_chk
        CHECK (observed_at <= recorded_at),
    CONSTRAINT company_attractor_measurements_idempotency_chk CHECK (
        idempotency_key = btrim(idempotency_key)
        AND idempotency_key <> ''
        AND char_length(idempotency_key) <= 500
    ),
    UNIQUE(company_id,idempotency_key),
    UNIQUE(company_id,id)
);

CREATE INDEX company_attractor_measurements_history_idx
    ON public.company_attractor_measurements(
        company_id,definition_id,configuration_version,observed_at DESC,id DESC
    );

CREATE TRIGGER company_attractor_measurements_append_only
BEFORE UPDATE OR DELETE ON public.company_attractor_measurements
FOR EACH ROW EXECUTE FUNCTION public.company_resilience_append_only_guard();

ALTER TABLE public.company_attractor_measurements ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_attractor_measurements FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_attractor_measurements
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());
REVOKE ALL ON public.company_attractor_measurements FROM PUBLIC;

DO $$
BEGIN
    IF to_regrole('hsm_company_readonly') IS NOT NULL THEN
        GRANT SELECT ON public.company_attractor_measurements TO hsm_company_readonly;
    END IF;
    IF to_regrole('hsm_company_runtime') IS NOT NULL THEN
        GRANT SELECT,INSERT ON public.company_attractor_measurements TO hsm_company_runtime;
    END IF;
END;
$$;

COMMENT ON TABLE public.company_attractor_measurements IS
    'Append-only supervised measurements of company-authored attractor distance, convergence, basin membership, and stability. Advisory only; sampled observations can miss between-tick excursions.';
