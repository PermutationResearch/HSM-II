import assert from "node:assert/strict";
import test from "node:test";
import { buildToday } from "./company-os-today.mjs";

const now = 2_000_000_000;
const iso = (seconds) => new Date(seconds * 1000).toISOString();

test("needs-you rows rank blockers, approvals, failures, tasks, then Beads, each with its next command", () => {
  const today = buildToday(
    {
      health: { ok: true, message: "http://127.0.0.1:3050/workspace/start" },
      company: {
        approvals: [
          { id: "a-live", policy_reason: "send invoice email", risk_level: "high", created_at: iso(now - 7200), expires_at: iso(now + 600) },
          { id: "a-expired", action_type: "pay_vendor", risk_level: "high", created_at: iso(now - 9000), expires_at: iso(now - 60) },
        ],
        failedRuns: [{ id: "run-1", summary: "Reconcile invoices", finished_at: iso(now - 300) }],
        waitingTasks: [{ id: "task-1", display_number: 12, title: "Confirm supplier", created_at: iso(now - 86400 * 2) }],
        runningRuns: [],
      },
      beads: { p0: [{ id: "hsm-b3he", title: "CI billing", issue_type: "bug" }, { id: "hsm-th1", title: "Runtime epic", issue_type: "epic" }], p1Bugs: [], blocked: 4, ready: [] },
    },
    now,
  );
  assert.deepEqual(
    today.needs.map((row) => [row.kind, row.next]),
    [
      ["approve", "companyos approval show a-live"],
      ["failed", "companyos why run-1"],
      ["task", "companyos task show task-1"],
      ["P0", "br show hsm-b3he"],
    ],
    "expired approvals and P0 epics are left out; order follows urgency",
  );
  assert.equal(today.needs[0].age, "2h");
  assert.equal(today.blocked, 4);
});

test("a down host and a logged-out CLI come first and say how to fix them", () => {
  const today = buildToday(
    { health: { ok: false, message: "API host not answering" }, company: { loggedOut: true }, beads: { p0: [], p1Bugs: [], blocked: 0, ready: [] } },
    now,
  );
  assert.deepEqual(today.needs.map((row) => row.next), ["companyos up", "companyos login"]);
});
