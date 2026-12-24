import assert from "node:assert/strict";
import test from "node:test";
import { buildToday, openRead, render } from "./company-os-today.mjs";

const ready = { ok: true, message: "http://127.0.0.1:3050/workspace/start" };
const noBeads = { p0: [], p1Bugs: [], blocked: 0, ready: [] };

test("needs-you rows keep the company's ranking; P0 Beads and P1 bugs form the backlog, each row with its next command", () => {
  const today = buildToday({
    health: ready,
    company: {
      // Already ranked by `company-os today`; a later row must not move up.
      needs: [
        {
          kind: "approve",
          id: "a-live",
          text: "send invoice email (high risk)",
          next: "company-os approval show a-live",
          age: "2h",
        },
        {
          kind: "failed",
          id: "run-1",
          text: "Reconcile invoices",
          next: "company-os why run-1",
          age: "5m",
        },
        {
          kind: "task",
          id: "task-1",
          text: "#12 Confirm supplier",
          next: "company-os task show task-1",
          age: "2d",
        },
      ],
      running: [
        {
          kind: "running",
          id: "run-2",
          text: "Draft owner report",
          next: "company-os run events run-2 --follow",
          age: "12m",
        },
      ],
    },
    beads: {
      p0: [
        { id: "hsm-b3he", title: "CI billing", issue_type: "bug" },
        { id: "hsm-th1", title: "Runtime epic", issue_type: "epic" },
      ],
      p1Bugs: [{ id: "hsm-z43i", title: "Approvals doc drift", issue_type: "bug" }],
      blocked: 4,
      ready: [{ id: "hsm-r1", title: "Ready work", priority: 1 }],
    },
  });
  assert.equal(today.schema, "company_os.tern_today.v1");
  assert.deepEqual(
    today.needs.map((row) => [row.kind, row.next]),
    [
      ["approve", "company-os approval show a-live"],
      ["failed", "company-os why run-1"],
      ["task", "company-os task show task-1"],
    ],
    "the backlog stays out of the list the status line counts",
  );
  assert.deepEqual(
    today.backlog.map((row) => [row.kind, row.next]),
    [
      ["P0", "br show hsm-b3he"],
      ["P1 bug", "br show hsm-z43i"],
    ],
    "P0 epics are left out",
  );
  assert.equal(today.company, "ready");
  assert.equal(today.needs[0].age, "2h");
  assert.deepEqual(today.needs[0].open, {
    tool: "company-os",
    args: ["approval", "show", "a-live"],
  });
  assert.deepEqual(today.backlog[0].open, { tool: "br", args: ["show", "hsm-b3he"] });
  assert.deepEqual(
    today.running.map((row) => row.open.args),
    [["run", "events", "run-2", "--follow"]],
  );
  assert.deepEqual(
    today.next_up.map((row) => [row.kind, row.text, row.next]),
    [["P1", "hsm-r1 Ready work", "br show hsm-r1"]],
  );
  assert.equal(today.blocked, 4);
});

test("a down stack and a logged-out CLI come first and say how to fix them", () => {
  const down = buildToday({
    health: { ok: false, message: "The workspace is not ready" },
    company: {},
    beads: noBeads,
  });
  assert.deepEqual(
    down.needs.map((row) => [row.kind, row.text, row.next]),
    [["down", "The workspace is not ready", "company-os up"]],
  );
  assert.deepEqual(down.needs[0].open, { tool: "company-os", args: ["up"] });
  assert.equal(down.health.ok, false);
  assert.equal(down.company, "down");

  const loggedOut = buildToday({
    health: ready,
    company: { loggedOut: true },
    beads: { ...noBeads, p0: [{ id: "hsm-1", title: "Urgent" }] },
  });
  assert.deepEqual(
    loggedOut.needs.map((row) => row.next),
    ["company-os login"],
  );
  assert.deepEqual(
    loggedOut.backlog.map((row) => row.next),
    ["br show hsm-1"],
  );
  assert.equal(loggedOut.company, "logged_out");

  const failing = buildToday({ health: ready, company: { error: "HTTP 500" }, beads: noBeads });
  assert.deepEqual(
    failing.needs.map((row) => [row.kind, row.next]),
    [["error", "company-os doctor"]],
  );
  assert.match(failing.needs[0].text, /HTTP 500/);
  assert.equal(failing.company, "error");
});

