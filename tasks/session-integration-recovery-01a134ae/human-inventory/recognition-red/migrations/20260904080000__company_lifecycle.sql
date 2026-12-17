-- Separate disposable companies from real ones.
--
-- companies had no way to say "this row is a test fixture". Two independent
-- sources wrote into the same table as the operating companies:
--
--   1. Local cargo tests. scripts/company-os-sacred-loops.sh defaulted
--      HSM_COMPANY_OS_DATABASE_URL to the runtime database itself, so
--      seed_company() in tests/company_os_sacred_loops.rs (and the direct
--      INSERT INTO companies in crates/company-os-core) landed fixtures in
--      production. Each run minted a fresh uuid slug, so they accumulated.
--   2. Runtime probe binaries. src/bin/hsm_vcs_broker_probe.rs connects to the
--      live database by design and mints a company per run; a separate test
--      database cannot fix those.
--
-- Audited 2026-09-04 against the live database: 138 companies, of which 115
-- were fixtures sitting alongside the syndicate that carries the SDC Enticy
-- insurance file. Reads now filter on lifecycle; source (1) is fixed by
-- pointing the scripts at a dedicated database, and source (2) by stamping
-- lifecycle='fixture' at the seed site.

ALTER TABLE companies
    ADD COLUMN IF NOT EXISTS lifecycle TEXT NOT NULL DEFAULT 'production';

-- Backfill the fixture families that already exist. Patterns are anchored to
-- the slug shapes the generators produce, never to display names, which are
-- free text and collide (sixteen rows are called "Company OS ... Proof").
--
-- The companies row is the projection of an append-only ledger of complete
-- row images (20260809163000). companies_configuration_before_update refuses
-- any row write whose OLD image differs from the last event's snapshot. Two
-- things make the images differ here: this migration's own new column, and
-- the columns 20260823030000 added without an event. On the operating
-- database the first backfilled row failed with "company projection drift:
-- event version 1 does not match the projection"; the empty test database
-- never exercised the path.
--
-- The rebuild bypass (hsm.projection_rebuild_kind) is not the answer: it is
-- bound to an hsm_admin session by design and the migration login is not one.
-- The answer is the one 20260809163000 itself used: write the events. Every
-- company gets a baseline if it has none, then a rebase event carrying the
-- row image it has today, so the ledger is whole again and the UPDATE below
-- appends ordinary company_changed events through the trigger, attributed to
-- this migration.
SELECT set_config('hsm.company_event_actor', 'migration:20260904080000', TRUE);
SELECT set_config('hsm.company_event_reason', 'lifecycle backfill: disposable fixture companies', TRUE);

INSERT INTO company_configuration_events(
    company_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason
)
SELECT company.id, 1, 'company_baseline.v1', 1, NULL, to_jsonb(company),
       'migration:20260904080000',
       'baseline for a company row that had no configuration history'
  FROM companies AS company
 WHERE NOT EXISTS (
        SELECT 1 FROM company_configuration_events AS event
         WHERE event.company_id = company.id
       )
 ORDER BY company.id;

INSERT INTO company_configuration_events(
    company_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason
)
SELECT company.id, last_event.aggregate_version + 1, 'company_changed.v1', 1,
       last_event.snapshot, to_jsonb(company),
       'migration:20260904080000',
       'schema rebase: the row image gained columns (lifecycle; attractor_definition and minimum_viable_operating_set from 20260823030000) that no event carried'
  FROM companies AS company
  JOIN LATERAL (
        SELECT event.aggregate_version, event.event_type, event.snapshot
          FROM company_configuration_events AS event
         WHERE event.company_id = company.id
         ORDER BY event.aggregate_version DESC
         LIMIT 1
       ) AS last_event ON TRUE
 WHERE last_event.event_type NOT IN ('company_deleted.v1', 'company_deleted.v2')
   AND last_event.snapshot IS DISTINCT FROM to_jsonb(company)
 ORDER BY company.id;

UPDATE companies SET lifecycle = 'fixture'
WHERE lifecycle = 'production'
  AND (
        slug LIKE 'vcs-broker-probe-%'
     OR slug LIKE 'sacred-mem-%'
     OR slug LIKE 'sacred-policy-%'
     OR slug LIKE 'sacred-trace-%'
     OR slug LIKE 'sacred-task-%'
     OR slug LIKE 'sacred-cxo-%'
     OR slug LIKE 'sacred-router-%'
     OR slug LIKE 'company-os-launch-proof%'
     OR slug LIKE 'company-os-live-proof-%'
     OR slug LIKE 'company-os-competitor-proof-%'
     OR slug LIKE 'company-os-research-proof-%'
     OR slug LIKE 'company-os-launch-diagnostic-%'
     OR slug LIKE 'live-http-approval-%'
     OR slug LIKE 'new-operator-smoke-%'
     OR slug LIKE 'agentchat-fresh-%'
     OR slug LIKE 'investor-demo-%'
     OR slug LIKE 'sdk-smoke%'
     OR slug LIKE 'sdk-full-smoke-%'
     OR slug LIKE 'sdk-ts-memory-%'
     OR slug LIKE 'news-digest-smoke%'
     OR slug LIKE 'write-lane-e2e-%'
     OR slug LIKE 'principal-shape-%'
     OR slug LIKE 'chat-debug-%'
     OR slug LIKE 'gg-debug-%'
     OR slug LIKE 'ggdbg-%'
     OR slug LIKE 'guardrail-%'
     OR slug LIKE 'acme-launch-works-%'
     OR slug IN (
            'news-brief-demo',
            'auto-bootstrap-demo',
            'hsm-fle-live-proof',
            'mixed-edge-deadlock',
            'test'
        )
  );

-- Fail closed if a pattern reached an operating company. This list is the
-- audited set of real companies as of 2026-09-04: the property-management
-- mandates, the two ventures, the control plane, and the sixteen agent packs
-- imported from ~/.hsm/company-packs.
DO $company_lifecycle_guard$
DECLARE
    misfiled_count BIGINT;
    misfiled_sample TEXT;
BEGIN
    SELECT count(*), string_agg(slug, ', ')
    INTO misfiled_count, misfiled_sample
    FROM companies
    WHERE lifecycle = 'fixture'
      AND slug IN (
            'gestion-velora-inc', 'sdc-enticy', 'unite-1401-enticy-location',
            'sdc-st-hyacinthe-des-seigneurs', 'callit', 'hsm-ii-control-plane',
            'gstack', 'superpowers', 'clawteam-capital', 'clawteam-engineering',
            'clawteam-research-lab', 'compound-engineering-co', 'agency-agents',
            'fullstack-forge', 'product-compass-consulting',
            'donchitos-game-studio', 'taches-creative', 'minimax-studio',
            'trail-of-bits-security', 'aeon-intelligence',
            'agentsys-engineering', 'kdense-science-lab', 'redoak-review'
      );
    IF misfiled_count > 0 THEN
        RAISE EXCEPTION
            'company lifecycle backfill marked % operating company/companies as fixtures (%); tighten the slug patterns before applying',
            misfiled_count, misfiled_sample;
    END IF;
END
$company_lifecycle_guard$;

ALTER TABLE companies
    ADD CONSTRAINT companies_lifecycle_chk CHECK (lifecycle IN ('production', 'fixture'));

CREATE INDEX IF NOT EXISTS idx_companies_lifecycle ON companies(lifecycle);
