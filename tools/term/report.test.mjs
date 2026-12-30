import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";

const app =
  process.env.BTERM ??
  path.join(
    process.env.HSM_TERM_WORK ?? path.join(import.meta.dirname, "build"),
    "Blood Terminal.app/Contents/MacOS/bterm",
  );

function fixture(t) {
  const cwd = mkdtempSync(path.join(process.env.BT_TEST_TMP ?? "/tmp", "bt-report-"));
  const state = path.join(cwd, "state");
  const reports = path.join(state, "reports");
  const env = {
    HOME: cwd,
    PWD: cwd,
    SHELL: "/bin/sh",
    PATH: cwd + ":" + process.env.PATH,
    HSM_KEEP_DIR: path.join(cwd, "keep"),
    HSM_TERM_DIR: state,
  };
  // The only gh reachable through this fixture records its arguments locally.
  writeFileSync(
    path.join(cwd, "gh"),
    '#!/bin/sh\nprintf "%s\\n" "$@" > "$HOME/gh-args"\necho fixture-receipt\n',
    { mode: 0o755 },
  );
  t.after(() => rmSync(cwd, { recursive: true, force: true, maxRetries: 5 }));
  const run = (args, input = "") =>
    spawnSync(app, ["report", ...args], { cwd, env, encoding: "utf8", input, timeout: 30000 });
  const saved = (args, input) => {
    const r = run(args, input);
    assert.equal(r.status, 0, r.stderr);
    const id = args.includes("--json") ? JSON.parse(r.stdout).id : r.stdout.trim();
    assert.match(id, /^\d+$/);
    const dir = path.join(reports, id);
    assert.equal(statSync(dir).mode & 0o077, 0);
    return { dir, id, body: readFileSync(path.join(dir, "report.md"), "utf8") };
  };
  return { cwd, env, state, reports, run, saved };
}

test("report accepts stdin, limits UTF-8 bytes and keeps logs optional", (t) => {
  const m = fixture(t);
  const first = m.saved(["feature", "--json"], "a shortcut for café\n");
  assert.match(first.body, /Blood Terminal feature\n\na shortcut for café/);
  assert.deepEqual(readdirSync(first.dir), ["report.md"]);
  writeFileSync(
    path.join(m.state, "bterm.log"),
    Array.from({ length: 41 }, (_, i) => "entry-" + i + "\n").join(""),
  );
  const issue = m.saved(["issue", "--message", "lost tabs"]);
  assert.notEqual(first.id, issue.id);
  assert.match(issue.body, /entry-40/);
  assert.doesNotMatch(issue.body, /entry-0/);
  const perf = m.saved(["performance", "--no-log"], "é".repeat(8192));
  assert.doesNotMatch(perf.body, /entry-|Recent log/);
  for (const text of ["", " \n", "é".repeat(8193), Buffer.from([255])]) {
    assert.notEqual(m.run(["issue"], text).status, 0);
  }
  // A pipe cannot consent to filing, even with a valid local report ID.
  const refusal = m.run(["submit", first.id, "--repo", "example/no-upload"], "yes\n");
  assert.equal(refusal.status, 1);
  assert.match(refusal.stderr, /kept locally/);
});

test("an explicit terminal confirmation files just the reviewed draft through gh", (t) => {
  const m = fixture(t);
  const { id, dir } = m.saved(["issue", "--message", "review"]);
  const args = [app, "report", "submit", id, "--repo", "example/test"];
  const [program, command] =
    process.platform === "darwin"
      ? ["/bin/sh", ["-c", '(sleep 1; cat; sleep 2) | script -q /dev/null "$@"', "sh", ...args]]
      : [
          "script",
          ["-qec", args.map((s) => "'" + s.replaceAll("'", "'\\''") + "'").join(" "), "/dev/null"],
        ];
  const r = spawnSync(program, command, {
    env: m.env,
    cwd: m.cwd,
    encoding: "utf8",
    input: "yes\n",
    timeout: 20000,
  });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /fixture-receipt/);
  assert.deepEqual(readFileSync(path.join(m.cwd, "gh-args"), "utf8").trim().split("\n"), [
    "issue",
    "create",
    "--repo",
    "example/test",
    "--title",
    "Blood Terminal feedback " + id,
    "--body-file",
    path.join(dir, "report.md"),
  ]);
});

test("report redacts a private screenshot copy and removes failed drafts", (t) => {
  const m = fixture(t);
  const original = Buffer.concat([
    Buffer.from("P6\n2 1\n255\n"),
    Buffer.from([255, 0, 0, 0, 255, 0]),
  ]);
  const file = path.join(m.cwd, "not public.ppm");
  writeFileSync(file, original);
  const args = ["issue", "--message", "drawing", "--screenshot", file, "--redact"];
  const { dir, body } = m.saved([...args, "0,0,1,1"]);
  assert.match(body, /!\[Screenshot\]\(window.png\)/);
  assert.equal(readFileSync(path.join(dir, "window.png")).subarray(1, 4).toString(), "PNG");
  assert.deepEqual(readFileSync(file), original);
  assert.notEqual(m.run([...args, "1,0,2,1"]).status, 0);
  assert.notEqual(m.run(["issue", "--message", "bad", "--screenshot", "missing"]).status, 0);
  assert.equal(readdirSync(m.reports).length, 1);
});

test("report captures the running terminal window only on explicit request", async (t) => {
  const m = fixture(t);
  const child = spawn(app, ["--headless"], { cwd: m.cwd, env: m.env, stdio: "ignore" });
  const done = once(child, "exit");
  const ctl = (...args) =>
    spawnSync(app, ["ctl", ...args], { cwd: m.cwd, env: m.env, timeout: 5000 });
  try {
    const until = Date.now() + 15000;
    while (ctl("ls").status !== 0) {
      assert.ok(child.exitCode === null && Date.now() < until, "terminal did not start");
      await sleep(80);
    }
    const { dir } = m.saved(["issue", "--message", "layout", "--capture-window", "--json"]);
    assert.equal(readFileSync(path.join(dir, "window.png")).subarray(1, 4).toString(), "PNG");
    assert.deepEqual(readdirSync(dir).sort(), ["report.md", "window.png"]);
  } finally {
    if (child.exitCode === null) ctl("quit", "--end-programs");
    const timer = setTimeout(() => child.kill("SIGKILL"), 5000);
    try {
      await done;
    } finally {
      clearTimeout(timer);
    }
  }
});
