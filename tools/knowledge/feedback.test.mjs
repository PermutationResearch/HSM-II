import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  symlinkSync,
  truncateSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const bin = process.env.KNOWLEDGE_BIN_DIR;
const real = { skip: !bin && "Set KNOWLEDGE_BIN_DIR to a trusted Blood bin directory" };
const policy =
  'workflow:\n  gates:\n    "open -> closed":\n      require_if:\n        - label: checked\n          gate: suite\n';
function fixture(t) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "feedback-")));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const root = join(home, "fixture project");
  const ledger = join(root, ".beads");
  const log = join(home, "metrics.jsonl");
  const local = join(home, "bin");
  const env = {
    HOME: home,
    PATH: "/usr/bin:/bin",
    TMPDIR: home,
    BEADS_DIR: join(home, "unrelated"),
  };
  mkdirSync(join(root, ".git"), { recursive: true });
  const run = (...args) =>
    execFileSync(join(bin, "flywheel"), args, {
      cwd: root,
      env: { ...env, BEADS_DIR: ledger },
      encoding: "utf8",
      timeout: 10000,
    }).trim();
  run("init", "--prefix", "fx");
  writeFileSync(join(ledger, "policy.yaml"), policy);
  const issue = run("create", "private title", "--labels", "checked", "--silent");
  run(
    "verify",
    "record",
    issue,
    "--gate",
    "suite",
    "--status",
    "pass",
    "--evidence",
    "private evidence",
  );
  execFileSync(process.execPath, [join(import.meta.dirname, "install.mjs"), local], {
    env,
    cwd: home,
  });
  const project = createHash("sha256").update(root).digest("hex");
  const ask = {
    project,
    id: "1234567890123456789",
    route: "/flywheel/" + issue,
    lookup_us: 87,
    page_bytes: 200,
    context_bytes: 56,
    input_tokens: 70,
    output_tokens: 42,
    cached_tokens: 30,
    ok: true,
  };
  const save = (events) =>
    writeFileSync(log, events.map((event) => JSON.stringify(event)).join("\n") + "\n");
  const report = () =>
    spawnSync(
      join(local, "blood-knowledge"),
      ["feedback", "--root", root, "--bin-dir", bin, "--log", log, "--issue", issue],
      { cwd: home, env, timeout: 10000, encoding: "utf8" },
    );
  const snapshot = () =>
    readdirSync(ledger)
      .sort()
      .map((name) => [name, readFileSync(join(ledger, name))]);
  return { log, run, issue, project, ask, save, report, snapshot };
}

test(
  "installed feedback joins only the chosen project and issue, separating user ratings from current gates",
  real,
  (t) => {
    const { run, issue, project, ask, save, report, snapshot } = fixture(t);
    save([
      { ...ask, project: "0".repeat(64) },
      { ...ask, id: "8", route: "/guide/help" },
      { ...ask, private: "private payload" },
      { project, id: ask.id, rating: "useful" },
      { ...ask, id: "9", ok: false },
      { project, id: "9", rating: "miss" },
      { ...ask, id: "10" },
    ]);
    const before = snapshot();
    const result = report();
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(JSON.parse(result.stdout), {
      issue,
      status: "open",
      asks: 3,
      completed: 2,
      ratings: { useful: 1, miss: 1, unrated: 1 },
      totals: {
        lookup_us: 261,
        page_bytes: 600,
        context_bytes: 168,
        input_tokens: 210,
        output_tokens: 126,
        cached_tokens: 90,
      },
      gates: { history: { passed: 1, failed: 0 }, current: { gated_transitions: 1, satisfied: 1 } },
    });
    assert.deepEqual(snapshot(), before);
    run("update", issue, "--status", "in_progress");
    run("update", issue, "--status", "open");
    assert.deepEqual(JSON.parse(report().stdout).gates, {
      history: { passed: 1, failed: 0 },
      current: { gated_transitions: 1, satisfied: 0 },
    });
  },
);

test("feedback refuses foreign, linked, oversized, malformed and duplicate evidence", real, (t) => {
  const { log, ask, project, save, report } = fixture(t);
  for (const events of [
    [{ ...ask, project: "0".repeat(64) }],
    [ask, ask],
    [{ ...ask, input_tokens: -1 }],
    [{ project, id: ask.id, rating: "useful" }],
    [ask, { project, id: ask.id, rating: "other" }],
    [ask, { ...ask, id: "42", cached_tokens: Number.MAX_SAFE_INTEGER }],
  ]) {
    save(events);
    const result = report();
    assert.equal(result.status, 1);
    assert.equal(result.stdout, "");
    assert.doesNotMatch(result.stderr, /private|\d{18}/);
  }
  writeFileSync(log, "{private");
  assert.match(report().stderr, /Invalid knowledge session metrics/);
  truncateSync(log, 4 * 1024 * 1024 + 1);
  assert.match(report().stderr, /up to 4 MiB/);
  rmSync(log);
  symlinkSync("/dev/null", log);
  assert.match(report().stderr, /without links/);
});
