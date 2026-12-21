# Migration metadata ACL diagnosis

The original readonly-login inspection failed with psql exit3 and `permission denied for table _sqlx_migrations`. The separately recorded failure is parent-reported; new probes in this directory were executed in this session using fixed SQL, protected environment-only credentials, and read-only transactions. No GRANT, administrator fallback, operating schema change, or customer-row query was made.

The live ledger belongs to `hsm_company_migration_owner`. Its ACL grants the migration owner full table rights and `hsm_company_runtime` SELECT/INSERT/UPDATE/DELETE. `hsm_company_readonly` has no ledger SELECT. Each authenticated LOGIN is NOINHERIT with only its own capability membership, INHERIT FALSE/SET TRUE. Thus a raw runtime or readonly LOGIN cannot read this table. Existing runtime DML is reported, not changed by this diagnosis.

The raw configured runtime-login metadata count probe failed with exit3. The same configured runtime LOGIN explicitly assuming its already-granted `hsm_company_runtime` inside BEGIN READ ONLY passed. This matches `crates/company-os-core/src/database.rs:628`: application pools explicitly SET ROLE. Startup provenance checks use the migration capability pool (lines175–191), whose role owns the ledger, rather than the readonly pool. The initial inspection failure alone does not establish an API startup failure.

Bootstrap `infrastructure/docker/postgres-init/10-company-os-roles.sh:131` declares non-inheriting memberships; migration `20260728010000__company_ledger_roles_and_terminal_receipts.sql:1487` grants readonly SELECT only by default for future tables. The SQLx ledger already existed before that migration. No missing grant needs to be invented for this helper.

Root approved changing `read-operating-ledger.mjs` to the explicit runtime connection + SET LOCAL ROLE hsm_company_runtime + BEGIN READ ONLY/ROLLBACK. The updated helper passed and wrote `operating-ledger-before.json`: 493 rows. `operating-ledger-C1-baseline-comparison.json` proves all493 versions/checksums/success flags match private baseline `9ac1990911670f8e085c0340a42c848ada35e134`; no missing/extra/changed/failed rows. This is private operating-baseline evidence, not full API/app integration or canonical release certification.

The supplied C6/C7 candidate still requires complete actual build and fresh/upgrade public API fixtures. Those gates are not implied by metadata-read success.
