// Runs the built program against a made-up Company OS. Build first:
//   blood build -o desk && node --test cli.test.mjs
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";

const BIN = process.env.DESK_BIN ?? resolve(import.meta.dirname, "desk");

const TODAY = {
  health: { ok: true, message: "ready" },
  needs: [
    {
      text: "Approve the invoice",
      age: "3h",
      next: "company-os approvals",
      open: { tool: "company-os", args: ["approvals"] },
    },
  ],
  backlog: [],
  running: [],
  blocked: 4,
  next_up: [
    { text: "t-1 Do it", next: "br show t-1", open: { tool: "br", args: ["show", "t-1"] } },
  ],
};
const HEAT = {
  days: 60,
  totals: { files: 1200, lines: 1234567, testLines: 123456, edits: 9 },
  hottest: [{ path: "src/a.rs", lines: 100, edits: 5 }],
  areas: [{ name: "src", edits: 9 }],
};
const soon = (h) => new Date(Date.now() + h * 3_600_000).toISOString();
const COMPANY = {
  mcp: {
    payload: {
      checks: [{ id: "cli_grant", ok: true }],
      company_name: "Example",
      connectors: { enabled: 2 },
    },
  },
  approvals: {
    payload: {
      approvals: [
        {
          id: "a1",
          policy_reason: "Send money",
          risk_level: "high",
          created_at: soon(-2),
          expires_at: soon(5.5),
        },
        { id: "a2", policy_reason: "Too late", expires_at: soon(-1) },
      ],
    },
  },
  task: {
    payload: {
      tasks: [
        {
          title: "Look at this",
          display_number: 7,
          owner_persona: "ops_lead",
          created_at: soon(-49),
        },
      ],
    },
  },
  ps: { payload: { runs: [{ id: "r1", summary: "Did a thing", started_at: soon(-1) }] } },
};

