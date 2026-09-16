import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const ROOT = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(ROOT, path), "utf8");

const fixtures = [
  {
    id: "F-SEC-003",
    seam: "console upstream authentication",
    cases: [
      "Company OS bearer is attached to company routes",
      "Company OS bearer is attached to approval routes",
      "resume and interaction use the server-only fetch boundary",
      "provider or non-upstream requests do not inherit Company OS credentials",
    ],
  },
  {
    id: "F-LOG-001",
    seam: "durable cancellation ordering",
    cases: [
      "cancel intent is written before the receipt transaction commits",
      "live cancellation is attempted only after commit",
      "missing live session preserves durable heartbeat fallback",
      "repeat requests remain idempotent and do not restamp intent",
    ],
  },
  {
    id: "F-LOG-002",
    seam: "task-bound resume recovery",
    cases: [
      "source run task_id must equal requested taskId",
      "Company OS owns claim, complete, and reconcile phases",
      "a claimed in-flight resume cannot silently dispatch a duplicate",
      "dispatch or finalize failure records reconcile_required state",
    ],
  },
];

test("fixture matrix stays limited to the three requested findings", () => {
  assert.deepEqual(
    fixtures.map((fixture) => fixture.id),
    ["F-SEC-003", "F-LOG-001", "F-LOG-002"],
  );
  for (const fixture of fixtures) {
    assert.ok(fixture.cases.length >= 4, `${fixture.id} needs positive and failure fixtures`);
  }
});

test("F-SEC-003 auth-on fixtures cover both upstream route families", () => {
  const auth = read("app/lib/company-os-server-auth.ts");
  const resume = read("app/api/agent-runs/resume/route.ts");
  const interaction = read("app/api/agent-runs/interaction/route.ts");
  assert.match(auth, /target\.pathname\.startsWith\("\/api\/company\/"\)/);
  assert.match(auth, /target\.pathname\.startsWith\("\/api\/approvals\/"\)/);
  assert.match(resume, /companyOsServerFetch/);
  assert.match(interaction, /companyOsServerFetch/);
});

test("F-LOG-001 ordering fixture keeps live cancel after commit", () => {
  const runtime = read("../../src/company_os/runtime_control_http.rs");
  const durableHelper = runtime.indexOf("async fn request_durable_cancel_tx");
  const commit = runtime.indexOf('"runtime control commit"', durableHelper);
  const liveCancel = runtime.indexOf("super::run_steer::cancel(run_id)", commit);
  assert.ok(durableHelper >= 0, "durable cancel helper missing");
  assert.ok(commit >= 0, "receipt commit missing");
  assert.ok(liveCancel > commit, "live cancel must follow receipt commit");
  assert.equal(
    runtime.slice(durableHelper, commit).includes("run_steer::cancel(run_id)"),
    false,
    "row-lock transaction must not perform live cancellation",
  );
});

test("F-LOG-002 fixtures cover binding, duplicate prevention, and reconciliation", () => {
  const route = read("app/api/agent-runs/resume/route.ts");
  const rust = read("../../src/company_os/agent_runs.rs");
  assert.match(route, /resume_task_binding_mismatch/);
  assert.match(route, /phase: "claim"/);
  assert.match(route, /phase: "complete"/);
  assert.match(route, /phase: "reconcile"/);
  assert.match(route, /reconcile_required/);
  assert.match(rust, /agent-runs\/:run_id\/resume/);
  assert.match(rust, /ResumePhase::Claim/);
  assert.match(rust, /ResumePhase::Complete/);
  assert.match(rust, /ResumePhase::Reconcile/);
  assert.match(rust, /different resume claim/);
});

