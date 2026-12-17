// The Agent work page reads four ledger commands through one parser. These
// tests hold what a manager relies on: who holds a task, whether it has gone
// quiet, and that a failed command is reported instead of rendered as "none".
// Run with:
//   node --disable-warning=ExperimentalWarning --experimental-strip-types --import ./scripts/register-tsconfig-paths.mjs --test scripts/agent-work.test.mjs
import test from "node:test";
import assert from "node:assert/strict";

const {
  parseAgentWork,
  groupByHolder,
  paceOf,
  formatMinutes,
  formatAgo,
  filterHeld,
  matchesQuery,
  rulerPosition,
  layoutRuler,
  RULER_MAX_MINUTES,
} = await import("../app/lib/agent-work.ts");

const claim = (id, assignee, ageMinutes) => {
  const assessment = {
    updated_at: "2026-11-30T10:00:00Z",
    updated_age_minutes: ageMinutes,
    stale_threshold_minutes: 120,
    abandoned_threshold_minutes: 480,
    classification: "no_mail_snapshot",
    recommended_action: "inspect_mail",
    evidence_sources: ["issue_metadata"],
  };
  if (assignee) assessment.assignee = assignee;
  return {
    issue: {
      id,
      title: `Task ${id}`,
      status: "in_progress",
      priority: 1,
      dependency_count: 2,
      dependent_count: 3,
      labels: ["x"],
    },
    assessment,
  };
};

const ok = (data) => ({ ok: true, command: "br", duration_ms: 1, data });

const payload = (overrides = {}) => ({
  commands: {
    coordination: ok({
      generated_at: "2026-12-01T12:00:00Z",
      summary: { workspace: { open: 5, ready: 2, blocked: 1, in_progress: 3, closed: 9 } },
      claims: [
        claim("a-1", "codex", 30),
        claim("a-2", "codex", 500),
        claim("a-3", null, 130),
        claim("a-4", "claude", 10),
      ],
    }),
    ready: ok([
      { id: "r-1", title: "Ready one", priority: 0, assignee: "codex" },
      { id: "r-2", title: "Ready two" },
    ]),
    blocked: ok({
      issues: [{ id: "b-1", title: "Blocked", blocked_by: ["a-1", "a-2"], blocked_by_count: 2 }],
      total: 7,
    }),
    recentlyClosed: ok({
      issues: [
        { id: "c-1", title: "Closed", closed_at: "2026-11-30T01:00:00Z", close_reason: "done" },
      ],
      total: 1,
    }),
    ...overrides,
  },
});

test("a held task carries its holder, its dependency counts and the ledger's own assessment", () => {
  const [task] = parseAgentWork(payload()).held;
  assert.equal(task.holder, "codex", "holder comes from the assessment's assignee");
  assert.equal(task.dependsOn, 2, "dependency_count is what this task waits on");
  assert.equal(task.blocks, 3, "dependent_count is what waits on this task");
  assert.equal(
    task.classification,
    "no_mail_snapshot",
    "the ledger's classification is passed through unchanged",
  );
  assert.equal(task.recommendedAction, "inspect_mail");
});

test("pace follows the ledger's thresholds, with each boundary on the later side", () => {
  assert.equal(paceOf(119, 120, 480), "moving");
  assert.equal(paceOf(120, 120, 480), "quiet", "reaching the quiet threshold counts as quiet");
  assert.equal(paceOf(479, 120, 480), "quiet");
  assert.equal(
    paceOf(480, 120, 480),
    "stalled",
    "reaching the stalled threshold counts as stalled",
  );
  assert.equal(paceOf(undefined, 120, 480), "unknown", "no recorded age must not read as moving");
  assert.equal(
    paceOf(10, undefined, undefined),
    "unknown",
    "no thresholds must not read as moving",
  );
});

test("groups put the busiest holder first, unassigned work last, and stalled tasks at the top of a group", () => {
  const groups = groupByHolder(parseAgentWork(payload()).held);
  assert.deepEqual(
    groups.map((group) => group.holder),
    ["codex", "claude", null],
  );
  assert.deepEqual(
    groups[0].tasks.map((task) => task.id),
    ["a-2", "a-1"],
    "the stalled task leads its group",
  );
  assert.equal(groups[0].stalled, 1);
  assert.equal(groups[2].quiet, 1, "unassigned work still reports its pace");
});

