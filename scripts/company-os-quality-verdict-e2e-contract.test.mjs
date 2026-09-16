import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const source = readFileSync(resolve(ROOT, "scripts/company-os-quality-verdict-e2e.sh"), "utf8");

test("quality verdict E2E refuses non-test databases and covers the adversarial matrix", () => {
  assert.match(source, /refusing non-test database/);
  assert.match(source, /QUALITY_E2E_ASSUME_MIGRATION_ROLE/);
  assert.match(source, /SET ROLE hsm_company_migration_owner/);
  assert.match(source, /valid_pass/);
  assert.match(source, /valid_fail/);
  assert.match(source, /quality_verdict_idempotency_conflict/);
  assert.match(source, /quality_verdict_eval_subject_mismatch/);
  assert.match(source, /quality_verdict_eval_dataset_stale/);
  assert.match(source, /quality_verdict_eval_stale/);
  assert.match(source, /quality_verdict_eval_disagreement/);
  assert.match(source, /quality_verdict_eval_not_found/);
  assert.match(source, /principal token is bound to a different company/);
  assert.match(source, /generic_event_cannot_change_quality/);
  assert.match(source, /quality_instrument_revision_mismatch/);
});
