import test from "node:test";
import assert from "node:assert/strict";

import { auditTransfer, descendantsOf, extractPlanItems } from "./lib/plan-transfer.mjs";

const PLAN = "docs/plans/example.md";

const HEADING_PLAN = `# Example plan

## Upload and parse
Body.

## Search
### Ranking
\`\`\`md
## Not an item (inside a fence)
\`\`\`

## Risks
`;

const PATTERN_PLAN = `# Gaps
| G1 settle | ... |
| G10 tools | ... |
G3b is pending evidence. G1 again. The BIG4 rollout is not an item.
`;

function bead(id, title, description = "", extra = {}) {
  return { id, title, description, status: "open", ...extra };
}

test("heading extraction skips fenced code and honours --exclude", () => {
  const items = extractPlanItems(HEADING_PLAN, { exclude: "^risks$" });
  assert.deepEqual(
    items.map((item) => item.id),
    ["upload-and-parse", "search", "ranking"],
    "fenced heading and excluded Risks must not be items",
  );
});

test("a repeated heading becomes one item per section", () => {
  const plan = "## Phase 1\n### Tests\n## Phase 2\n### Tests\n";
  const items = extractPlanItems(plan);
  assert.deepEqual(
    items.map((item) => item.id),
    ["phase-1", "tests", "phase-2", "tests-1"],
    "the second Tests section must need its own anchor, as GitHub numbers it",
  );
});

test("pattern extraction matches whole tokens only", () => {
  const items = extractPlanItems(PATTERN_PLAN, { itemPattern: "G\\d+[a-z]?" });
  assert.deepEqual(items.map((item) => item.id), ["G1", "G10", "G3b"]);
});

test("a fully anchored plan passes", () => {
  const items = extractPlanItems(HEADING_PLAN, { exclude: "^risks$" });
  const beads = [
    bead("b.1", "Upload", `Plan: ${PLAN}#upload-and-parse`),
    bead("b.2", "Search", `Plan: ${PLAN}#search\nPlan: ${PLAN}#ranking`),
  ];
  const report = auditTransfer({ items, beads, planPath: PLAN });
  assert.equal(report.passed, true, JSON.stringify(report, null, 2));
  assert.deepEqual(report.matched.map((m) => m.item), ["upload-and-parse", "search", "ranking"]);
});

test("a plan item with no Bead fails the forward check", () => {
  const items = extractPlanItems(HEADING_PLAN, { exclude: "^risks$" });
  const beads = [bead("b.1", "Upload", `Plan: ${PLAN}#upload-and-parse\nPlan: ${PLAN}#search`)];
  const report = auditTransfer({ items, beads, planPath: PLAN });
  assert.equal(report.passed, false);
  assert.deepEqual(report.uncovered_items.map((u) => u.item), ["ranking"]);
});

test("a Bead that cites only the plan path fails the backward check", () => {
  const items = extractPlanItems(HEADING_PLAN, { exclude: "^risks$|^ranking$|^search$" });
  const beads = [
    bead("b.1", "Upload", `Plan: ${PLAN}#upload-and-parse`),
    bead("b.2", "Admin dashboard", `Plan: ${PLAN}.`),
  ];
  const report = auditTransfer({ items, beads, planPath: PLAN });
  assert.equal(report.passed, false);
  assert.deepEqual(report.unanchored_beads.map((u) => u.bead), ["b.2"]);
});

test("Plan-addition marks a deliberate extra Bead without failing", () => {
  const items = extractPlanItems(HEADING_PLAN, { exclude: "^risks$|^ranking$|^search$" });
  const beads = [
    bead("b.1", "Upload", `Plan: ${PLAN}#upload-and-parse`),
    bead("b.2", "Free disk", "Plan-addition: precondition found during review"),
  ];
  const report = auditTransfer({ items, beads, planPath: PLAN });
  assert.equal(report.passed, true, JSON.stringify(report, null, 2));
  assert.deepEqual(report.additions.map((a) => a.bead), ["b.2"]);
});

test("an anchor to a section the plan no longer has is dangling", () => {
  const items = extractPlanItems(HEADING_PLAN, { exclude: "^risks$|^ranking$|^search$" });
  const beads = [bead("b.1", "Upload", `Plan: ${PLAN}#upload-and-parse\nPlan: ${PLAN}#old-section`)];
  const report = auditTransfer({ items, beads, planPath: PLAN });
  assert.equal(report.passed, false);
  assert.deepEqual(report.dangling_anchors, [{ bead: "b.1", anchor: "old-section" }]);
});

test("with an item pattern, the id in a Bead title covers the item", () => {
  const items = extractPlanItems(PATTERN_PLAN, { itemPattern: "G\\d+[a-z]?" });
  const beads = [
    bead("b.1", "G1 settle-on-drop"),
    bead("b.2", "G10 one edit primitive", "Mentions G3b in the body only."),
  ];
  const report = auditTransfer({ items, beads, planPath: PLAN, itemPattern: "G\\d+[a-z]?" });
  assert.deepEqual(report.uncovered_items.map((u) => u.item), ["G3b"], "body mentions must not count as coverage");
  assert.deepEqual(report.matched.find((m) => m.item === "G1").beads, ["b.1"], "G10 title must not cover G1");
});

test("descendantsOf walks parent-child dependents and drops tombstones", () => {
  const child = (id) => ({ id, dependency_type: "parent-child" });
  const issues = new Map([
    ["e", { id: "e", status: "open", dependents: [child("e.1"), child("e.2"), child("e.3"), { id: "x", dependency_type: "blocks" }] }],
    ["e.1", { id: "e.1", status: "open", dependents: [] }],
    ["e.2", { id: "e.2", status: "closed", dependents: [child("e.2.1")] }],
    ["e.2.1", { id: "e.2.1", status: "open" }],
    ["e.3", { id: "e.3", status: "tombstone" }],
    ["x", { id: "x", status: "open" }],
  ]);
  assert.deepEqual(
    descendantsOf("e", (id) => issues.get(id)).map((r) => r.id),
    ["e.1", "e.2", "e.2.1"],
    "blocks edges are not children; grandchildren and closed children are",
  );
});