test("only the product's read commands can be opened from a company row", () => {
  assert.deepEqual(openRead("company-os approval show ap-1"), {
    tool: "company-os",
    args: ["approval", "show", "ap-1"],
  });
  assert.deepEqual(openRead("company-os why 0f3a9c1e-7b2d-4e55"), {
    tool: "company-os",
    args: ["why", "0f3a9c1e-7b2d-4e55"],
  });
  assert.deepEqual(openRead("company-os run events run-2 --follow")?.args, [
    "run",
    "events",
    "run-2",
    "--follow",
  ]);
  for (const refused of [
    "company-os approval approve ap-1 --confirm",
    "company-os approval show ap-1 --confirm",
    "company-os approval show --confirm",
    "company-os up",
    "company-os task show t-1; rm -rf ~",
    "company-os task show $(id)",
    "rm -rf ap-1",
    "company-os approval show",
    "",
    undefined,
  ]) {
    assert.equal(openRead(refused), undefined, `refuses ${JSON.stringify(refused)}`);
  }

  const today = buildToday({
    health: ready,
    company: {
      needs: [
        {
          kind: "approve",
          id: "x",
          text: "Decide\nsecond line",
          next: "company-os approval approve x --confirm",
          age: "1m",
        },
      ],
    },
    beads: { ...noBeads, p0: [{ id: "bad id; rm", title: "Odd id" }] },
  });
  assert.equal(
    today.needs[0].open,
    undefined,
    "a row naming a decision carries no command to open",
  );
  assert.equal(today.needs[0].text, "Decide", "one line per row");
  assert.equal(
    today.backlog[0].open,
    undefined,
    "a Beads id outside the id alphabet is never opened",
  );
});

test("a Beads failure is reported without hiding the company rows", () => {
  const today = buildToday({
    health: ready,
    company: {
      needs: [
        { kind: "task", id: "t-1", text: "#3 Review", next: "company-os task show t-1", age: "1h" },
      ],
      running: [],
    },
    beads: { error: "br: no workspace here" },
  });
  assert.equal(today.needs.length, 1);
  assert.equal(today.blocked, null);
  assert.equal(today.beads_error, "br: no workspace here");
  assert.deepEqual(today.next_up, []);
  assert.match(render(today, 120), /Beads: br: no workspace here/);
});

test("the table names the state, the count and every row's command", () => {
  const clear = render(
    buildToday({ health: ready, company: { needs: [], running: [] }, beads: noBeads }),
    120,
  );
  assert.match(
    clear,
    /^Company OS · ready · http:\/\/127\.0\.0\.1:3050\/workspace\/start\n\nNeeds you: nothing\.\n\nAgents running: none\.\n\nNext up · 0 blocked → br blocked$/,
  );

  const down = render(
    buildToday({ health: { ok: false, message: "" }, company: {}, beads: noBeads }),
    120,
  );
  assert.match(
    down,
    /^Company OS · not ready\n\nNeeds you \(1\)\n {2}down {5}Company OS is not ready .*→ company-os up\n\nNext up/,
    "no agents line when the company was not read",
  );

  const backlog = render(
    buildToday({
      health: ready,
      company: { needs: [], running: [] },
      beads: { ...noBeads, p0: [{ id: "hsm-1", title: "Urgent" }] },
    }),
    120,
  );
  assert.match(
    backlog,
    /Needs you: nothing\.\n\nAgents running: none\.\n\nUrgent backlog \(1\)\n {2}P0 {7}hsm-1 Urgent .*→ br show hsm-1\n\nNext up/,
  );
});
