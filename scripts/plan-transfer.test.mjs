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

test("a heading whose slug collides with an earlier suffix gets its own id", () => {
  const items = extractPlanItems("## Tests\n## Tests\n## Tests 1\n");
  assert.deepEqual(
    items.map((item) => [item.id, item.line]),
    [
      ["tests", 1],
      ["tests-1", 2],
      ["tests-1-1", 3],
    ],
    "GitHub numbers the third heading tests-1-1; it must not overwrite the second section",
  );
});

test("a heading outside the selected levels still claims its GitHub id", () => {
  const items = extractPlanItems("# Tests\n## Tests\n");
  assert.deepEqual(
    items.map((item) => item.id),
    ["tests-1"],
    "GitHub numbers headings across all levels, so the H2 after an H1 Tests is tests-1",
  );
});

test("a longer fence is not closed by a shorter fence line inside it", () => {
  const plan = "## Before\n````md\n```\n## Inside the example\n```\n````\n## After\n";
  const items = extractPlanItems(plan);
  assert.deepEqual(
    items.map((item) => item.id),
    ["before", "after"],
    "a ``` line inside a ```` fence is example text, so the heading inside stays code",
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

test("an anchor inside brackets or quotes stops at the closing delimiter", () => {
  const items = extractPlanItems("## Tests\n## Tests\n## Docs\n## Ship\n");
  const report = auditTransfer({
    items,
    planPath: PLAN,
    beads: [
      bead("b-1", "First tests", `[Plan: ${PLAN}#tests]`),
      bead("b-2", "Second tests", `See [Plan: ${PLAN}#tests-1].`),
      bead("b-3", "Docs", `"Plan: ${PLAN}#docs"`),
      bead("b-4", "Ship", `'Plan: ${PLAN}#ship'`),
    ],
  });
  assert.deepEqual(report.dangling_anchors, [], "closing ], \" and ' are not part of the anchor");
  assert.equal(report.passed, true, JSON.stringify(report, null, 2));
});
