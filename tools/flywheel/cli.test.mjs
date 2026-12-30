// Runs the built program on throwaway ledgers. Build first:
//   blood build -o flywheel && node --test cli.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";

const BIN = process.env.FLYWHEEL_BIN ?? resolve(import.meta.dirname, "flywheel");

function ledger(t) {
  const dir = mkdtempSync(join(tmpdir(), "flywheel-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const env = { ...process.env, BEADS_DIR: "", BR_ACTOR: "tester" };
  const run = (...args) => spawnSync(BIN, args, { cwd: dir, encoding: "utf8", env });
  const ok = (...args) => {
    const r = run(...args);
    assert.equal(r.status, 0, `${args.join(" ")}: ${r.stderr}`);
    return r.stdout.trim();
  };
  ok("init", "--prefix", "t");
  const file = (name) => join(dir, ".beads", name);
  return {
    dir,
    env,
    run,
    ok,
    file,
    add: (...a) => ok("create", ...a, "--silent"),
    json: (...a) => JSON.parse(ok(...a, "--json")),
  };
}

test("writers at the same time each keep their issue", async (t) => {
  const l = ledger(t);
  const n = 40;
  const codes = await Promise.all(
    Array.from(
      { length: n },
      (_, k) =>
        new Promise((done) => {
          spawn(BIN, ["create", `issue ${k}`], { cwd: l.dir, env: l.env }).on("close", done);
        }),
    ),
  );
  assert.deepEqual([...new Set(codes)], [0]);
  const titles = l.json("list").issues.map((i) => i.title);
  assert.equal(new Set(titles).size, n);
});

test("an edit leaves every other line byte for byte, and refuses a line it would damage", (t) => {
  const l = ledger(t);
  const a = l.add("a");
  const odd =
    '{"id":"t-odd","title":"from a newer version","status":"open","priority":2,"issue_type":"task","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z","novelty":[1, 2]}';
  writeFileSync(l.file("issues.jsonl"), `${readFileSync(l.file("issues.jsonl"), "utf8")}${odd}\n`);
  l.ok("update", a, "--title", "changed");
  assert.ok(readFileSync(l.file("issues.jsonl"), "utf8").includes(`${odd}\n`));
  const refused = l.run("update", "t-odd", "--title", "x");
  assert.equal(refused.status, 4);
  assert.match(refused.stderr, /fields this version does not know/);
});

test("a damaged ledger is refused, not repaired by dropping lines", (t) => {
  const l = ledger(t);
  l.add("a");
  const text = `${readFileSync(l.file("issues.jsonl"), "utf8")}{"id":"t-x","ti\n`;
  writeFileSync(l.file("issues.jsonl"), text);
  assert.equal(l.run("create", "b").status, 1);
  assert.equal(readFileSync(l.file("issues.jsonl"), "utf8"), text);
});

test("work waits for its blocker, its parent's blocker, and an epic for its children", (t) => {
  const l = ledger(t);
  const first = l.add("first");
  const epic = l.add("epic", "--type", "epic");
  const child = l.add("child", "--parent", epic);
  l.ok("dep", "add", epic, first);
  assert.deepEqual(
    l.json("ready").map((i) => i.id),
    [first],
  );
  const triage = l.json("triage").triage;
  assert.equal(triage.quick_ref.top_picks[0].id, first);
  assert.deepEqual(
    triage.quick_ref.top_picks[0].unblocks_ids,
    [child],
    "the child can start; the epic still waits for it",
  );
  l.ok("close", first, "--reason", "done");
  assert.deepEqual(
    l.json("ready").map((i) => i.id),
    [child],
  );
  l.ok("close", child, "--reason", "done");
  assert.deepEqual(
    l.json("ready").map((i) => i.id),
    [epic],
  );
});

test("a closed epic no longer holds back what is under it", (t) => {
  const l = ledger(t);
  const blocker = l.add("blocker");
  const epic = l.add("epic", "--type", "epic");
  const part = l.add("part", "--parent", epic);
  const step = l.add("step", "--parent", part);
  l.ok("dep", "add", epic, blocker);
  assert.deepEqual(
    l.json("ready").map((i) => i.id),
    [blocker],
  );
  l.ok("close", epic, "--force");
  assert.deepEqual(
    l
      .json("ready")
      .map((i) => i.id)
      .sort(),
    [blocker, part, step].sort(),
  );
  assert.deepEqual(l.json("blocked").issues, []);
});

test("a loop of blockers is refused", (t) => {
  const l = ledger(t);
  const [a, b, c] = ["a", "b", "c"].map((x) => l.add(x));
  l.ok("dep", "add", a, b);
  l.ok("dep", "add", b, c);
  const r = l.run("dep", "add", c, a);
  assert.equal(r.status, 5);
  assert.match(r.stderr, /would create dependency cycle/);
});

const POLICY =
  'workflow:\n  gates:\n    "open -> closed":\n      require_if:\n        - label: checked\n          gate: suite\n';

test("a gate holds until it passes, and a pass does not outlive a status change", (t) => {
  const l = ledger(t);
  writeFileSync(l.file("policy.yaml"), POLICY);
  const id = l.add("gated", "--labels", "checked");
  assert.match(l.run("close", id, "--reason", "x").stderr, /requires gate 'suite'/);
  const failed = l.run(
    "verify",
    "record",
    id,
    "--gate",
    "suite",
    "--status",
    "fail",
    "--evidence",
    "log",
  );
  assert.equal(failed.status, 1, "a failed check is recorded and reported");
  assert.notEqual(l.run("close", id, "--reason", "x").status, 0);
  l.ok("verify", "record", id, "--gate", "suite", "--status", "pass", "--evidence", "log");
  l.ok("update", id, "--status", "in_progress");
  l.ok("update", id, "--status", "open");
  assert.notEqual(
    l.run("close", id, "--reason", "x").status,
    0,
    "the pass was for an earlier turn",
  );
  l.ok("verify", "record", id, "--gate", "suite", "--status", "pass", "--evidence", "log 2");
  l.ok("close", id, "--reason", "x");
});

test("gate results brought over from br count only if the issue has not moved since", (t) => {
  const l = ledger(t);
  writeFileSync(l.file("policy.yaml"), POLICY);
  const [fresh, moved, other] = ["a", "b", "c"].map((x) => l.add(x, "--labels", "checked"));
  const row = (id, issue_id, more) => ({
    id,
    issue_id,
    from_status: "open",
    to_status: "closed",
    status_revision: 0,
    current_revision: 0,
    gate: "suite",
    provider: "br",
    passed: 1,
    note: null,
    recorded_by: "old",
    recorded_at: "2026-11-16 01:12:54",
    ...more,
  });
  const from = join(l.dir, "rows.json");
  const rows = [
    row(1, fresh, { passed: 0 }),
    row(2, moved, { current_revision: 2 }),
    row(3, fresh),
    row(4, "t-gone"),
  ];
  writeFileSync(from, JSON.stringify(rows));
  assert.deepEqual(l.json("gate", "import", from), { imported: 3, unknown_issues: ["t-gone"] });
  const { history } = l.json("gate", "list", fresh);
  assert.deepEqual(
    history.map((r) => [r.passed, r.provider, r.recorded_by, r.recorded_at]),
    [
      [false, "br", "old", "2026-11-16T01:12:54Z"],
      [true, "br", "old", "2026-11-16T01:12:54Z"],
    ],
  );
  l.ok("close", fresh, "--reason", "x");
  assert.notEqual(
    l.run("close", moved, "--reason", "x").status,
    0,
    "its status changed after the pass",
  );
  assert.notEqual(l.run("close", other, "--reason", "x").status, 0);
  const before = readFileSync(l.file("gates.jsonl"), "utf8");
  assert.equal(l.run("gate", "import", from).status, 4, "results are already there");
  assert.equal(readFileSync(l.file("gates.jsonl"), "utf8"), before);
});

test("a policy that cannot be read stops everything", (t) => {
  const l = ledger(t);
  const id = l.add("a");
  writeFileSync(l.file("policy.yaml"), POLICY.replace("require_if", "require_unless"));
  assert.equal(l.run("close", id, "--reason", "x").status, 4);
});

test("a guarded change needs the revision it read", (t) => {
  const l = ledger(t);
  const id = l.add("a");
  const { revision } = l.json("cite", id);
  l.ok("comments", "add", id, "news");
  const r = l.run("update", id, "--claim", "--if-revision", revision);
  assert.equal(r.status, 5);
  assert.match(r.stderr, /revision_conflict/);
  l.ok("update", id, "--claim", "--if-revision", l.json("cite", id).revision);
});

test("citations go stale when the wording changes, not when a comment is added", (t) => {
  const l = ledger(t);
  const id = l.add("a", "--description", "one");
  const note = join(l.dir, "lessons.md");
  writeFileSync(note, `Learned in ${l.ok("cite", id)}, not x${l.ok("cite", id)}.\n`);
  l.ok("comments", "add", id, "news");
  assert.match(l.ok("citations", note), /1 citation\(s\), 0 stale/);
  l.ok("update", id, "--description", "two");
  const r = l.run("citations", note);
  assert.equal(r.status, 1);
  assert.match(r.stdout, /lessons\.md:1: stale/);
});

test("a plan and its epic are compared both ways", (t) => {
  const l = ledger(t);
  const epic = l.add("epic", "--type", "epic");
  writeFileSync(
    join(l.dir, "plan.md"),
    "# Plan\n## Build it\n```\n## Not a heading\n```\n## Ship it\n",
  );
  l.add("builds", "--parent", epic, "--description", "Plan: plan.md#build-it");
  const stray = l.add("stray", "--parent", epic, "--description", "Plan: `plan.md#gone`.");
  l.add("extra", "--parent", epic, "--notes", "Plan-addition: asked for later");
  const r = l.run("verify", "transfer", epic, "--plan", "plan.md");
  assert.equal(r.status, 1);
  const a = JSON.parse(r.stdout);
  assert.deepEqual(
    a.uncovered_items.map((i) => i.item),
    ["ship-it"],
  );
  assert.deepEqual(
    a.unanchored_beads.map((b) => b.bead),
    [stray],
  );
  assert.deepEqual(a.dangling_anchors, [{ bead: stray, anchor: "gone" }]);
  assert.equal(a.additions[0].reason, "asked for later");
});

test("rewriting committed history fails the claim check", (t) => {
  const l = ledger(t);
  const git = (...a) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...a], {
      cwd: l.dir,
      encoding: "utf8",
    }).trim();
  git("init", "-q");
  writeFileSync(l.file("policy.yaml"), POLICY.replace("gate: suite", "gate: bv_claim_integrity"));
  const id = l.add("a", "--labels", "checked");
  const commit = (m) => {
    git("add", "-A", "-f");
    git("commit", "-q", "-m", m);
    return git("rev-parse", "HEAD");
  };
  const root = commit("add");
  l.ok("update", id, "--status", "in_progress");
  const claimed = commit("claim");
  l.ok("update", id, "--status", "open");
  commit("open");
  assert.deepEqual(
    l.json("history", id).histories[id].events.map((e) => e.event_type),
    ["created", "claimed", "reopened"],
  );
  assert.equal(l.run("verify", "claim-check", id, "--as-of", claimed).status, 0);
  git("branch", "old", claimed);
  git("reset", "-q", "--hard", root);
  assert.equal(l.run("verify", "claim-check", id, "--as-of", "old").status, 1);
});

