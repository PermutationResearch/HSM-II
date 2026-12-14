import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import test from "node:test";

const cli =
  process.env.HSM_CI_BUDGET_FIXTURE ?? fileURLToPath(new URL("./ci-budget.mjs", import.meta.url));

function execute(argv, env = {}) {
  const child = spawnSync(process.execPath, [cli, ...argv], {
    env: { ...process.env, CI_TIMING_FILE: "", ...env },
    encoding: "utf8",
  });
  assert.ifError(child.error);
  return { status: child.status, stdout: child.stdout, stderr: child.stderr };
}

function run(code, options = {}) {
  return execute(
    [
      "--seconds",
      String(options.seconds ?? 5),
      "--label",
      "fixture",
      "--",
      process.execPath,
      "-e",
      code,
    ],
    options.env,
  );
}

function lastRecord(stderr) {
  const line = stderr
    .trim()
    .split("\n")
    .findLast((value) => value.startsWith("{"));
  assert.ok(line, `missing timing diagnostic: ${stderr}`);
  return JSON.parse(line);
}

test("successful commands stream stdout/stderr and report exit zero", () => {
  const result = run('console.log("source stdout"); console.error("source stderr");');
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /source stdout/);
  assert.match(result.stderr, /source stderr/);
  assert.equal(lastRecord(result.stderr).exit, 0);
  assert.equal(lastRecord(result.stderr).timedOut, false);
});

test("an existing command failure remains its original exit status", () => {
  const result = run('console.error("source failure"); process.exit(7);');
  assert.equal(result.status, 7, result.stderr);
  assert.match(result.stderr, /source failure/);
  assert.equal(result.stderr.match(/source failure/g).length, 1, "a failed command must run once");
  assert.equal(lastRecord(result.stderr).exit, 7);
});

test("nested Node test commands execute instead of inheriting a false-green child context", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "hsm-ci-budget-node-test-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const file = join(directory, "failing.test.mjs");
  writeFileSync(
    file,
    'import test from "node:test"; test("nested fixture", () => { throw new Error("nested test ran"); });\n',
  );
  const result = execute(
    ["--seconds", "5", "--label", "nested-test", "--", process.execPath, "--test", file],
    { NODE_TEST_CONTEXT: "child-v8" },
  );
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stdout + result.stderr, /nested test ran/);
});

test("a missing executable fails with status 127", () => {
  const result = execute([
    "--seconds",
    "5",
    "--label",
    "missing",
    "--",
    "/hsm-fixture/no-such-command",
  ]);
  assert.equal(result.status, 127, result.stderr);
  assert.equal(lastRecord(result.stderr).exit, 127);
  assert.match(result.stderr, /ENOENT/);
});

test("malformed budgets, missing labels and empty commands fail before execution", () => {
  for (const argv of [
    [],
    ["--seconds", "5", "--label", "fixture", "--"],
    ["--seconds", "invalid", "--label", "fixture", "--", process.execPath],
    ["--seconds", "0", "--label", "fixture", "--", process.execPath],
    ["--seconds", "5", "--", process.execPath],
    ["--seconds", "5", "--label", "fixture", "--", ""],
  ])
    assert.equal(
      execute(argv).status,
      2,
      `accepted malformed CLI arguments: ${JSON.stringify(argv)}`,
    );
});

test("a genuinely blocked child is terminated at a 0.1-second budget", () => {
  // The child's watchdog makes a broken/mutated wrapper finite; the interval
  // otherwise keeps it alive indefinitely and does not complete useful work.
  const result = run("setInterval(() => {}, 1000); setTimeout(() => process.exit(0), 1000);", {
    seconds: 0.1,
  });
  assert.equal(result.status, 124, result.stderr);
  const record = lastRecord(result.stderr);
  assert.equal(record.timedOut, true);
  assert.equal(record.budget, 0.1);
  assert.ok(record.elapsed > 0);
});

test("a finite child exceeding the budget cannot turn green", () => {
  const result = run("setTimeout(() => {}, 300);", { seconds: 0.1 });
  assert.equal(result.status, 124, result.stderr);
  assert.equal(lastRecord(result.stderr).timedOut, true);
});

test("JSONL metrics contain only safe timing fields and append across commands", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "hsm-ci-budget-metrics-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const file = join(directory, "timings.jsonl");
  for (let index = 0; index < 2; index += 1) {
    const result = execute(
      [
        "--seconds",
        "5",
        "--label",
        "safe-label",
        "--",
        process.execPath,
        "-e",
        "",
        "sensitive-fixture-argument",
      ],
      { CI_TIMING_FILE: file },
    );
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stderr, "");
  }
  const content = readFileSync(file, "utf8");
  assert.doesNotMatch(content, /sensitive-fixture-argument/);
  const records = content
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  assert.equal(records.length, 2);
  for (const record of records) {
    assert.deepEqual(Object.keys(record).sort(), [
      "budget",
      "elapsed",
      "exit",
      "label",
      "timedOut",
    ]);
    assert.equal(record.label, "safe-label");
    assert.equal(record.exit, 0);
  }
});

test("a timing file write failure cannot turn a command green", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "hsm-ci-budget-unwritable-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const result = run("", { env: { CI_TIMING_FILE: join(directory, "missing", "timings.jsonl") } });
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /could not record timing/);
});

test("the hard budget kills descendants in the owned POSIX process group", async (t) => {
  const directory = mkdtempSync(join(tmpdir(), "hsm-ci-budget-group-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const effect = join(directory, "descendant-effect");
  const descendant = `require('node:fs').writeFileSync(${JSON.stringify(join(directory, "descendant-started"))}, 'started'); setTimeout(() => require('node:fs').writeFileSync(${JSON.stringify(effect)}, 'survived'), 1800);`;
  const command = `require('node:child_process').spawn(process.execPath, ['-e', ${JSON.stringify(descendant)}], {stdio:'inherit'}); setTimeout(() => {}, 3000);`;
  const result = run(command, { seconds: 0.8 });
  assert.equal(result.status, 124, result.stderr);
  assert.equal(
    existsSync(join(directory, "descendant-started")),
    true,
    "descendant must actually start for this proof",
  );
  await delay(1300);
  assert.equal(existsSync(effect), false, "a descendant survived the group termination");
});

test("a successful group kill records the timeout before any second signal can fail", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "hsm-ci-signal-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const preload = join(directory, "one-signal.cjs");
  writeFileSync(
    preload,
    `
 const kill=process.kill;
 let delivered=false;
 process.kill=(pid,signal)=>{
   if(pid<0 && signal==="SIGKILL"){
     if(delivered) throw Object.assign(new Error("group already reaped"),{code:"EPERM"});
     delivered=true;
   }
   return kill.call(process,pid,signal);
 };`,
  );
  const result = run("setTimeout(()=>{},4000)", {
    seconds: 0.5,
    env: { NODE_OPTIONS: "--require=" + JSON.stringify(preload) },
  });
  assert.equal(result.status, 124, result.stderr);
  assert.equal(lastRecord(result.stderr).timedOut, true);
});