function site(
  t,
  { today = `console.log(${JSON.stringify(JSON.stringify(TODAY))})`, company = COMPANY } = {},
) {
  const dir = mkdtempSync(join(tmpdir(), "desk-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const put = (name, text) => {
    const p = join(dir, name);
    mkdirSync(dirname(p), { recursive: true });
    writeFileSync(p, text);
    return p;
  };
  put("scripts/company-os-today.mjs", today);
  put("scripts/company-os-map.mjs", `console.log(${JSON.stringify(JSON.stringify(HEAT))})`);
  // Two of these at once would use up the saved login, so it fails if they overlap.
  put(
    "services/company-os-mcp-server/dist/company-os-cli.js",
    `
const fs = require("fs"), lock = ${JSON.stringify(join(dir, "lock"))};
try { fs.mkdirSync(lock); } catch { console.log(JSON.stringify({ error: "overlap", message: "two at once" })); process.exit(1); }
setTimeout(() => {
  fs.rmdirSync(lock);
  fs.appendFileSync(${JSON.stringify(join(dir, "asked"))}, process.argv.slice(2).join(" ") + "\\n");
  console.log(JSON.stringify(${JSON.stringify(company)}[process.argv[2]] ?? { error: "none", message: "no such command" }));
}, 30);`,
  );
  const br = put(
    "br",
    `#!/bin/sh
case "$1" in
  list) echo '{"issues":[{"id":"t-1","title":"Claimed","priority":0,"assignee":"ana"}]}' ;;
  ready) echo '[{"id":"t-2","title":"Free \\"quoted\\"","priority":2}]' ;;
  *) echo '[]' ;;
esac`,
  );
  chmodSync(br, 0o755);
  // Answers a search with the words it was given, after a while.
  const index = put(
    "code-index",
    `#!/bin/sh
case "$1" in
  status) echo '{"root":"/x","root_hash":"h","synced_at_unix":1,"files":1200,"chunks":3,"chunks_with_vectors":2}' ;;
  search) [ "$6" = broken ] && { echo "code-index: no such index" >&2; exit 1; }
    printf '{"hits":[{"path":"src/a.rs","start_line":4,"end_line":9,"score":1,"signals":[],"text":"%s"}],"note":null}' "$6" ;;
esac`,
  );
  chmodSync(index, 0o755);
  const env = {
    ...process.env,
    HSM_COMPANY_OS_REPO: dir,
    HSM_COMPANY_OS_BR: br,
    CODE_INDEX_BIN: index,
    HSM_COMPANY_OS_NODE: process.execPath,
    DESK_BOARD: join(dir, "state/board.json"),
  };
  const read = (...args) => {
    const r = spawnSync(BIN, ["read", ...args], { encoding: "utf8", env });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout;
  };
  const board = () => {
    const b = JSON.parse(read("--json"));
    return {
      ...b,
      section: (page, title) =>
        b.pages.find((p) => p.name === page).sections.find((s) => s.title.startsWith(title)),
    };
  };
  return { dir, env, read, board };
}

test("each page shows what its source said", (t) => {
  const s = site(t);
  const b = s.board();
  assert.deepEqual(
    b.pages.map((p) => p.name),
    ["Today", "Work", "Company", "Code", "Actions", "Agent"],
  );
  assert.match(b.section("Agent", "Code index").rows[0].text, /1,200 files in 3 pieces/);
  assert.equal(b.needs, 1);
  assert.equal(b.ready, true);
  assert.equal(b.reading, false);
  assert.equal(b.section("Today", "Needs you").rows[0].side, "3h");
  assert.equal(b.section("Today", "Next up").note, "4 issues are blocked.");
  assert.equal(b.section("Work", "In progress").rows[0].detail, "t-1 · ana");
  assert.equal(b.section("Work", "Ready").rows[0].text, 'Free "quoted"');
  assert.equal(b.section("Work", "Blocked").note, "Nothing is blocked.");
  assert.match(b.section("Code", "This checkout").rows[0].text, /1,234,567 lines in 1,200 files/);
});

test("company reads run one at a time, and expired approvals are only counted", (t) => {
  const s = site(t);
  const b = s.board();
  const a = b.section("Company", "Approvals");
  assert.equal(a.trouble, "");
  assert.deepEqual(
    a.rows.map((r) => [r.text, r.detail, r.side]),
    [["Send money", "high risk · expires in 5h", "2h"]],
  );
  assert.equal(a.note, "1 more expired without a decision.");
  assert.equal(b.section("Company", "Tasks").rows[0].detail, "#7 · ops lead");
  assert.match(
    JSON.stringify(b.section("Company", "Agents running").rows[0].open),
    /workspace\/runs\/r1/,
  );
  assert.equal(readFileSync(join(s.dir, "asked"), "utf8").trim().split("\n").length, 5);
});

test("nothing company-wide is asked for until this computer is logged in", (t) => {
  const s = site(t, {
    company: { ...COMPANY, mcp: { payload: { checks: [{ id: "cli_grant", ok: false }] } } },
  });
  const b = s.board();
  assert.equal(b.logged_in, false);
  assert.equal(b.section("Company", "Approvals"), undefined);
  assert.equal(b.section("Company", "Setup").rows[0].side, "to do");
  assert.equal(readFileSync(join(s.dir, "asked"), "utf8").trim(), "mcp status --json");
});

test("a broken source says why and leaves the other pages alone", (t) => {
  const s = site(t, { today: `console.error("the database is away"); process.exit(3)` });
  const b = s.board();
  assert.equal(b.section("Today", "Needs you").trouble, "the database is away");
  assert.equal(b.section("Work", "Ready").rows.length, 1);
  assert.equal(b.ready, false);
  assert.equal(b.needs, 0);
});

test("an answer that is not understood is an error, not an empty list", (t) => {
  const b = site(t, { today: `console.log("hello")` }).board();
  assert.match(b.section("Today", "Needs you").trouble, /not understood/);
});

test("only --save touches the window's file", (t) => {
  const s = site(t);
  s.read();
  assert.equal(existsSync(s.env.DESK_BOARD), false);
  s.read("--save");
  assert.equal(JSON.parse(readFileSync(s.env.DESK_BOARD, "utf8")).reading, false);
});

test("the headless daemon refreshes the board without a manual read", async (t) => {
  const s = site(t);
  const app = spawn(BIN, ["--headless-daemon"], {
    env: s.env,
    stdio: ["ignore", "ignore", "pipe"],
  });
  t.after(() => app.kill());
  let errors = "";
  app.stderr.setEncoding("utf8").on("data", (text) => {
    if (errors.length < 4096) errors += text.slice(0, 4096 - errors.length);
  });
  for (let i = 0; i < 100; i++) {
    if (app.exitCode !== null || app.signalCode !== null) {
      assert.fail(
        `desk exited before refreshing the board (${app.exitCode ?? app.signalCode}): ${errors}`,
      );
    }
    if (existsSync(s.env.DESK_BOARD)) {
      const board = JSON.parse(readFileSync(s.env.DESK_BOARD, "utf8"));
      if (board.reading === false) {
        assert.equal(board.needs, 1);
        return;
      }
    }
    await new Promise((done) => setTimeout(done, 100));
  }
  assert.fail(`desk did not refresh the board in 10 seconds: ${errors}`);
});

test("a search leaves its answer, or why there is none, for the window", (t) => {
  const s = site(t);
  const find = (words) => {
    const r = spawnSync(BIN, ["find", "--", words], { encoding: "utf8", env: s.env });
    assert.equal(r.status, 0, r.stderr);
    return JSON.parse(readFileSync(join(s.dir, "state/found.json"), "utf8"));
  };
  const hit = find("--limit $(id)");
  assert.equal(hit.words, "--limit $(id)");
  assert.deepEqual(
    [hit.section.rows[0].text, hit.section.rows[0].detail, hit.section.rows[0].side],
    ["src/a.rs", "--limit $(id)", "4–9"],
  );
  assert.equal(find("broken").section.trouble, "code-index: no such index");
});

test("a chat works in this checkout, new or gone on with", (t) => {
  const rows = site(t)
    .board()
    .section("Agent", "Chat")
    .rows.map((r) => r.open.words ?? r.open.Run?.words ?? r.open);
  assert.equal(rows.length, 2);
  for (const r of rows) assert.match(JSON.stringify(r), /"chat","[^"]+","--engine","claude"/);
  assert.match(JSON.stringify(rows[1]), /"--resume","last"/);
});