test("drift is measured from a baseline saved on purpose", (t) => {
  const l = ledger(t);
  l.add("a");
  assert.equal(l.run("drift").status, 1);
  assert.notEqual(l.run("baseline").status, 0);
  l.ok("--save-baseline", "start");
  assert.equal(l.json("drift").has_drift, false);
  l.add("b");
  assert.equal(JSON.parse(l.run("drift", "--json").stdout).summary.critical, 0);
});

test("an old claim is unproven, not abandoned, and carries its two newest comments", (t) => {
  const l = ledger(t);
  const a = l.add("a");
  l.ok("update", a, "--claim");
  for (const text of ["one", "two", "three"]) l.ok("comments", "add", a, text);
  const old = readFileSync(l.file("issues.jsonl"), "utf8").replace(
    /"updated_at":"[^"]*"/,
    '"updated_at":"2020-01-01T00:00:00Z"',
  );
  writeFileSync(l.file("issues.jsonl"), old);
  const seen = l.json("coordination", "status");
  assert.equal(seen.summary.no_mail_snapshot, 1);
  assert.equal(seen.claims[0].assessment.classification, "no_mail_snapshot");
  assert.deepEqual(
    seen.claims[0].issue.latest_comments.map((c) => c.text),
    ["three", "two"],
  );
  assert.equal(l.json("stats", "--no-activity").summary.in_progress_issues, 1);
});

