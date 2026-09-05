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
