-- goal_coverage_stats: one live snapshot row per company.
--
-- The operator database already carries UNIQUE (company_id) as
-- uq_goal_coverage_stats_company (added out-of-band to stop unbounded
-- append growth), but migrations never gained it, so fresh databases had
-- neither the constraint nor any way to run the KPI tick's upsert. Dedupe
-- (keep the newest snapshot per company), then add the constraint exactly
-- where it does not already exist. Both steps are no-ops on the operator
-- database.
DELETE FROM goal_coverage_stats stale
 WHERE EXISTS (
    SELECT 1 FROM goal_coverage_stats newer
     WHERE newer.company_id = stale.company_id
       AND (newer.computed_at > stale.computed_at
            OR (newer.computed_at = stale.computed_at AND newer.id > stale.id))
 );

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint WHERE conname = 'uq_goal_coverage_stats_company'
    ) THEN
        ALTER TABLE goal_coverage_stats
            ADD CONSTRAINT uq_goal_coverage_stats_company UNIQUE (company_id);
    END IF;
END
$$;