test("suggestions name unused labels and look-alike issues, and stop once acted on", (t) => {
  const l = ledger(t);
  const [a, b] = [
    l.add("Import bank statements nightly", "--labels", "billing"),
    l.add("Import nightly bank statements again", "--labels", "x"),
  ];
  const c = l.add("Billing page is slow");
  const list = () =>
    l.json("suggest").suggestions.suggestions.map((s) => [s.type, s.target_bead, s.argv.slice(1)]);
  // Ids are random, and so is which of the two comes first.
  const [first, second] = [a, b].sort();
  assert.deepEqual(list().sort(), [
    ["label_suggestion", c, ["label", "add", c, "billing"]],
    ["similar_issues", first, ["dep", "add", first, second, "--type", "related"]],
  ]);
  for (const [, , argv] of list()) l.ok(...argv);
  assert.deepEqual(list(), []);
});

test("label flow counts only unfinished work held up across labels", (t) => {
  const l = ledger(t);
  const a = l.add("a", "--labels", "api");
  const b = l.add("b", "--labels", "web,api");
  l.ok("dep", "add", b, a);
  assert.deepEqual(l.json("label-flow").flow.dependencies, [
    { from_label: "api", to_label: "web", issue_count: 1, issue_ids: [b] },
  ]);
  l.ok("close", a, "--reason", "done");
  assert.deepEqual(l.json("label-flow").flow.dependencies, []);
});

