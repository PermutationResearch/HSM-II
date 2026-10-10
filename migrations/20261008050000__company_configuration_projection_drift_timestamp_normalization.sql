-- Compare company configuration projections and replayed history by their
-- canonical value while retaining the raw snapshots for diagnosis.
CREATE OR REPLACE FUNCTION public.company_configuration_projection_drift(
    p_company_id UUID
) RETURNS TABLE(
    company_id UUID,
    projected_snapshot JSONB,
    replayed_snapshot JSONB,
    aggregate_version BIGINT,
    has_drift BOOLEAN,
    drift_kind TEXT
)
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    WITH replayed AS (
        SELECT $1::UUID AS company_id, replay.snapshot AS replayed_snapshot,
               replay.aggregate_version, replay.deleted
          FROM public.company_replay_company($1) AS replay
    ), raw AS (
        SELECT replayed.*, CASE WHEN company.id IS NULL THEN NULL
             ELSE public.company_snapshot_with_identity(
                 to_jsonb(company), replayed.company_id, replayed.company_id, 'id')
             END AS projected_snapshot
          FROM replayed
          LEFT JOIN public.companies AS company ON company.id = replayed.company_id
    ), normalized AS (
        SELECT raw.*, public.company_configuration_snapshot_normalize(raw.projected_snapshot)
             AS normalized_projected, public.company_configuration_snapshot_normalize(raw.replayed_snapshot)
             AS normalized_replayed
          FROM raw
    )
    SELECT company_id, projected_snapshot, replayed_snapshot, aggregate_version,
           CASE WHEN deleted AND projected_snapshot IS NULL THEN FALSE
                WHEN NOT deleted AND projected_snapshot IS NOT NULL
                     AND normalized_projected IS NOT DISTINCT FROM normalized_replayed THEN FALSE
                ELSE TRUE END,
           CASE WHEN deleted AND projected_snapshot IS NULL THEN 'deleted_in_sync'
                WHEN deleted AND projected_snapshot IS NOT NULL THEN 'deleted_projection_present'
                WHEN projected_snapshot IS NULL THEN 'projection_missing'
                WHEN normalized_projected IS DISTINCT FROM normalized_replayed THEN 'snapshot_mismatch'
                ELSE 'in_sync' END
      FROM normalized
$$;

REVOKE ALL ON FUNCTION public.company_configuration_projection_drift(UUID) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION public.company_configuration_projection_drift(UUID) TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_configuration_projection_drift(UUID) TO hsm_company_runtime;
    END IF;
END
$$;
