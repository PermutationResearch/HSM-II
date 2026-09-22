import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const migration = readFileSync(
  new URL("../migrations/20260920010000__governed_execution_admissions.sql", import.meta.url),
  "utf8",
);
const admission = readFileSync(
  new URL("../src/company_os/governed_execution_admission.rs", import.meta.url),
  "utf8",
);
const worker = readFileSync(new URL("../src/company_os/http_worker.rs", import.meta.url), "utf8");
const story = readFileSync(new URL("../src/company_os/run_story.rs", import.meta.url), "utf8");

test("governed execution receipt is tenant-scoped, append-only, and shape checked", () => {
  assert.match(migration, /CREATE TABLE public\.company_governed_execution_admissions/);
  assert.match(migration, /FOREIGN KEY \(company_id, task_id, run_id\)/);
  assert.match(migration, /REFERENCES public\.agent_runs_stored\(company_id, task_id, id\)/);
  assert.match(migration, /ENABLE ROW LEVEL SECURITY/);
  assert.match(migration, /FORCE ROW LEVEL SECURITY/);
  assert.match(migration, /BEFORE UPDATE OR DELETE/);
  for (const domain of [
    "tenant",
    "work_state",
    "accountability",
    "human_gate",
    "budget",
    "provenance",
    "memory",
    "enterprise_context",
    "economics",
  ]) {
    assert.match(migration, new RegExp(`evidence->'${domain}'`), `${domain} must be required`);
    assert.match(admission, new RegExp(`"${domain}"`), `${domain} must be recorded`);
  }
});

test("native worker records admission after authority bindings and before execution start", () => {
  const freshAdmission = worker
    .split("let inserted: Option<Uuid>")[1]
    ?.split("Ok(NativeWorkerDispatchAdmission::Started")[0];
  assert.ok(freshAdmission, "fresh native admission slice must remain identifiable");

  const runInsert = freshAdmission.indexOf("NATIVE_WORKER_START_INSERT_SQL");
  const guardrails = freshAdmission.indexOf("resolve_and_seal_existing_run_tx");
  const subagentBinding = freshAdmission.indexOf("bind_subagent_run_tx");
  const governedReceipt = freshAdmission.indexOf("record_native_worker_tx");
  const executionStart = freshAdmission.indexOf('"execution_start"');
  assert.ok(runInsert >= 0);
  assert.ok(guardrails > runInsert);
  assert.ok(subagentBinding > guardrails);
  assert.ok(governedReceipt > subagentBinding);
  assert.ok(executionStart > governedReceipt);
});

test("run story exposes the cross-domain admission receipt", () => {
  assert.match(story, /company_governed_execution_admissions admission/);
  assert.match(story, /"governed_execution_admission":row\.governed_execution_admission/);
});

test("memory evidence binds exact emitted IDs or an explicit omission", () => {
  assert.match(worker, /memory_evidence: candidate_envelope\.memory_evidence\.as_ref\(\)/);
  assert.match(admission, /"injection_evidence": evidence/);
  assert.match(admission, /"omission_reason": "legacy_envelope"/);
});
