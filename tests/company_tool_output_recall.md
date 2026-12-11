# Company tool-output recall checks

The four ordinary tests in `company_tool_output_recall.rs` use the public
registry facade and an in-memory spill store. Run them with:

```sh
bash scripts/cargo-reliable.sh test --no-default-features --test company_tool_output_recall
```

The ignored live test requires `s3-object-storage`, a fully migrated scratch
database whose name begins `company_compression_pilot_test_`, and standard
`HSM_OBJECT_STORE=s3` / `HSM_S3_*` configuration for a designated test bucket.
Supply secrets through protected environment configuration; never paste them
into logs or command arguments. The explicit database override is
`HSM_TOOL_COMPRESSION_LIVE_DATABASE_URL`.
Use a separate `HSM_TOOL_COMPRESSION_LIVE_FIXTURE_DATABASE_URL` for fixture-admin
company seeding. Both URLs must point to the same local scratch database. The
exercise connection explicitly sets `hsm_company_runtime` on every connection;
its LOGIN must hold that capability role. Agent-run writes and artifact reads
use tenant transactions. The fixture-admin connection never performs recall.

```sh
HSM_TOOL_COMPRESSION_LIVE_TEST=1 HSM_TASK_AWARE_TOOL_COMPRESSION=1 \
  bash scripts/cargo-reliable.sh test \
  --no-default-features --features s3-object-storage \
  --test company_tool_output_recall \
  company_store_live_postgres_s3_roundtrip_and_refusals -- --ignored --nocapture
```

The live test creates only UUID fixture companies and runs inside that scratch
database. It verifies real PostgreSQL artifact/governance indexing, real S3
original persistence and readback, idempotent receipts, exact paginated recall,
tenant/run/session refusal, wrong expected digests, and changed stored objects.
It also runs the task-aware provider loop through the actual registry and spill
store, checking verified goal evidence and original-output recall at the
model-facing boundary. The provider and source-file read are controlled fixtures;
the external tool-journal completion sink is recorded in memory. This test does
not certify production private-journal admission or a live model's solve quality.

To prove the goal-retention regression, run the same live test with
`HSM_TASK_AWARE_TOOL_COMPRESSION=0`. Storage/recall checks still run, but the
pipeline uses the baseline reducer and must fail its verified goal-evidence
assertion. Re-enable the flag and repeat to obtain the corresponding green run.

After either success or a failed assertion, the test deletes only its indexed
fixture object keys and verifies they are missing. The caller must always drop
the scratch database afterward; append-only receipts are deliberately preserved
until that drop. Prefer a dedicated UUID test bucket, and remove any remaining
objects in that owned bucket before deleting it. This also handles an interrupted
test or an ambiguous upload/index failure without touching shared objects.

For isolated local verification, the repository runner accepts an already
compiled S3-enabled test executable, PostgreSQL 16+ tools, AWS CLI, and a
reviewed SeaweedFS 4.48 `weed` executable:

```sh
python3 scripts/company-os-compression-live-check.py \
  --work-root /absolute/owner-only/evidence-directory \
  --test-binary /absolute/path/to/company_tool_output_recall-test \
  --s3-server /absolute/path/to/weed
```

The runner initializes its own cluster, applies the current migration chain
with SQLx checksums, seeds through a separate administration connection, and
executes the storage checks as `hsm_company_runtime`. It runs the four ordinary
tests, the expected baseline regression, and the task-aware live test. It
verifies deletion of its UUID bucket, joins its own services, and retains
redacted logs, input digests, migration checksums, and a report. Local S3
conformance does not validate Fil.one credentials or a production deployment.
