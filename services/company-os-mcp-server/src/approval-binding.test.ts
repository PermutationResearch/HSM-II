import assert from "node:assert/strict";
import test from "node:test";

import { approvalBindingProblem } from "./client.js";

const now = Date.parse("2026-09-15T12:00:00Z");
const good = { status: "approved", requested_by: "agent:planner", decided_by: "owner", consumed_at: null, expires_at: "2026-09-16T00:00:00Z" };

test("an approved, human-decided, unconsumed, unexpired approval authorizes", () => {
  assert.equal(approvalBindingProblem(good, now), null);
  assert.equal(approvalBindingProblem({ ...good, expires_at: null }, now), null);
});

test("anything short of a distinct human decision is refused", () => {
  assert.match(approvalBindingProblem(undefined, now) ?? "", /not found/);
  assert.match(approvalBindingProblem({ ...good, status: "pending" }, now) ?? "", /pending/);
  assert.match(approvalBindingProblem({ ...good, decided_by: "" }, now) ?? "", /no deciding principal/);
  assert.match(approvalBindingProblem({ ...good, decided_by: "agent:planner" }, now) ?? "", /own requester/);
  assert.match(approvalBindingProblem({ ...good, consumed_at: "2026-09-15T11:00:00Z" }, now) ?? "", /consumed/);
  assert.match(approvalBindingProblem({ ...good, expires_at: "2026-09-15T11:59:59Z" }, now) ?? "", /expired/);
});

test("a model-settable confirm flag is not an input to the binding", () => {
  assert.match(approvalBindingProblem({ ...good, status: "pending", confirm: true }, now) ?? "", /pending/);
});