test("a forecast needs a pace, then follows the ranking", (t) => {
  const l = ledger(t);
  const [low, high, done] = [
    l.add("low", "--priority", "4"),
    l.add("high", "--priority", "0"),
    l.add("done"),
  ];
  assert.equal(l.json("forecast", low).forecasts[0].eta_date, null);
  l.ok("close", done, "--reason", "done");
  const f = JSON.parse(l.ok("--robot-forecast", "all"));
  assert.deepEqual(
    f.forecasts.map((x) => x.issue_id),
    [high, low],
  );
  const days = f.forecasts.map((x) =>
    Math.round((Date.parse(x.eta_date) - Date.parse(f.generated_at.slice(0, 10))) / 864e5),
  );
  assert.deepEqual(days, [30, 60]);
});

test("orphans are commits that name no issue and change none", (t) => {
  const l = ledger(t);
  const git = (...a) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...a], {
      cwd: l.dir,
      encoding: "utf8",
    }).trim();
  git("init", "-q");
  const id = l.add("a");
  git("add", "-A", "-f");
  git("commit", "-q", "-m", "ledger");
  git("commit", "-q", "--allow-empty", "-m", "work", "-m", `For ${id}`);
  git("commit", "-q", "--allow-empty", "-m", 'tab\there "quoted"');
  const r = l.json("orphans");
  assert.deepEqual(r.stats, { total_commits: 3, orphan_count: 1, correlated_count: 2 });
  assert.equal(r.candidates[0].sha, git("rev-parse", "HEAD"));
});

test("the graph and the brief are written where asked, with titles kept harmless", (t) => {
  const l = ledger(t);
  const a = l.add("<script>alert(1)</script> & é");
  const b = l.add("after");
  l.ok("dep", "add", b, a);
  l.ok("-export-graph", "g.svg", "-graph-preset", "roomy", "-graph-title", "A & B");
  const svg = readFileSync(join(l.dir, "g.svg"), "utf8");
  assert.ok(
    svg.includes("A &amp; B") && svg.includes("&lt;script&gt;") && !svg.includes("<script"),
  );
  assert.equal(svg.match(/marker-end=/g).length, 1);
  const root = execFileSync(
    "python3",
    [
      "-c",
      "import sys, xml.etree.ElementTree as ET; print(ET.parse(sys.argv[1]).getroot().tag)",
      join(l.dir, "g.svg"),
    ],
    { encoding: "utf8" },
  );
  assert.equal(root.trim(), "{http://www.w3.org/2000/svg}svg");
  l.ok("-export-graph", "g.json", "-graph-format", "json");
  assert.equal(JSON.parse(readFileSync(join(l.dir, "g.json"), "utf8")).edges, 1);
  assert.notEqual(l.run("export-graph", "g.png").status, 0);
  l.ok("-agent-brief", "brief");
  assert.ok(readFileSync(join(l.dir, "brief/brief.md"), "utf8").includes(a));
  JSON.parse(readFileSync(join(l.dir, "brief/triage.json"), "utf8"));
});

test("everything the Console asks of br and bv is answered", (t) => {
  const l = ledger(t);
  l.add("a");
  for (const words of [
    "-robot-sprint-list",
    "-robot-metrics",
    "-robot-schema",
    "-robot-suggest",
    "-robot-label-flow",
    "-robot-docs commands",
  ])
    JSON.parse(l.ok(...words.split(" "), ...(words.includes("docs") ? [] : ["-format", "json"])));
  const names = JSON.parse(l.ok("robot-docs", "guide", "--format", "json")).commands.map(
    (c) => c.name,
  );
  for (const name of ["create", "ready", "gate", "scheduler", "export-graph"])
    assert.ok(names.includes(name), name);
});

