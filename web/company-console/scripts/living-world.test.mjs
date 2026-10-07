import assert from "node:assert/strict";
import { test } from "node:test";

import {
  decisionBody,
  effectLabel,
  parseArgsText,
  parseCallOutcome,
  parseCheckReport,
  parseWorldOverview,
  parseWorldVersion,
  repairRequestText,
  requestedTaskId,
  worldEventLabel,
} from "../app/lib/living-world.ts";

const versionRow = {
  id: "v-1",
  name: "invoice-total",
  version: 2,
  source: "(defn invoice-total [lines] (reduce + 0 (map line-total lines)))",
  examples: [{ args: [[]], expect: 0 }],
  doc: "Sum of line totals.",
  effect: "pure",
  check_report: {
    ok: false,
    effect: "pure",
    issues: [{ code: "regression", message: "invoice-report example 0 would break: expected 5, got 6" }],
    examples: [{ index: 0, ok: true, value: 0, fuel_used: 12 }],
    regressions: [{ definition: "invoice-report", example: { index: 0, ok: false, mismatch: "expected 5, got 6", fuel_used: 30 } }],
    dependents: ["invoice-report"],
    replaces_existing: true,
  },
  checks_passed: false,
  status: "failed_checks",
  intent: "total my invoices",
  repairs_version_id: null,
  proposed_by: "builder",
  proposed_by_kind: "agent",
  proposed_at: "2026-10-08T01:00:00Z",
  decided_by: null,
};

test("a version keeps its check report, including what it would break", () => {
  const version = parseWorldVersion(versionRow);
  assert.ok(version, "the row parses");
  assert.equal(version.status, "failed_checks");
  assert.equal(version.proposedByKind, "agent");
  assert.equal(version.repairsVersionId, undefined);
  assert.equal(version.checkReport.issues[0].code, "regression");
  assert.equal(version.checkReport.regressions[0].definition, "invoice-report");
  assert.equal(version.checkReport.regressions[0].example.mismatch, "expected 5, got 6");
  assert.deepEqual(version.checkReport.dependents, ["invoice-report"]);
  assert.equal(version.checkReport.replacesExisting, true);
});

test("rows with an unknown status or no id are dropped rather than guessed", () => {
  assert.equal(parseWorldVersion({ ...versionRow, status: "withdrawn" }), null);
  assert.equal(parseWorldVersion({ ...versionRow, id: 7 }), null);
  assert.equal(parseCheckReport(null).ok, false, "a missing report is not a passing one");
});

test("the overview lists definitions with their call graph and state size", () => {
  const overview = parseWorldOverview({
    definitions: [
      { name: "line-total", version_id: "v-9", version: 1, params: ["line"], effect: "pure", calls: [], called_by: ["invoice-total"], source: "(defn …)", examples: [] },
      { name: "broken", params: [] },
    ],
    pending_review: 3,
    retired: 1,
    state: { keys: 4, bytes: 120, max_bytes: 8388608 },
  });
  assert.equal(overview.definitions.length, 1, "a definition without a version id is dropped");
  assert.deepEqual(overview.definitions[0].calledBy, ["invoice-total"]);
  assert.equal(overview.pendingReview, 3);
  assert.equal(overview.stateKeys, 4);
});

test("call outcomes surface values, writes, and the failing definitions", () => {
  const ok = parseCallOutcome({
    event_id: "e-1",
    outcome: { ok: true, value: 15, writes: [{ key: "sales/total", value: 15 }, { key: "sales/tmp", value: null }], fuel_used: 40, effect: "writes_state" },
  });
  assert.equal(ok.ok, true);
  assert.equal(ok.value, 15);
  assert.deepEqual(ok.writes, [{ key: "sales/total", deleted: false }, { key: "sales/tmp", deleted: true }]);
  assert.equal(ok.effect, "writes_state");

  const failed = parseCallOutcome({
    event_id: "e-2",
    outcome: { ok: false, error: { kind: "arithmetic", message: "division by zero", stack: ["inner", "outer"] }, writes: [], fuel_used: 3, effect: "pure" },
  });
  assert.equal(failed.ok, false);
  assert.deepEqual(failed.errorStack, ["inner", "outer"]);
  const repair = repairRequestText("outer", failed, [0]);
  assert.match(repair, /division by zero \(arithmetic error\) in inner <- outer/);
  assert.match(repair, /failed_event_id e-2/);
  assert.match(repair, /args \[0\]/);
});

test("arguments are a JSON list or nothing; anything else is refused with a reason", () => {
  assert.deepEqual(parseArgsText(""), { ok: true, args: [] });
  assert.deepEqual(parseArgsText(' [2, "north", {"qty": 1}] '), { ok: true, args: [2, "north", { qty: 1 }] });
  const notList = parseArgsText('{"qty": 1}');
  assert.equal(notList.ok, false);
  assert.match(notList.error, /JSON list/);
  const notJson = parseArgsText("[2,");
  assert.equal(notJson.ok, false);
  assert.match(notJson.error, /must be JSON/);
});

test("people read effects, events and decisions in plain words", () => {
  assert.equal(effectLabel("writes_state"), "Changes saved data");
  assert.equal(effectLabel("pure"), "Computes only");
  assert.equal(worldEventLabel("call_failed"), "ran (failed)");
  assert.equal(worldEventLabel("something_new"), "something_new");
  assert.deepEqual(decisionBody("accept", "  "), { decision: "accept" });
  assert.deepEqual(decisionBody("reject", " not now "), { decision: "reject", note: "not now" });
  assert.equal(requestedTaskId({ task: { id: "t-1" } }), "t-1");
  assert.equal(requestedTaskId({ task: "t-1" }), null);
});
