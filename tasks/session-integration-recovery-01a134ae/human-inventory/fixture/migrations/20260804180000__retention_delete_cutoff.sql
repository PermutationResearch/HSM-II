-- Bead hsm-company-retention-policies-unenforced-bil, collector slice: the
-- delete-action cutoff resolver.
--
-- Read-time expiry (20260801070000 / 20260801090000 view substitutions) is
-- driven by company_retention_cutoff, which is deliberately action-agnostic:
-- hiding a row is strictly weaker than every action in the vocabulary, so the
-- most restrictive enabled policy of ANY action may govern reads.
--
-- Physical reclamation is not action-agnostic. A collector may only DELETE
-- under a policy that says delete. This resolver answers "before which
-- timestamp may rows of this subject be physically removed":
--
--   * only enabled action='delete' policies participate; the most restrictive
--     (smallest retention_days) wins, matching the read resolver's choice;
--   * a legal hold on ANY enabled policy for the subject returns NULL,
--     matching company_retention_cutoff exactly -- a hold freezes the subject,
--     it does not merely freeze one policy row;
--   * no enabled delete policy returns NULL, meaning "never delete".
--
-- Invariant, relied on by the collector and asserted in its tests: the delete
-- boundary is never NEWER than the read boundary. min(days) over the delete
-- subset is >= min(days) over all enabled policies, so
--   now() - min(delete days)  <=  now() - min(all days)
-- and every row old enough to delete is already hidden from reads. The
-- collector therefore only ever removes rows that read-time expiry has
-- already made invisible; it can never make data vanish from a live read.
--
-- Callers must delete from the *_stored base tables, not the views: expired
-- rows are invisible through the views by construction, so a DELETE routed
-- through a view would match nothing.
--
-- Grant posture mirrors 20260803100000: EXECUTE is revoked from PUBLIC and
-- not re-granted. The collector runs on the primary pool (table owner). A
-- deployment that runs the console under a non-owner role fails closed with
-- a permission error in the collector tick, not an over-broad grant.

CREATE OR REPLACE FUNCTION public.company_retention_delete_cutoff(
    p_company_id uuid,
    p_subject_type text
) RETURNS timestamptz
LANGUAGE sql
STABLE SECURITY DEFINER
SET search_path TO 'pg_catalog', 'public'
AS $$
    SELECT CASE
        WHEN EXISTS (
            SELECT 1 FROM public.company_retention_policies
             WHERE company_id = p_company_id
               AND subject_type = p_subject_type
               AND enabled
               AND legal_hold
        ) THEN NULL
        ELSE (
            SELECT now() - make_interval(days => min(retention_days))
              FROM public.company_retention_policies
             WHERE company_id = p_company_id
               AND subject_type = p_subject_type
               AND enabled
               AND action = 'delete'
        )
    END
$$;

REVOKE ALL ON FUNCTION public.company_retention_delete_cutoff(UUID, TEXT) FROM PUBLIC;