test("a list can be sorted, before it is cut to its limit", (t) => {
  const l = ledger(t);
  const [b, c, a] = [
    l.add("b", "--priority", "2"),
    l.add("c", "--priority", "0"),
    l.add("a", "--priority", "1"),
  ];
  l.ok("update", b, "--title", "b2");
  const ids = (...x) => l.json("list", ...x).issues.map((i) => i.id);
  assert.deepEqual(ids("--sort", "updated_at"), [b, a, c]);
  assert.deepEqual(ids("--sort", "updated_at", "--limit", "1"), [b]);
  assert.deepEqual(ids("--sort", "created_at", "--reverse"), [b, c, a]);
  assert.deepEqual(ids("--sort", "title"), [a, b, c]);
  assert.deepEqual(ids("--sort", "priority"), [c, a, b]);
  assert.notEqual(l.run("list", "--sort", "colour").status, 0);
});

test("lint wants a way to reproduce a bug and to tell when work is done", (t) => {
  const l = ledger(t);
  const bug = l.add("b", "--type", "bug", "--description", "## Steps to reproduce\nrun it");
  l.add("t", "--acceptance", "it passes");
  const epic = l.add("e", "--type", "epic", "--description", "success criteria, but no heading");
  const r = l.run("lint", "--json");
  assert.equal(r.status, 1);
  assert.deepEqual(Object.fromEntries(JSON.parse(r.stdout).results.map((x) => [x.id, x.missing])), {
    [bug]: ["## Acceptance Criteria"],
    [epic]: ["## Success Criteria"],
  });
  l.ok("close", bug, epic, "--force", "--reason", "done");
  assert.equal(l.run("lint").status, 0);
  assert.equal(l.run("lint", bug).status, 1);
});

test("counts can be split, with an issue under each of its labels", (t) => {
  const l = ledger(t);
  l.add("a", "--labels", "x,y");
  l.add("b", "--labels", "x");
  l.ok("close", l.add("c"), "--reason", "done");
  assert.deepEqual(l.json("count", "--by", "label"), {
    total: 2,
    groups: [
      { group: "x", count: 2 },
      { group: "y", count: 1 },
    ],
  });
  assert.equal(l.json("count", "--all").count, 3);
  assert.equal(l.run("count", "--by", "mood").status, 4);
});

test("a diff, a changelog and the issues behind a file come from Git", (t) => {
  const l = ledger(t);
  const git = (...a) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...a], {
      cwd: l.dir,
      encoding: "utf8",
    }).trim();
  git("init", "-q");
  const [a, b, c] = ["a", "b", "c"].map((x) => l.add(x));
  l.ok("close", c, "--reason", "done");
  git("add", ".beads");
  git("commit", "-qm", "start");
  l.ok("close", a, "--reason", "done");
  l.ok("update", b, "--priority", "0", "--title", "bb");
  l.ok("reopen", c);
  const d = l.add("d");
  writeFileSync(join(l.dir, "main.c"), "x");
  const { diff } = l.json("diff", "HEAD");
  const ids = (rows) => rows.map((i) => i.id);
  assert.deepEqual(
    [ids(diff.new_issues), ids(diff.closed_issues), ids(diff.reopened_issues)],
    [[d], [a], [c]],
  );
  assert.deepEqual(diff.modified_issues, [
    { issue_id: b, title: "bb", changes: ["title", "priority P2 to P0"] },
  ]);
  assert.deepEqual(JSON.parse(l.ok("--robot-diff", "--diff-since", "HEAD")).diff, diff);
  git("add", ".");
  git("commit", "-qm", `work\n\nFor ${b}, not ${d}.1 or ${d}x.`);
  assert.deepEqual(ids(l.json("touched", "main.c").issues).sort(), [a, b, c].sort());
  assert.equal(l.json("touched", ".beads/none").total, 0);
  assert.equal(l.json("changelog", "--since", "HEAD~1").groups[0].issues[0].id, a);
  assert.match(l.ok("changelog"), /1 closed issues[^]*Tasks:\n- \[P2\] /);
  for (const bad of ["nonsense", "--output=x", "1999-01-01"])
    assert.notEqual(l.run("diff", "--", bad).status, 0, bad);
  assert.ok(!existsSync(join(l.dir, "x")));
});

test("people get the ranking in words", (t) => {
  const l = ledger(t);
  assert.match(l.ok("next"), /Nothing can start/);
  const a = l.add("first", "--priority", "0", "--description", "why it matters");
  const b = l.add("second");
  l.ok("dep", "add", b, a);
  assert.match(
    l.ok("next"),
    new RegExp(`${a} [^]*lets 1 more start[^]*why it matters[^]*flywheel update ${a} --claim`),
  );
  assert.match(l.ok("triage"), /^2 unfinished: 1 can go on, 0 in progress, 1 blocked/);
  assert.match(l.ok("plan"), new RegExp(`^Track 1\n.*${a}`));
  assert.equal(l.ok("alerts"), "No alerts.");
});
