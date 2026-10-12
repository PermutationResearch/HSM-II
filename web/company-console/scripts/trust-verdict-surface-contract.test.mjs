import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..", "..", "..");
const read = (path) => readFileSync(resolve(ROOT, path), "utf8");

test("the published trust contract preserves two independent verdict axes", () => {
  const schema = JSON.parse(read("schemas/company_os_trust_verdict.v1.json"));
  const qualitySchema = JSON.parse(read("schemas/company_os_outcome_quality_verdict.v1.json"));
  assert.equal(schema.properties.schema.const, "hsm.company_os.trust_verdict.v1");
  assert.deepEqual(schema.$defs.executionAxis.properties.state.enum, ["pass", "fail", "unknown"]);
  assert.deepEqual(schema.$defs.qualityAxis.properties.state.enum, ["pass", "fail", "needs_review", "not_evaluated"]);
  assert.deepEqual(schema.required, ["schema", "execution_integrity", "outcome_quality", "recommendation"]);
  assert.equal(qualitySchema.properties.schema.const, "hsm.company_os.outcome_quality_verdict.v1");
  assert.deepEqual(qualitySchema.properties.state.enum, ["pass", "fail", "needs_review"]);
  assert.ok(qualitySchema.required.includes("instrument"));
  assert.ok(qualitySchema.required.includes("expires_at"));
  assert.ok(qualitySchema.required.includes("evidence_refs"));
});

test("the run story projects receipt-backed integrity and independently versioned quality", () => {
  const source = read("src/company_os/run_story.rs");
  assert.match(source, /terminal_run_receipts/);
  assert.match(source, /dispatch_generation/);
  assert.match(source, /terminal_fingerprint/);
  assert.match(source, /outcome_quality_verdict/);
  assert.match(source, /dataset_content_hash/);
  assert.match(source, /scorer_version/);
  assert.match(source, /instrument_verified/);
  assert.match(source, /freshness_verified/);
  assert.match(source, /FROM company_eval_runs eval/);
  assert.match(source, /FROM company_run_quality_verdicts quality/);
  assert.match(source, /hsm\.company_os\.trust_verdict\.v1/);
  assert.match(source, /quality_evidence_missing/);
  assert.match(source, /terminal_receipt_missing/);
  assert.match(source, /covers_all_twelve_axis_combinations_without_aggregate_green/);
  assert.match(source, /only pass\/pass may carry the positive recommendation/);
});

test("quality verdicts have one governed producer and cannot come from generic run events", () => {
  const producer = read("src/company_os/outcome_quality.rs");
  const migration = read("migrations/20260906010000__company_run_quality_verdicts.sql");
  assert.match(producer, /quality-verdicts/);
  assert.match(producer, /SCOPE_POLICY/);
  assert.match(producer, /quality_verdict_eval_subject_mismatch/);
  assert.match(producer, /company_eval_dataset_content_hash/);
  assert.match(producer, /record_governed_receipt_tx/);
  assert.match(migration, /company_run_quality_verdicts is append-only/);
  assert.match(migration, /REFERENCES public\.agent_runs_stored\(company_id, id\)/);
  assert.match(migration, /summary #>> '\{subject,run_id\}'/);
  assert.match(migration, /quality verdict state contradicts the eval result/);
  assert.match(migration, /jsonb_object_keys\(evidence\)/);
  assert.match(migration, /jsonb_array_elements\(NEW\.evidence_refs\) AS item\(value\)/);
  assert.match(migration, /unknown fields/);
  assert.match(migration, /\^sha256:\[0-9a-f\]\{64\}\$/);
  assert.match(migration, /GRANT SELECT ON public\.company_run_quality_verdicts, public\.company_eval_runs/);
  assert.match(migration, /public\.company_eval_packs/);
  assert.match(migration, /public\.task_events/);
  assert.doesNotMatch(producer, /INSERT INTO run_execution_events/);
});

test("the run story UI never presents lifecycle success as the quality verdict", () => {
  const component = read("web/company-console/app/components/console/VerifiedRunTimeline.tsx");
  const client = read("web/company-console/app/lib/run-story.ts");
  assert.match(client, /RunTrustVerdict/);
  assert.match(client, /execution_integrity/);
  assert.match(client, /outcome_quality/);
  assert.match(component, /Two-part trust verdict/);
  assert.match(component, /Execution integrity/);
  assert.match(component, /Outcome quality/);
  assert.match(component, /A truthful settlement and a good result are different claims/);
  assert.match(component, /data-testid="run-trust-verdict"/);
  assert.doesNotMatch(component, /if \(outcome === "succeeded"\) return "default"/);
});

test("the quality workspace labels meta-harness scores as evidence kept outside Company OS", () => {
  // The verdict is parsed in the browser from meta_harness.py output, and
  // scripts/meta-harness/persist.py writes Supabase, not company_eval_runs.
  const qualityPage = read("web/company-console/app/workspace/quality/page.tsx");
  const evalRoute = read("web/company-console/app/api/eval-run/route.ts");
  assert.match(qualityPage, /stored outside Company OS/, "the verdict panel must say where the score lives");
  assert.match(qualityPage, /not a governed Company OS quality verdict/, "the verdict panel must not read as a governed verdict");
  assert.match(evalRoute, /scores are stored outside Company OS/, "the eval stream must announce where scores go");
});

test("quality and native desktop surfaces preserve the two-axis distinction", () => {
  const qualityPage = read("web/company-console/app/workspace/quality/page.tsx");
  const nativeContract = read("external/company-os-desktop/crates/company-os-viewport/src/workflow_story.rs");
  const nativeProjection = read("external/company-os-desktop/crates/engine/src/company_workflow_story.rs");
  const nativeUi = read("external/company-os-desktop/crates/ui/src/workflow_story.rs");
  assert.match(qualityPage, /Evaluation quality verdict/);
  assert.match(qualityPage, /outcome-quality evidence only/);
  assert.match(qualityPage, /separate execution-integrity verdict/);
  assert.match(nativeContract, /WorkflowTrustVerdictProjection/);
  assert.match(nativeContract, /execution_integrity/);
  assert.match(nativeContract, /outcome_quality/);
  assert.match(nativeProjection, /project_trust/);
  assert.match(nativeProjection, /not_evaluated/);
  // Native copy is "Latest received checks". Assert each visible card is
  // bound to its independent axis rather than freezing an older heading.
  assert.match(nativeUi, /id\("workflow-two-part-trust-verdict"\)/);
  assert.match(nativeUi, /trust_axis_card\(\s*"Execution checks",\s*&story\.trust\.execution_integrity/);
  assert.match(nativeUi, /trust_axis_card\(\s*"Result quality",\s*&story\.trust\.outcome_quality/);
});