test("ready, blocked and closed lists accept both a bare array and an { issues, total } envelope", () => {
  const snapshot = parseAgentWork(payload());
  assert.equal(snapshot.ready.length, 2);
  assert.equal(snapshot.readyTotal, 2, "a bare array's total is its length");
  assert.equal(snapshot.ready[1].assignee, null, "an unclaimed ready task has no assignee");
  assert.equal(
    snapshot.blockedTotal,
    7,
    "an envelope's total is kept so the page can say the list is shortened",
  );
  assert.deepEqual(snapshot.blocked[0].blockedBy, ["a-1", "a-2"]);
  assert.equal(snapshot.closed[0].closeReason, "done");
});

test("a failed ledger command is reported as a problem and the other sections still load", () => {
  const snapshot = parseAgentWork(
    payload({ blocked: { ok: false, command: "br", duration_ms: 1, error: "database is locked" } }),
  );
  assert.deepEqual(snapshot.problems, [{ source: "Blocked work", message: "database is locked" }]);
  assert.equal(snapshot.blocked.length, 0);
  assert.equal(snapshot.held.length, 4, "held work is unaffected by the blocked command failing");
});

test("search needs every word and reads id, title, holder and labels; the pace filter narrows it", () => {
  const held = parseAgentWork(payload()).held;
  assert.deepEqual(
    filterHeld(held, "codex", "all").map((task) => task.id),
    ["a-1", "a-2"],
  );
  assert.deepEqual(
    filterHeld(held, "CODEX a-2", "all").map((task) => task.id),
    ["a-2"],
    "words are case-insensitive and all required",
  );
  assert.deepEqual(
    filterHeld(held, "unassigned", "all").map((task) => task.id),
    ["a-3"],
    "a task nobody holds is found by 'unassigned'",
  );
  assert.deepEqual(
    filterHeld(held, "", "stalled").map((task) => task.id),
    ["a-2"],
  );
  assert.deepEqual(filterHeld(held, "claude", "stalled"), [], "query and pace must both match");
  assert.equal(matchesQuery(["r-1", "Ready one", null], "ready ONE"), true);
  assert.equal(matchesQuery(["r-1", "Ready one", null], "blocked"), false);
});

test("the ruler is a log scale clamped to its ends and never puts a newer task right of an older one", () => {
  assert.equal(rulerPosition(1), 0, "anything under ten minutes sits at the left end");
  assert.equal(
    rulerPosition(RULER_MAX_MINUTES * 4),
    1,
    "anything past the scale sits at the right end",
  );
  const hour = rulerPosition(60);
  const day = rulerPosition(60 * 24);
  const month = rulerPosition(60 * 24 * 30);
  assert.ok(hour < day && day < month, "positions grow with age");
  assert.ok(
    day - hour > 0.2 && month - day > 0.2,
    "an hour, a day and a month are all clearly apart",
  );
});

test("ruler marks that land in the same column stack instead of overlapping", () => {
  const held = parseAgentWork(
    payload({
      coordination: ok({
        claims: [
          claim("s-1", "codex", 6000),
          claim("s-2", "codex", 6001),
          claim("s-3", "claude", 6002),
          claim("s-4", "claude", 30),
        ],
      }),
    }),
  ).held;
  const marks = layoutRuler(held);
  const column = marks.filter((mark) => mark.task.id.startsWith("s-") && mark.task.id !== "s-4");
  assert.deepEqual(
    column.map((mark) => mark.level),
    [0, 1, 2],
    "three tasks of the same age stack three high",
  );
  assert.equal(new Set(column.map((mark) => mark.position)).size, 1, "and share one column");
  assert.ok(
    marks[0].task.id === "s-4" && marks[0].level === 0,
    "the fresh task stands alone at the left",
  );
});

test("a recorded time reads as how long ago it was", () => {
  const now = Date.parse("2026-12-01T12:00:00Z");
  assert.equal(formatAgo("2026-12-01T11:59:40Z", now), "just now");
  assert.equal(formatAgo("2026-12-01T09:00:00Z", now), "3 h ago");
  assert.equal(formatAgo("2026-11-25T12:00:00Z", now), "6 d ago");
  assert.equal(formatAgo(undefined, now), "time not recorded");
});

test("durations switch unit at an hour and at two days", () => {
  assert.equal(formatMinutes(59), "59 min");
  assert.equal(formatMinutes(60), "1 h");
  assert.equal(formatMinutes(60 * 47), "47 h");
  assert.equal(formatMinutes(60 * 48), "2 d");
  assert.equal(formatMinutes(undefined), "unknown");
});
