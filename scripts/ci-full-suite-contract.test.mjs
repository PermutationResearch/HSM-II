import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";

const workflowPath =
  process.env.HSM_CI_FULL_SUITE_WORKFLOW ??
  new URL("../.github/workflows/full-suite.yml", import.meta.url);
const source = readFileSync(workflowPath, "utf8");
const env = Object.fromEntries(
  Object.entries(process.env).filter(
    ([key]) => !key.startsWith("GIT_") && key !== "NODE_TEST_CONTEXT" && key !== "NODE_OPTIONS",
  ),
);
const parsed = spawnSync(
  process.env.HSM_CI_BUN ?? "bun",
  [
    "-e",
    'process.stdout.write(JSON.stringify(Bun.YAML.parse(require("node:fs").readFileSync(0,"utf8"))))',
  ],
  { input: source, env, encoding: "utf8" },
);
assert.ifError(parsed.error);
assert.equal(parsed.status, 0, parsed.stderr);
const workflow = JSON.parse(parsed.stdout);
const { inventory, suites, gate } = workflow.jobs;
const rustWorkspace = workflow.jobs["rust-workspace"];
const liveConsole = workflow.jobs["live-console"];
const suiteSteps = suites.steps;
const renderer = workflow.jobs["console-renderer"];
const inventoryStep = inventory.steps.find((step) => step.id === "inventory");
const runIndex = suiteSteps.findIndex((step) =>
  /ci-suite-inventory\.mjs run\b/.test(step.run ?? ""),
);
const prepareIndex = suiteSteps.findIndex((step) => /ci-prepare-suite\.mjs/.test(step.run ?? ""));

function evaluate(expression, context = {}) {
  const body = expression
    .replace(/^\$\{\{\s*|\s*\}\}$/g, "")
    .replace(/\.([A-Za-z_][\w-]*)/g, (original, key) =>
      key.includes("-") ? `[${JSON.stringify(key)}]` : original,
    );
  return Function(...Object.keys(context), `return (${body});`)(...Object.values(context));
}

function template(value, context) {
  return value.replace(/\$\{\{(.*?)\}\}/g, (_, expression) =>
    String(evaluate(expression, context)),
  );
}

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "ci-full-suite-contract-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  return root;
}

function shell(command, cwd, extra = {}) {
  const child = spawnSync("bash", ["-e", "-o", "pipefail", "-c", command], {
    cwd,
    env: { ...env, ...extra },
    encoding: "utf8",
  });
  assert.ifError(child.error);
  return child;
}

function discover(t, payload) {
  const root = fixture(t);
  mkdirSync(join(root, "scripts"));
  // Replace only the external inventory command's output. The workflow's
  // actual shell and validation/output-producing JavaScript execute unchanged.
  writeFileSync(
    join(root, "scripts/ci-suite-inventory.mjs"),
    `console.log(${JSON.stringify(JSON.stringify(payload))});\n`,
  );
  const output = join(root, "output");
  writeFileSync(output, "");
  const child = shell(inventoryStep.run, root, { GITHUB_OUTPUT: output });
  return { ...child, output: readFileSync(output, "utf8") };
}

const workspace = { id: "rust:workspace", kind: "rust", profile: "full" };
const consoleSuite = { id: "package:web/company-console", kind: "package", profile: "full" };
const payload = (entries, unassignedJavaScriptTests = []) => ({
  suites: entries,
  unassignedJavaScriptTests,
  profiles: { scenario: [] },
  gaps: [],
});

const matrixPayload = (entries) => payload([...entries, workspace, consoleSuite]);

test("script tests get verified ripgrep before setup finishes", (t) => {
  const index = suiteSteps.findIndex((step) => step.id === "scripts_ripgrep");
  assert.ok(index >= 0 && index < prepareIndex, "provision rg before preparing the scripts suite");
  const step = suiteSteps[index];
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:scripts" } } }), true);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:console-orphans" } } }), false);
  assert.equal(step["continue-on-error"], undefined);
  assert.match(step.run, /tar -xzf[\s\S]+rg" --version[\s\S]+GITHUB_PATH/);

  const root = fixture(t);
  const path = join(root, "path");
  writeFileSync(path, "");
  writeFileSync(join(root, "curl"), "#!/bin/sh\necho corrupted\n", { mode: 0o755 });
  const result = shell(step.run, root, {
    PATH: `${root}:${env.PATH}`,
    RUNNER_TEMP: root,
    RUNNER_ARCH: "X64",
    GITHUB_PATH: path,
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stdout + result.stderr, /FAILED|checksum did NOT match/i);
  assert.equal(readFileSync(path, "utf8"), "");
});

test("a corrupt Git Bolt download cannot reach release-pin tests", (t) => {
  const index = suiteSteps.findIndex((step) => step.id === "scripts_bolt");
  assert.ok(index >= 0 && index < prepareIndex);
  const step = suiteSteps[index];
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:scripts" } } }), true);
  const root = fixture(t);
  const path = join(root, "path");
  writeFileSync(path, "");
  writeFileSync(join(root, "curl"), "#!/bin/sh\necho corrupted\n", { mode: 0o755 });
  for (const arch of ["X64", "ARM64"]) {
    const child = shell(step.run, root, {
      PATH: `${root}:${env.PATH}`,
      RUNNER_TEMP: root,
      RUNNER_ARCH: arch,
      GITHUB_PATH: path,
    });
    assert.notEqual(child.status, 0);
    assert.match(child.stdout + child.stderr, /FAILED|checksum did NOT match/i);
    assert.equal(readFileSync(path, "utf8"), "");
  }
});

test("desktop suites fetch public pinned inputs with the read-only job token", () => {
  const index = suiteSteps.findIndex((step) => step.uses === "./.github/actions/desktop-source");
  assert.ok(index >= 0 && index < prepareIndex);
  const step = suiteSteps[index];
  assert.equal(step.with.token, "${{ github.token }}");
  assert.equal((suites.permissions ?? workflow.permissions).contents, "read");
  const required = [
    "node:console-orphans",
    "node:scripts",
    "package:web/company-console",
    "package:integrations/company-os-openui",
  ];
  for (const id of [...required, "rust:workspace", "python:scripts"]) {
    assert.equal(
      evaluate(step.if, {
        matrix: { suite: { id } },
        contains: (items, value) => items.includes(value),
        fromJSON: JSON.parse,
      }),
      required.includes(id),
    );
  }
});

test("main, merge queue and PR events reach the complete inventory without path selection", () => {
  for (const event of ["pull_request", "push", "merge_group"]) {
    assert.ok(Object.hasOwn(workflow.on, event), `${event} must start validation`);
    const trigger = workflow.on[event] ?? {};
    assert.equal(trigger.paths, undefined, `${event} cannot omit changed inputs`);
    assert.equal(trigger["paths-ignore"], undefined);
    if (event === "push") assert.ok(trigger.branches.includes("main"));
  }
  assert.equal(inventory.if, undefined, "inventory must run on every workflow event");
  assert.equal(suites.if, undefined, "every inventory matrix entry must run");
  assert.equal(rustWorkspace.if, undefined, "workspace must run on every workflow event");
  assert.equal(liveConsole.if, undefined, "live Console must run on every workflow event");
  for (const job of Object.values(workflow.jobs)) {
    assert.ok(job["continue-on-error"] === undefined || job["continue-on-error"] === false);
    for (const step of job.steps ?? []) {
      assert.ok(step["continue-on-error"] === undefined || step["continue-on-error"] === false);
      assert.doesNotMatch(
        step.run ?? "",
        /ci-select-tests|--changed\b|--affected\b|--test-name-pattern/,
      );
    }
  }
});

test("the actual inventory shell includes every full profile entry and drives the matrix", (t) => {
  const full = [
    { id: "node:a", profile: "full" },
    { id: "rust:b", profile: "full" },
  ];
  const discovered = discover(
    t,
    matrixPayload([...full, { id: "scenario:c", profile: "scenario" }]),
  );
  assert.equal(discovered.status, 0, discovered.stderr);
  const emitted = Object.fromEntries(
    [...discovered.output.matchAll(/^(\w+)=(.*)$/gm)].map(([, name, value]) => [name, value]),
  );
  const outputs = Object.fromEntries(
    Object.entries(inventory.outputs).map(([name, expression]) => [
      name,
      evaluate(expression, { steps: { inventory: { outputs: emitted } } }),
    ]),
  );
  const matrixFor = (job) =>
    evaluate(job.strategy.matrix.suite, {
      needs: { inventory: { outputs } },
      fromJSON: JSON.parse,
    });
  assert.deepEqual(matrixFor(suites), full);
  assert.deepEqual(matrixFor(rustWorkspace), [workspace]);
  assert.deepEqual(JSON.parse(outputs.console), [consoleSuite]);
  assert.deepEqual(matrixFor(liveConsole), [consoleSuite]);
  assert.equal(rustWorkspace.needs, "inventory");
  assert.deepEqual(suites.needs, ["inventory", "admission-console", "console-renderer"]);
  assert.deepEqual(liveConsole.needs, suites.needs);
  const producer = workflow.jobs["admission-console"];
  assert.equal(producer.if, undefined);
  assert.ok(
    producer.steps.some((step) =>
      step.run?.includes("cargo build --locked --bin hsm_console --features ollama-provider"),
    ),
  );
  assert.equal(
    suites.strategy["fail-fast"],
    false,
    "one failed suite must not cancel sibling evidence",
  );
});

test("inventory rejects missing, duplicated or scenario-only dedicated jobs and invalid suites", (t) => {
  const standard = { id: "node:a", profile: "full" };
  for (const input of [
    payload([]),
    payload([standard]),
    payload([standard, consoleSuite]),
    payload([standard, consoleSuite, { ...workspace, profile: "scenario" }]),
    payload([standard, consoleSuite, workspace, workspace]),
    payload([standard, consoleSuite, { ...workspace, kind: "node" }]),
    payload([standard, workspace]),
    payload([standard, workspace, { ...consoleSuite, profile: "scenario" }]),
    payload([standard, workspace, consoleSuite, consoleSuite]),
    payload([standard, workspace, { ...consoleSuite, kind: "node" }]),
    matrixPayload([{ id: "scenario:a", profile: "scenario" }]),
    payload([standard, workspace, consoleSuite], ["web/lost.test.mjs"]),
  ]) {
    const child = discover(t, input);
    assert.notEqual(child.status, 0, child.stdout + child.stderr);
    assert.equal(child.output, "", "invalid inventory cannot produce a successful matrix output");
  }
});

test("the final gate and repair evidence wait for both dedicated jobs and the ordinary suites", (t) => {
  const required = ["inventory", "live-console", "rust-workspace", "suites"];
  assert.deepEqual([...gate.needs].sort(), required);
  assert.deepEqual([...workflow.jobs["repair-evidence"].needs].sort(), required);
  for (const status of ["success", "failure", "cancelled"]) {
    assert.equal(
      evaluate(gate.if, {
        always: () => true,
        success: () => status === "success",
        failure: () => status === "failure",
        cancelled: () => status === "cancelled",
      }),
      true,
      `gate must run after ${status}`,
    );
  }
  const root = fixture(t);
  const statuses = ["success", "failure", "cancelled", "skipped", ""];
  function checkGate(first, second, rust, live) {
    const needs = {
      inventory: { result: first },
      suites: { result: second },
      "rust-workspace": { result: rust },
      "live-console": { result: live },
    };
    const values = Object.fromEntries(
      Object.entries(gate.env).map(([key, value]) => [key, evaluate(value, { needs })]),
    );
    assert.equal(values.CONSOLE_RESULT, live);
    const child = shell(gate.steps.map((step) => step.run).join("\n"), root, values);
    assert.equal(
      child.status === 0,
      [first, second, rust, live].every((status) => status === "success"),
      `${first}/${second}/${rust}/${live}`,
    );
  }
  for (const first of statuses) {
    for (const second of statuses) checkGate(first, second, "success", "success");
    checkGate("success", "success", first, "success");
    checkGate("success", "success", "success", first);
  }
});

test("the dedicated workspace reports timing and propagates build and test failures", (t) => {
  assert.equal(rustWorkspace["timeout-minutes"], 4);
  assert.deepEqual(rustWorkspace.steps, suiteSteps);
  assert.deepEqual(rustWorkspace.services, suites.services);
  const context = {
    github: { event_name: "pull_request", job: "rust-workspace" },
    matrix: { suite: { ...workspace, suffix: "" } },
    strategy: { "job-index": 0 },
  };
  const name = template(rustWorkspace.name, context);
  assert.equal(name, "full / rust:workspace");
  assert.equal(template(suiteSteps[0].env.CI_JOB_NAME, context), name);
  const prereqs = suiteSteps.findIndex((step) =>
    step.run?.includes("ci-rust-workspace-prereqs.sh"),
  );
  const build = suiteSteps.findIndex((step) => step.run?.includes("--phase build"));
  assert.ok(prereqs >= 0 && prereqs < build && build < runIndex);
  assert.equal(evaluate(suiteSteps[prereqs].if, context), true);
  assert.equal(
    evaluate(suiteSteps[prereqs].if, { matrix: { suite: { id: "node:scripts" } } }),
    false,
  );
  const bunStep = suiteSteps.find((step) => step.uses?.startsWith("oven-sh/setup-bun@"));
  assert.equal(evaluate(bunStep.if, context), true);
  const modelStep = suiteSteps.find((step) => step.id === "agent-chat-model");
  assert.equal(evaluate(modelStep.if, context), true);
  assert.match(modelStep.run, /HSM_APPLICATION_CHAT_OLLAMA_MODEL=qwen2.5:0.5b/);
  assert.match(
    suiteSteps[runIndex].run,
    /launcher=\(bash scripts\/ci-rust-workspace-executor\.sh\)/,
  );
  const root = fixture(t);
  mkdirSync(join(root, "scripts"));
  writeFileSync(join(root, "scripts/ci-rust-workspace-executor.sh"), 'exec "$@"\n');
  writeFileSync(join(root, "node"), '#!/bin/bash\necho "$*"\nexit 42\n', { mode: 0o755 });
  for (const [index, args] of [
    [build, "ci-prepare-suite.mjs --suite rust:workspace --phase build"],
    [runIndex, "ci-suite-inventory.mjs run --suite rust:workspace"],
  ]) {
    assert.equal(suiteSteps[index].if, undefined);
    const child = shell(template(suiteSteps[index].run, context), root, {
      PATH: root + ":" + env.PATH,
      GITHUB_JOB: "rust-workspace",
    });
    assert.equal(child.status, 42, child.stderr);
    const seconds = index === build ? 150 : 60;
    assert.ok(
      child.stdout.startsWith(`scripts/ci-budget.mjs --seconds ${seconds} --label `),
      child.stdout,
    );
    assert.ok(child.stdout.trim().endsWith("-- node scripts/" + args), child.stdout);
  }
  const timing = suiteSteps.find((step) => step.with?.path === "timings.jsonl");
  assert.equal(template(timing.with.name, context), "timings-rust-workspace");
  assert.equal(evaluate(timing.if, { always: () => true }), true);
});

test("the live Console keeps admission, reports timing and propagates build and test failures", (t) => {
  assert.equal(liveConsole["timeout-minutes"], 4);
  assert.deepEqual(liveConsole.steps, suiteSteps);
  assert.deepEqual(liveConsole.services, suites.services);
  assert.deepEqual(liveConsole.env, suites.env);
  const root = fixture(t);
  mkdirSync(join(root, "scripts"));
  writeFileSync(
    join(root, "scripts/check-committed-tree-starts.sh"),
    'set -eu\ntest "$HSM_ADMISSION_CHAT_ONLY" = 1\ntest "$1 $2" = "HEAD --console-admission"\nshift 2\nexec "$@"\n',
  );
  writeFileSync(join(root, "node"), '#!/bin/bash\necho "$*"\nexit 42\n', { mode: 0o755 });
  const build = suiteSteps.findIndex((step) => step.run?.includes("--phase build"));
  const timing = suiteSteps.find((step) => step.with?.path === "timings.jsonl");
  assert.ok(build >= 0 && build < runIndex);
  assert.equal(evaluate(timing.if, { always: () => true }), true);
  for (const event_name of ["pull_request", "push", "merge_group"]) {
    const context = {
      github: { event_name, job: "live-console" },
      matrix: { suite: { ...consoleSuite, suffix: "" } },
      strategy: { "job-index": 0 },
    };
    const name = template(liveConsole.name, context);
    assert.equal(name, "full / package:web/company-console");
    assert.equal(template(suiteSteps[0].env.CI_JOB_NAME, context), name);
    assert.equal(template(timing.with.name, context), "timings-live-console");
    for (const [index, seconds, args] of [
      [build, 150, `ci-prepare-suite.mjs --suite ${consoleSuite.id} --phase build`],
      [
        runIndex,
        event_name === "pull_request" ? 60 : 150,
        `ci-suite-inventory.mjs run --suite ${consoleSuite.id}`,
      ],
    ]) {
      assert.equal(suiteSteps[index].if, undefined);
      const child = shell(template(suiteSteps[index].run, context), root, {
        PATH: root + ":" + env.PATH,
        GITHUB_JOB: "live-console",
      });
      assert.equal(child.status, 42, child.stderr);
      const label = index === build ? "build" : consoleSuite.id;
      assert.equal(
        child.stdout.trim(),
        `scripts/ci-budget.mjs --seconds ${seconds} --label ${label} -- node scripts/${args}`,
      );
    }
  }
});

test("complete setup is under 60 seconds, tests have PR/full budgets and the job stays at four minutes", (t) => {
  assert.equal(suites["timeout-minutes"], 4);
  assert.ok(prepareIndex >= 0 && runIndex > prepareIndex);
  assert.equal(suiteSteps[prepareIndex].if, undefined);
  assert.match(suiteSteps[prepareIndex].run, /--phase setup\b/);
  assert.match(suiteSteps[prepareIndex].run, /ci-budget\.mjs --seconds 30\b/);
  const seconds = suiteSteps[runIndex].run.match(/ci-budget\.mjs --seconds (.*?) --label/)?.[1];
  assert.ok(seconds, "the actual suite runner needs an explicit execution budget");
  for (const [event_name, expected] of [
    ["pull_request", 60],
    ["push", 150],
    ["merge_group", 150],
  ]) {
    assert.equal(
      Number(
        evaluate(seconds.replace(/^(["'])(.*)\1$/, "$2"), {
          matrix: { suite: { id: "node:scripts" } },
          github: { event_name },
        }),
      ),
      expected,
      `${event_name}: wrong test execution budget`,
    );
  }
  assert.equal(
    suiteSteps[runIndex].if,
    undefined,
    "suite execution cannot be conditionally omitted",
  );
  const start = suiteSteps.findIndex((step) => /CI_SETUP_STARTED=/.test(step.run ?? ""));
  const complete = suiteSteps.findIndex((step) => /Complete setup:/.test(step.run ?? ""));
  const builds = suiteSteps
    .map((step, index) => (/--phase build\b|\bbun run build\b/.test(step.run ?? "") ? index : -1))
    .filter((index) => index >= 0);
  const verify = suiteSteps.findIndex((step) =>
    /ci-prepare-suite\.mjs.*--phase verify\b/.test(step.run ?? ""),
  );
  assert.equal(start, 0, "clock must include checkout and all setup actions");
  assert.ok(complete > prepareIndex && complete < runIndex);
  assert.ok(
    builds.length &&
      builds.every((index) => complete < index && index < verify) &&
      verify < runIndex,
    "setup ends before builds; artifact verification follows build and precedes tests",
  );
  assert.equal(suiteSteps[start].if, undefined);
  assert.equal(suiteSteps[complete].if, undefined);
  const root = fixture(t);
  const bin = join(root, "bin");
  mkdirSync(bin);
  writeFileSync(join(bin, "date"), "#!/bin/sh\nprintf '1000\\n'\n");
  chmodSync(join(bin, "date"), 0o755);
  const fetchFixture = join(root, "github-jobs-fixture.mjs");
  writeFileSync(
    fetchFixture,
    `
import assert from "node:assert/strict";
import { appendFileSync } from "node:fs";
globalThis.fetch = async (url, options) => {
  appendFileSync(process.env.CI_CLOCK_CALL_FILE, "fetch\\n");
  const base = "https://github-api-fixture.invalid/repos/fixture/repo/actions/runs/4294967301/attempts/1/jobs?per_page=100";
  if (process.env.CI_CLOCK_PAGES) {
    if (String(url) === base) return { ok: true, json: async () => ({
      total_count: 101, jobs: Array.from({ length: 100 }, (_, i) => ({ id: i, name: "other" }))
    }) };
    assert.equal(String(url), base + "&page=2");
    const last = { id: 100, name: "full / node:console-orphans", status: "in_progress", started_at: "1970-01-01T00:16:40.000Z" };
    return { ok: true, json: async () => ({ total_count: 101, jobs: process.env.CI_CLOCK_PAGES === "complete" ? [last] : [] }) };
  }
  assert.equal(String(url), base);
  assert.equal(options.headers.Authorization, "Bearer fixture");
  if (process.env.CI_CLOCK_BAD_RESPONSE) return { ok: false, status: 503 };
  const matching = { name: "full / node:console-orphans", status: "in_progress", started_at: "1970-01-01T00:16:40.000Z" };
  if (process.env.CI_CLOCK_INVALID_TIME) matching.started_at = "not a timestamp";
  const jobs = [
    { name: "full / node:other", status: "in_progress", started_at: "1970-01-01T00:00:01.000Z" },
    { ...matching, status: "queued", started_at: "1970-01-01T00:00:02.000Z" },
    matching
  ];
  if (process.env.CI_CLOCK_DUPLICATE) jobs.push(matching);
  return { ok: true, json: async () => ({ jobs: process.env.CI_CLOCK_MISSING ? [] : jobs }) };
};\n`,
  );
  const clockEnv = {
    PATH: `${bin}:${env.PATH}`,
    GITHUB_ENV: join(root, "environment"),
    NODE_OPTIONS: `--import ${pathToFileURL(fetchFixture).href}`,
    GH_TOKEN: "fixture",
    GITHUB_API_URL: "https://github-api-fixture.invalid",
    GITHUB_REPOSITORY: "fixture/repo",
    GITHUB_RUN_ID: "4294967301",
    GITHUB_RUN_ATTEMPT: "1",
    GITHUB_JOB: "suites",
    CI_JOB_NAME: "full / node:console-orphans",
    CI_CLOCK_CALL_FILE: join(root, "clock-calls"),
  };
  assert.equal(
    workflow.permissions.actions,
    "read",
    "the job-start clock requires GitHub Jobs API read permission",
  );
  const setupClock = shell(suiteSteps[start].run, root, clockEnv);
  assert.equal(setupClock.status, 0, setupClock.stderr);
  assert.match(readFileSync(clockEnv.GITHUB_ENV, "utf8"), /^CI_SETUP_STARTED=1000$/m);
  assert.match(readFileSync(clockEnv.GITHUB_ENV, "utf8"), /^CI_TEST_SEED=5$/m);
  for (const failure of [
    "CI_CLOCK_BAD_RESPONSE",
    "CI_CLOCK_INVALID_TIME",
    "CI_CLOCK_DUPLICATE",
    "CI_CLOCK_MISSING",
  ]) {
    writeFileSync(clockEnv.CI_CLOCK_CALL_FILE, "");
    const badClock = shell(suiteSteps[start].run, root, { ...clockEnv, [failure]: "1" });
    assert.notEqual(badClock.status, 0, `${failure}: cannot fabricate a start timestamp`);
    assert.equal(
      readFileSync(clockEnv.CI_CLOCK_CALL_FILE, "utf8"),
      "fetch\n",
      `${failure}: job clock cannot retry`,
    );
  }
  for (const page of ["complete", "truncated"]) {
    writeFileSync(clockEnv.CI_CLOCK_CALL_FILE, "");
    const result = shell(suiteSteps[start].run, root, { ...clockEnv, CI_CLOCK_PAGES: page });
    assert.equal(result.status === 0, page === "complete", result.stderr);
    assert.equal(readFileSync(clockEnv.CI_CLOCK_CALL_FILE, "utf8"), "fetch\nfetch\n");
  }
  for (const elapsed of [59, 60, 61]) {
    const child = shell(suiteSteps[complete].run, root, {
      ...clockEnv,
      CI_SETUP_STARTED: String(1000 - elapsed),
    });
    assert.equal(child.status === 0, elapsed < 60, `setup elapsed=${elapsed}`);
  }
  const runningStart = suiteSteps.findIndex((step) => /CI_RUNNING_STARTED=/.test(step.run ?? ""));
  const runningEnd = suiteSteps.findIndex((step) => /Complete running:/.test(step.run ?? ""));
  assert.ok(
    complete < runningStart &&
      builds.every((index) => runningStart < index) &&
      runIndex < runningEnd,
    "total running clock must cover build, artifact preparation and tests",
  );
  assert.equal(suiteSteps[runningStart].if, undefined);
  assert.equal(suiteSteps[runningEnd].if, undefined);
  const runningClock = shell(suiteSteps[runningStart].run, root, clockEnv);
  assert.equal(runningClock.status, 0, runningClock.stderr);
  assert.match(readFileSync(clockEnv.GITHUB_ENV, "utf8"), /^CI_RUNNING_STARTED=1000$/m);
  for (const elapsed of [149, 150, 151]) {
    const child = shell(suiteSteps[runningEnd].run, root, {
      ...clockEnv,
      CI_RUNNING_STARTED: String(1000 - elapsed),
    });
    assert.equal(child.status === 0, elapsed < 150, `total running elapsed=${elapsed}`);
  }

  for (const [index, clock, limit] of [
    [complete, "CI_SETUP_STARTED", 60],
    [runningEnd, "CI_RUNNING_STARTED", 150],
  ]) {
    for (const elapsed of [limit - 1, limit, limit + 1]) {
      for (const job of ["rust-workspace", "live-console"]) {
        const child = shell(suiteSteps[index].run, root, {
          ...clockEnv,
          GITHUB_JOB: job,
          [clock]: String(1000 - elapsed),
        });
        assert.equal(
          child.status === 0,
          elapsed < limit,
          `${job} reports ${clock} elapsed=${elapsed}`,
        );
        assert.ok(child.stdout.includes(`${elapsed}s / ${limit}s`), child.stdout);
      }
      const ordinary = shell(suiteSteps[index].run, root, {
        ...clockEnv,
        GITHUB_JOB: "suites",
        [clock]: String(1000 - elapsed),
      });
      assert.equal(ordinary.status === 0, elapsed < limit, `ordinary ${clock} elapsed=${elapsed}`);
    }
  }
});

test("dedicated timing summaries retain failed exits and report missing phases without fabricating passes", (t) => {
  const root = fixture(t);
  const report = suiteSteps.find(
    (step) => step.name === "Report dedicated suite timing and enforced limits",
  );
  const enabled = (suite) => evaluate(report.if, { always: () => true, matrix: { suite } });
  assert.equal(enabled(workspace), true);
  assert.equal(enabled(consoleSuite), true);
  assert.equal(enabled({ id: "node:scripts" }), false);
  const summary = join(root, "summary");
  const timings = join(root, "timings.jsonl");
  const run = (event, suite) => {
    writeFileSync(summary, "");
    const child = shell(report.run, root, {
      GITHUB_EVENT_NAME: event,
      GITHUB_STEP_SUMMARY: summary,
      CI_TIMING_FILE: timings,
      CI_TIMING_SUITE: suite && evaluate(report.env.CI_TIMING_SUITE, { matrix: { suite } }),
      CI_SETUP_STARTED: "720",
      CI_RUNNING_STARTED: "800",
    });
    assert.equal(child.status, 0, child.stderr);
    return readFileSync(summary, "utf8");
  };
  assert.match(run("push"), /Tests \| unavailable \| 150/);
  assert.match(run("push", consoleSuite), /Tests \| unavailable \| 150/);
  writeFileSync(
    timings,
    [
      JSON.stringify({ label: "build", elapsed: 450, exit: 0 }),
      JSON.stringify({ label: "rust:workspace", elapsed: 6300, exit: 42 }),
      JSON.stringify({ label: consoleSuite.id, elapsed: 92, exit: 17 }),
    ].join("\n"),
  );
  const result = run("pull_request", workspace);
  assert.match(
    run("pull_request"),
    /Tests \| 6300\.00 \| 60 \| 42/,
    "Rust is the default diagnostic suite",
  );
  assert.match(result, /Rust workspace performance/);
  assert.match(result, /four-minute deadline/);
  assert.match(result, /Setup \| 80\.00 \| 60/);
  assert.match(result, /Build \| 450\.00 \| 150 \| 0/);
  assert.match(result, /Tests \| 6300\.00 \| 60 \| 42/);
  const live = run("pull_request", consoleSuite);
  assert.match(live, /Live Console performance/);
  assert.match(live, /four-minute deadline/);
  assert.match(live, /Tests \| 92\.00 \| 60 \| 17/);
});

test("dependency caches save complete prepared modules before tests and PRs only restore", () => {
  const restoreIndex = suiteSteps.findIndex((step) =>
    step.uses?.startsWith("actions/cache/restore@"),
  );
  const saveIndex = suiteSteps.findIndex((step) => step.uses?.startsWith("actions/cache/save@"));
  assert.ok(
    restoreIndex >= 0 &&
      restoreIndex < prepareIndex &&
      prepareIndex < saveIndex &&
      saveIndex < runIndex,
  );
  const buildIndex = suiteSteps.findIndex((step) =>
    /--phase build\b|\bbun run build\b/.test(step.run ?? ""),
  );
  assert.ok(
    saveIndex < buildIndex,
    "cache complete setup before build outputs can enter the payload",
  );
  const restore = suiteSteps[restoreIndex];
  const save = suiteSteps[saveIndex];
  assert.match(restore.with.path, /^\*\*\/node_modules$/m);
  assert.equal(save.with.path, restore.with.path);
  for (const [event_name, ref, hit, expected] of [
    ["push", "refs/heads/main", "false", true],
    ["push", "refs/heads/main", "", true],
    ["push", "refs/heads/main", "true", false],
    ["pull_request", "refs/pull/1/merge", "false", false],
    ["merge_group", "refs/heads/gh-readonly-queue/main/pr-1", "false", false],
    ["push", "refs/heads/feature", "false", false],
  ]) {
    const steps = {
      dependencies: { outputs: { "cache-hit": hit, "cache-primary-key": "restored-key" } },
    };
    for (const prepared of [true, false]) {
      const explicitStatus = /\b(?:success|failure|cancelled|always)\(/.test(save.if);
      const allowed =
        evaluate(save.if, {
          github: { event_name, ref },
          steps,
          success: () => prepared,
          failure: () => !prepared,
          cancelled: () => false,
          always: () => true,
        }) &&
        (explicitStatus || prepared);
      assert.equal(
        allowed,
        expected && prepared,
        `${event_name} prepared=${prepared}: refuse partial payload saves`,
      );
    }
    assert.equal(evaluate(save.with.key, { steps }), "restored-key");
  }
  const key = restore.with.key;
  const configuredNode = suiteSteps.find((step) => step.uses?.startsWith("actions/setup-node@"));
  const configuredBun = suiteSteps.find((step) => step.uses?.startsWith("oven-sh/setup-bun@"));
  assert.ok(configuredNode && configuredBun, "suite needs pinned Node and Bun setup");
  assert.ok(key.includes(`node${configuredNode.with["node-version"]}`));
  const bunVersion = readFileSync(
    new URL(`../${configuredBun.with["bun-version-file"]}`, import.meta.url),
    "utf8",
  ).trim();
  assert.ok(key.includes(`bun${bunVersion}`), "Bun upgrades must change dependency cache keys");
  const keys = [];
  const lockInputs = new Set();
  for (const [os, arch, id, lock] of [
    ["Linux", "X64", "node:a", "a"],
    ["Linux", "ARM64", "node:a", "a"],
    ["macOS", "X64", "node:a", "a"],
    ["Linux", "X64", "node:b", "a"],
    ["Linux", "X64", "node:a", "b"],
  ]) {
    keys.push(
      template(key, {
        runner: { os, arch },
        matrix: { suite: { id } },
        hashFiles: (...patterns) => {
          for (const pattern of patterns) lockInputs.add(pattern);
          return lock;
        },
      }),
    );
  }
  assert.equal(
    new Set(keys).size,
    keys.length,
    "platform, CPU, suite and lock payloads must not collide",
  );
  for (const lock of [
    "**/package.json",
    "**/package-lock.json",
    "**/bun.lock",
    "**/requirements*.txt",
  ])
    assert.ok(lockInputs.has(lock), lock);
});

test("Node suites report skips as failures and randomize order; each Rust matrix job owns its database", () => {
  const nodeOptions = suiteSteps[runIndex].env.NODE_OPTIONS;
  assert.match(nodeOptions, /--test-reporter=.*ci-no-skips-reporter\.mjs/);
  assert.match(nodeOptions, /--test-randomize\b/);
  const postgres = suites.services.postgres;
  for (const kind of ["rust", "node", "python", "package"]) {
    const image = evaluate(postgres.image, { matrix: { suite: { kind } } });
    assert.equal(Boolean(image), kind === "rust", `${kind} service allocation`);
    if (kind === "rust") assert.match(image, /^pgvector\/pgvector:/);
  }
  for (const key of ["DATABASE_URL", "HSM_COMPANY_OS_DATABASE_URL"]) {
    assert.equal(
      new URL(suites.env[key]).hostname,
      "127.0.0.1",
      "database must belong to this matrix job's service",
    );
  }
  assert.equal(postgres.env.POSTGRES_DB, new URL(suites.env.DATABASE_URL).pathname.slice(1));
});

test("dependency-free Node jobs avoid Bun setup while the executor still gets Bun", () => {
  const bun = suiteSteps.find((step) => step.uses?.startsWith("oven-sh/setup-bun@"));
  for (const [id, cacheDependencies] of [
    ["node:web/research/sources/yahoo-chart", false],
    ["node:services/executor/seatbelt", true],
    ["node:scripts", true],
  ]) {
    const suite = { id, kind: "node", runner: "node", cacheDependencies };
    assert.equal(evaluate(bun.if ?? "true", { matrix: { suite } }), cacheDependencies, id);
  }
});

test("the compressed-rollout suite runs with stdlib zstd and no Python lane downloads Bun", () => {
  const python = suiteSteps.find((step) => step.uses?.startsWith("actions/setup-python@"));
  const bun = suiteSteps.find((step) => step.uses?.startsWith("oven-sh/setup-bun@"));
  for (const [id, version] of [
    ["python:tests:unittest", "3.14"],
    ["python:scripts:unittest", "3.12"],
  ]) {
    const context = { matrix: { suite: { kind: "python", id } } };
    assert.equal(evaluate(python.if, context), true);
    assert.equal(template(python.with["python-version"], context), version);
    assert.equal(evaluate(bun.if ?? "true", context), false);
  }
  assert.equal(
    evaluate(bun.if ?? "true", { matrix: { suite: { kind: "package", runner: "bun" } } }),
    true,
  );
});

test("cache restore consumes the suite digest and never uploads an empty dependency tree", () => {
  const restore = suiteSteps.find((step) => step.id === "dependencies");
  const save = suiteSteps.find((step) => step.uses?.startsWith("actions/cache/save@"));
  const matrix = {
    suite: { id: "node:scripts", dependencyDigest: "scoped", cacheDependencies: true },
  };
  assert.equal(evaluate(restore.if ?? "true", { matrix }), true);
  const key = template(restore.with.key, {
    matrix,
    runner: { os: "Linux", arch: "X64" },
    hashFiles: () => "unrelated",
  });
  assert.ok(key.endsWith("-scoped"), key);
  matrix.suite.cacheDependencies = false;
  assert.equal(evaluate(restore.if ?? "true", { matrix }), false);
  const github = { event_name: "push", ref: "refs/heads/main" };
  const steps = { dependencies: { outputs: { "cache-primary-key": "", "cache-hit": "" } } };
  assert.equal(evaluate(save.if, { github, steps }), false);
});

test("Rust checkout keeps the workspace and inventory without historical captures", (t) => {
  const root = fixture(t);
  const checkout = suiteSteps.find((step) => step.uses?.startsWith("actions/checkout@")).with;
  const paths = template(checkout["sparse-checkout"], {
    matrix: { suite: { id: "rust:workspace" } },
    env: suites.env,
  });
  const result = shell(
    `
    git init -q
    mkdir -p src dogfood-output/screenshots tasks/session-integration-recovery-01a134ae/human-inventory
    touch src/lib.rs Cargo.toml dogfood-output/screenshots/view.png
    touch tasks/session-integration-recovery-01a134ae/human-inventory/{copy.rs,check.test.mjs,package.json}
    git add -- Cargo.toml src dogfood-output tasks
    git -c user.name=Fixture -c user.email=fixture@example.org commit -qm initial
    printf '%s' "$PATTERNS" | git sparse-checkout set --no-cone --stdin
    test -f Cargo.toml && test -f src/lib.rs || exit 1
    test ! -f dogfood-output/screenshots/view.png
    cd tasks/session-integration-recovery-01a134ae/human-inventory
    test ! -f copy.rs
    test -f check.test.mjs
    test -f package.json
  `,
    root,
    { PATTERNS: paths },
  );
  assert.equal(result.status, 0, result.stderr);
});

test("matrix checkout avoids ad audio while retaining tracked tests and all history", (t) => {
  const root = fixture(t);
  const checkout = suiteSteps.find((step) => step.uses?.startsWith("actions/checkout@")).with;
  const paths = template(checkout["sparse-checkout"], {
    matrix: { suite: { id: "node:scripts" } },
    env: suites.env,
  });
  assert.ok(paths);
  assert.equal(checkout["sparse-checkout-cone-mode"], false);
  const result = shell(
    `
   git init -q
   mkdir -p web/remotion-company-console-ad/public/v3
   touch web/remotion-company-console-ad/public/v3/voice.wav web/remotion-company-console-ad/public/v3/play.test.mjs fixture.wav
   git add -- fixture.wav web/remotion-company-console-ad
   git -c user.name=Fixture -c user.email=fixture@example.org commit -qm initial
   printf '%s' "$PATTERNS" |git sparse-checkout set --no-cone --stdin
   test ! -f web/remotion-company-console-ad/public/v3/voice.wav
   test -f web/remotion-company-console-ad/public/v3/play.test.mjs
   test -f fixture.wav
   test "$(git ls-files |wc -l)" -eq 3
 `,
    root,
    { PATTERNS: paths },
  );
  assert.equal(result.status, 0, result.stderr);
});

test("Yahoo Chart checks out its implementation and the suite inventory without unrelated sources", (t) => {
  const checkout = suiteSteps.find((step) => step.uses?.startsWith("actions/checkout@")).with;
  const paths = template(checkout["sparse-checkout"], {
    matrix: { suite: { id: "node:web/research/sources/yahoo-chart" } },
    env: suites.env,
  });
  const result = shell(
    `
    git init -q
    mkdir -p web/research/sources/yahoo-chart scripts src
    touch web/research/sources/yahoo-chart/{yahoo-chart.mjs,contract.test.mjs,manifest.json}
    touch scripts/{ci-suite-inventory.mjs,other.test.mjs} src/unrelated.rs
    git add -- web scripts src
    git -c user.name=Fixture -c user.email=fixture@example.org commit -qm initial
    printf '%s' "$PATTERNS" | git sparse-checkout set --no-cone --stdin
    git ls-files --error-unmatch src/unrelated.rs
    test ! -f src/unrelated.rs
    for file in $(git ls-files web scripts); do test -f "$file"; done
    `,
    fixture(t),
    { PATTERNS: paths },
  );
  assert.equal(result.status, 0, result.stderr);
});

test("native checkout retains inventory inputs and executor code without unrelated binaries", (t) => {
  const checkout = suiteSteps.find((step) => step.uses?.startsWith("actions/checkout@")).with;
  const paths = template(checkout["sparse-checkout"], {
    matrix: { suite: { id: "node:services/executor/seatbelt" } },
    env: suites.env,
  });
  const result = shell(
    `
   git init -q
   mkdir -p services/executor/src scripts web/other
   touch .bun-version services/executor/src/index.ts scripts/ci-budget.mjs scripts/console-orphan-tests.mjs web/other/video.mp4
   touch web/other/{test_sample.py,unit.spec.ts,unit.test.mjs,package.json,bun.lock,package-lock.json}
   git add -f .
   git -c user.name=Fixture -c user.email=fixture@example.org commit -qm initial
   printf '%s' "$PATTERNS" |git sparse-checkout set --no-cone --stdin
   test ! -f web/other/video.mp4
   git ls-files --error-unmatch web/other/video.mp4
   for file in $(git ls-files |grep -v video.mp4); do test -f "$file"; done
 `,
    fixture(t),
    { PATTERNS: paths },
  );
  assert.equal(result.status, 0, result.stderr);
});

test("WebKit checkout includes the native sources needed to compile the browser test", () => {
  const checkout = suiteSteps.find((step) => step.uses?.startsWith("actions/checkout@")).with;
  const paths = template(checkout["sparse-checkout"], {
    matrix: { suite: { id: "node:tools/term/web" } },
    env: suites.env,
  });
  assert.ok(paths.split("\n").includes("/tools/term/web/"));
});

test("shared prepared modules require identical install directories and scoped digest", () => {
  const run = spawnSync(process.execPath, ["scripts/ci-suite-inventory.mjs", "list"], {
    cwd: new URL("../", import.meta.url),
    env,
    encoding: "utf8",
  });
  assert.equal(run.status, 0, run.stderr);
  const suites = JSON.parse(run.stdout).suites;
  const key = (suite) =>
    template(suiteSteps.find((step) => step.id === "dependencies").with.key, {
      runner: { os: "Linux", arch: "X64" },
      matrix: { suite },
    });
  const select = (id) => suites.find((s) => s.id === id);
  const app = select("package:web/company-console");
  const other = select("node:skills/anatomy/scripts");
  assert.deepEqual(other.installDirectories, app.installDirectories);
  assert.ok(app.dependencyDigest);
  assert.equal(key(app), key(other));
  assert.notEqual(key(app), key({ ...other, dependencyDigest: "different" }));
  assert.notEqual(key(app), key(select("node:console-orphans")));
});

for (const [app, suite] of [
  ["market", "package:web/market-desk"],
  ["console", "package:web/company-console"],
]) {
  test(`only a failed cold ${suite} setup on main seeds future runs under the exact missed keys`, (t) => {
    const signal = suiteSteps.find((step) => step.id === `cold_${app}`);
    assert.ok(signal, "cold failures need an independent cache producer");
    const ctx = {
      failure: () => true,
      github: { event_name: "push", ref: "refs/heads/main" },
      matrix: { suite: { id: suite } },
      steps: {
        prepare: { outcome: "failure" },
        dependencies: { outputs: { "cache-hit": "" } },
        chromium: { outputs: { "cache-hit": "true" } },
      },
    };
    assert.equal(evaluate(signal.if, ctx), true);
    for (const change of [
      { github: { event_name: "pull_request", ref: "refs/heads/main" } },
      { github: { event_name: "push", ref: "refs/heads/other" } },
      { matrix: { suite: { id: "node:scripts" } } },
      { steps: { ...ctx.steps, prepare: { outcome: "success" } } },
      { steps: { ...ctx.steps, dependencies: ctx.steps.chromium } },
    ])
      assert.equal(evaluate(signal.if, { ...ctx, ...change }), false);
    const root = fixture(t);
    const output = join(root, "out");
    ctx.steps.dependencies.outputs["cache-primary-key"] = "deps";
    ctx.steps.chromium = { outputs: { "cache-primary-key": "pw" } };
    const values = (fields) =>
      Object.fromEntries(Object.entries(fields).map(([key, expr]) => [key, evaluate(expr, ctx)]));
    const child = shell(signal.run, root, { GITHUB_OUTPUT: output, ...values(signal.env) });
    assert.equal(child.status, 0, child.stderr);
    const outputs = Object.fromEntries(
      readFileSync(output, "utf8")
        .trim()
        .split("\n")
        .map((line) => line.split("=")),
    );
    const seed = workflow.jobs[`seed-${app}`];
    ctx.steps.cold_market = ctx.steps.cold_console = { outputs: { modules: "", browser: "" } };
    ctx.steps[`cold_${app}`] = { outputs };
    const owner = app === "console" ? "live-console" : "suites";
    assert.equal(seed.needs, owner);
    const outputsForJob = workflow.jobs[owner].outputs;
    const needs = { [owner]: { outputs: values(outputsForJob) } };
    assert.equal(evaluate(seed.if, { ...ctx, needs }), true);
    assert.equal(
      evaluate(seed.if, {
        ...ctx,
        needs: {
          [owner]: {
            outputs: Object.fromEntries(Object.keys(outputsForJob).map((key) => [key, ""])),
          },
        },
      }),
      false,
    );
    for (const [id, key] of [
      ["dependencies", "deps"],
      ["chromium", "pw"],
    ]) {
      const restore = suiteSteps.find((step) => step.id === id);
      const producer = seed.steps.find((step) => step.id === id);
      assert.equal(template(producer.with.key, { needs }), key);
      assert.equal(producer.with.path, restore.with.path);
      assert.match(producer.uses, /^actions\/cache@/);
    }
    assert.ok(
      seed.steps.at(-1).run.includes(`ci-prepare-suite.mjs --suite ${suite} --phase setup`),
    );
    if (app === "console")
      assert.ok(
        seed.steps.some(
          (step) =>
            step.uses?.startsWith("oven-sh/setup-bun@") &&
            step.with["bun-version-file"] === ".bun-version",
        ),
      );
  });
}

test("workspace overlaps stable Rust with checkout and propagates installer failure before cache", (t) => {
  const start = suiteSteps.findIndex((step) => step.name?.startsWith("Start stable Rust"));
  const checkout = suiteSteps.findIndex((step) => step.uses?.startsWith("actions/checkout@"));
  const finish = suiteSteps.findIndex((step) => step.name?.startsWith("Require completed stable"));
  const cache = suiteSteps.findIndex((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
  assert.ok(0 < start && start < checkout && checkout < finish && finish < cache);
  for (const step of [suiteSteps[start], suiteSteps[finish]]) {
    assert.equal(evaluate(step.if, { matrix: { suite: { id: "rust:workspace" } } }), true);
    assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:scripts" } } }), false);
  }
  for (const code of [0, 42]) {
    const root = fixture(t);
    const file = join(root, "env");
    const env = { GITHUB_ENV: file, RUNNER_TEMP: root, PATH: root + ":" + process.env.PATH };
    const installer = join(root, "rustup");
    writeFileSync(
      installer,
      `#!/bin/bash
if [[ "$1" == default ]]; then touch selected; exit 0; fi
[[ "$*" == "toolchain install stable --profile minimal --no-self-update" ]] || exit 99
exit ${code}
`,
    );
    chmodSync(installer, 0o755);
    writeFileSync(join(root, "rustc"), "#!/bin/sh\ntest -f selected\n");
    chmodSync(join(root, "rustc"), 0o755);
    const launched = shell(suiteSteps[start].run, root, env);
    assert.equal(launched.status, 0, launched.stderr);
    const dir = readFileSync(file, "utf8")
      .trim()
      .replace(/^CI_TOOLCHAIN_DIR=/, "");
    const done = shell(suiteSteps[finish].run, root, { ...env, CI_TOOLCHAIN_DIR: dir });
    assert.equal(done.status === 0, code === 0, done.stderr);
    const exported = readFileSync(file, "utf8");
    assert.doesNotMatch(exported, /^RUST_.*rust-workspace/m);
    if (code === 0) assert.match(exported, /^CARGO_HOME=.+/m);
    assert.equal(readFileSync(join(dir, "result"), "utf8").trim(), String(code));
  }
});

test("workspace Node overlaps checkout and requires the pinned Linux x64 binary", (t) => {
  const launch = suiteSteps.find((step) => step.name?.startsWith("Start pinned Node"));
  const joinNode = suiteSteps.find((step) => step.name?.startsWith("Require pinned Node"));
  const setup = suiteSteps.find((step) => step.uses?.startsWith("actions/setup-node@"));
  const checkout = suiteSteps.findIndex((step) => step.uses?.startsWith("actions/checkout@"));
  assert.ok(launch && joinNode);
  assert.ok(suiteSteps.indexOf(launch) < checkout && checkout < suiteSteps.indexOf(joinNode));
  assert.ok(suiteSteps.indexOf(joinNode) < prepareIndex);
  const version = setup.with["node-version"];
  assert.ok(launch.run.includes("node-v" + version + "-linux-x64.tar.xz"));
  for (const [id, os, arch, parallel] of [
    ["rust:workspace", "Linux", "X64", true],
    ["rust:workspace", "Linux", "ARM64", false],
    ["rust:workspace", "macOS", "X64", false],
    ["node:scripts", "Linux", "X64", false],
  ]) {
    const context = { matrix: { suite: { id } }, runner: { os, arch } };
    assert.equal(evaluate(launch.if, context), parallel);
    assert.equal(evaluate(joinNode.if, context), parallel);
    assert.equal(evaluate(setup.if, context), !parallel);
  }
  for (const fault of ["digest", "version", "none"]) {
    const root = fixture(t);
    const envFile = join(root, "env");
    const pathFile = join(root, "path");
    const env = {
      GITHUB_ENV: envFile,
      GITHUB_PATH: pathFile,
      RUNNER_TEMP: root,
      PATH: root + ":" + process.env.PATH,
    };
    for (const [name, script] of Object.entries({
      curl: "echo archive",
      sha256sum:
        "grep -Eq '^[0-9a-f]{64}  node.tar.xz$' || exit 1\nexit " + (fault === "digest" ? 1 : 0),
      tar: `mkdir bin; printf '#!/bin/sh\\necho v${fault === "version" ? "0" : version}\\n' > bin/node; chmod +x bin/node`,
    })) {
      writeFileSync(join(root, name), "#!/bin/bash\n" + script + "\n", { mode: 0o755 });
    }
    const launched = shell(launch.run, root, env);
    assert.equal(launched.status, 0, launched.stderr);
    const dir = readFileSync(envFile, "utf8")
      .trim()
      .replace(/^CI_NODE_DIR=/, "");
    writeFileSync(pathFile, "");
    const done = shell(joinNode.run, root, { ...env, CI_NODE_DIR: dir });
    assert.equal(done.status === 0, fault === "none", done.stderr);
    assert.equal(readFileSync(pathFile, "utf8").trim(), fault === "none" ? join(dir, "bin") : "");
  }
});

test("only workspace PRs borrow the read-only cognitive dependency cache", (t) => {
  const index = suiteSteps.findIndex((step) => step.uses?.startsWith("Swatinem/rust-cache@"));
  assert.ok(index > 0 && index < prepareIndex);
  const cache = suiteSteps[index];
  const key = (id, event_name) =>
    evaluate(suites.env.CI_RUST_CACHE_KEY, {
      matrix: { suite: { id } },
      github: { event_name },
      format: (template, value) => template.replace("{0}", value),
    });
  assert.equal(cache.with["shared-key"], "${{ env.CI_RUST_CACHE_KEY }}");
  assert.equal(key("rust:workspace", "pull_request"), "cognitive-default");
  // rust-cache hashes job environment names starting with RUST. Checkout
  // filters must not make workspace PRs miss the producer's dependency cache.
  assert.deepEqual(
    Object.keys(suites.env).filter((key) => key.startsWith("RUST")),
    [],
  );
  assert.equal(key("rust:workspace", "push"), "full-rust:workspace");
  for (const id of ["node:scripts:desktop-binding", "package:crates/hsm-agent-bindings"]) {
    assert.equal(key(id, "pull_request"), "full-" + id);
  }
  assert.equal(evaluate(cache.with["save-if"], { github: { ref: "refs/pull/1/merge" } }), false);
  const stack = suiteSteps.findIndex((step) => step.run?.includes("echo 'RUST_MIN_STACK="));
  assert.ok(index < stack && stack < prepareIndex);
  assert.equal(
    evaluate(suiteSteps[stack].if, { env: { CI_RUST_CACHE_KEY: "cognitive-default" } }),
    true,
  );
  const root = fixture(t);
  const file = join(root, "env");
  const result = shell(suiteSteps[stack].run, root, { GITHUB_ENV: file });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(readFileSync(file, "utf8"), "RUST_MIN_STACK=8388608\n");
});

test("the setup clock fetches only this job and validates its identity on every attempt", (t) => {
  const root = fixture(t);
  const step = suiteSteps[0];
  const preload = join(root, "clock.mjs");
  writeFileSync(
    preload,
    `
import assert from "node:assert/strict";
globalThis.fetch = async (url, options) => {
  assert.equal(url, "https://api.github.test/repos/owner/repo/actions/jobs/98765");
  assert.equal(options.headers.Authorization, "Bearer fixture");
  const job = {
    id: 98765, run_id: 55, run_attempt: 2, name: "full / node:scripts",
    status: "in_progress", started_at: "2026-01-01T00:00:00Z"
  };
  return {ok: true, json: async () => ({...job, ...JSON.parse(process.env.CHANGE)})};
};
`,
  );
  const envFile = join(root, "env");
  const execute = (change, cache = "full-node:scripts") =>
    shell(step.run, root, {
      CI_RUST_CACHE_KEY: cache,
      NODE_OPTIONS: "--import " + pathToFileURL(preload).href,
      CI_JOB_ID: "98765",
      GITHUB_RUN_ID: "55",
      GITHUB_RUN_ATTEMPT: "2",
      CI_JOB_NAME: "full / node:scripts",
      GH_TOKEN: "fixture",
      GITHUB_API_URL: "https://api.github.test",
      GITHUB_REPOSITORY: "owner/repo",
      GITHUB_ENV: envFile,
      CHANGE: JSON.stringify(change),
    });
  const valid = execute({});
  assert.equal(valid.status, 0, valid.stderr);
  assert.match(readFileSync(envFile, "utf8"), /^CI_SETUP_STARTED=1767225600$/m);
  assert.equal(step.env.CI_JOB_ID, "${{ job.check_run_id }}");
  assert.match(readFileSync(envFile, "utf8"), /^RUST_MIN_STACK=8388608$/m);
  writeFileSync(envFile, "");
  const workspace = execute({}, "cognitive-default");
  assert.equal(workspace.status, 0, workspace.stderr);
  const settings = readFileSync(envFile, "utf8");
  assert.match(settings, /^HSM_CARGO_TEST_JOBS=(\d+)\nCARGO_BUILD_JOBS=\1$/m);
  assert.equal(suites.env.RUST_MIN_STACK, undefined);
  assert.doesNotMatch(settings, /RUST_MIN_STACK/);
  for (const change of [
    { id: 43 },
    { run_id: 88 },
    { run_attempt: 1 },
    { name: "other" },
    { status: "queued" },
    { started_at: "bad" },
  ]) {
    assert.notEqual(execute(change).status, 0, JSON.stringify(change));
  }
});

test("Anatomy verifies the native browser on Linux before publishing its path", (t) => {
  const index = suiteSteps.findIndex((step) => step.id === "native_chrome");
  assert.ok(index > prepareIndex && index < runIndex);
  const step = suiteSteps[index];
  for (const id of ["node:skills/anatomy/scripts", "package:web/company-console"]) {
    assert.equal(
      evaluate(step.if, { matrix: { suite: { id } }, runner: { os: "Linux" } }),
      id === "node:skills/anatomy/scripts",
    );
  }
  const root = fixture(t);
  const bin = join(root, "google-chrome");
  const output = join(root, "env");
  writeFileSync(output, "");
  writeFileSync(
    bin,
    `#!/bin/sh
case " $* " in
  *" --no-sandbox "*) exit 11 ;;
  *" --headless=new "*) exit "$NATIVE_STATUS" ;;
  *) exit 12 ;;
esac
`,
  );
  chmodSync(bin, 0o755);
  const launch = (status) =>
    shell(step.run, root, {
      GITHUB_ENV: output,
      RUNNER_TEMP: root,
      PATH: root + ":" + env.PATH,
      NATIVE_STATUS: String(status),
    });
  assert.notEqual(launch(1).status, 0);
  assert.equal(readFileSync(output, "utf8"), "");
  assert.equal(launch(0).status, 0);
  assert.equal(readFileSync(output, "utf8").trim(), "CHROME_PATH=" + bin);
});

test("the full matrix runs the executor on Linux and Seatbelt and WebKit on macOS", () => {
  const result = spawnSync(process.execPath, ["scripts/ci-suite-inventory.mjs", "list"], {
    cwd: new URL("../", import.meta.url),
    env,
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
  const inventory = JSON.parse(result.stdout);
  const select = (id) => {
    assert.ok(inventory.profiles.full.includes(id), id + " must be blocking");
    return inventory.suites.find((suite) => suite.id === id);
  };
  const linux = select("package:services/executor");
  const mac = select("node:services/executor/seatbelt");
  const host = (suite, vars = {}) => evaluate(suites["runs-on"], { matrix: { suite }, vars });
  assert.equal(host(linux), "ubuntu-24.04");
  assert.equal(host(mac), "macos-15");
  const configured = { CI_RUNNER_MACOS_ARM64: "mac", CI_RUNNER_LINUX_8_CORE: "linux" };
  assert.equal(host(linux, configured), "linux");
  assert.equal(host(mac, configured), "mac");
  for (const id of [
    "node:tools/term/web",
    "node:console-keychain",
    "python:scripts/macos-workspace-pilot:unittest",
    "python:integrations/tern-spotifast:unittest",
  ]) {
    assert.equal(host(select(id)), "macos-15");
    assert.equal(host(select(id), configured), "mac");
  }
  assert.deepEqual(linux.args, ["run", "test"]);
  assert.deepEqual(mac.installDirectories, ["services/executor"]);
  assert.equal(mac.dependencyDigest, linux.dependencyDigest);
  assert.equal(mac.cwd, linux.cwd);
  assert.equal(mac.runner, "node");
  assert.deepEqual(mac.args, ["--import", "tsx", "--test", "src/seatbelt/kernel-sandbox.test.ts"]);
  assert.deepEqual(mac.inputs, ["services/executor/src/seatbelt/kernel-sandbox.test.ts"]);
});

test("Python setup retains suite inputs and the full inventory without unrelated media", (t) => {
  const checkout = suiteSteps.find((step) => step.uses?.startsWith("actions/checkout@")).with;
  for (const id of [
    "python:scripts/meta-harness:pytest",
    "python:scripts/meta-harness:unittest",
    "python:scripts/overeasy_experiment:unittest",
    "python:tests:unittest",
  ]) {
    const paths = template(checkout["sparse-checkout"], {
      matrix: { suite: { id, kind: "python" } },
      env: suites.env,
    });
    const result = shell(
      `
      git init -q
      mkdir -p scripts/{lib,meta-harness,overeasy_experiment} tests schemas fixtures config migrations docs web/other
      touch scripts/{ci-suite-inventory.mjs,lib/helper.py,meta-harness/requirements.txt,overeasy_experiment/scenarios.json}
      mkdir -p eval-packs/golden .ci/eval-cache web/company-console/app/lib
      mkdir -p web/company-console/{app/api/operator-dictation,scripts}
      touch web/company-console/{app/api/operator-dictation/route.ts,next.config.mjs,scripts/parakeet-redux-stt.py,scripts/requirements-parakeet-redux.txt}
      touch eval-packs/golden/case.ndjson .ci/eval-cache/{positive,turns}.json web/company-console/app/lib/operator-dictation-server.ts
      touch tests/test_example.py schemas/check.json fixtures/case.json config/policy.json migrations/001.sql docs/EVAL_AND_META_HARNESS.md
      touch web/other/{video.mp4,test_other.py,unit.spec.ts,unit.test.mjs,package.json,bun.lock,package-lock.json}
      git add -f .
      git -c user.name=Fixture -c user.email=fixture@example.org commit -qm initial
      printf '%s' "$PATTERNS" | git sparse-checkout set --no-cone --stdin
      git ls-files --error-unmatch web/other/video.mp4
      test ! -f web/other/video.mp4
      for file in $(git ls-files | grep -v video.mp4); do test -f "$file"; done
      `,
      fixture(t),
      { PATTERNS: paths },
    );
    assert.equal(result.status, 0, id + ": " + result.stderr);
  }
});

test("MCP checkout includes cross-language contracts and omits unrelated media", (t) => {
  const checkout = suiteSteps.find((step) => step.uses?.startsWith("actions/checkout@")).with;
  const paths = template(checkout["sparse-checkout"], {
    matrix: { suite: { id: "package:services/company-os-mcp-server" } },
    env: suites.env,
  });
  const result = shell(
    `
    git init -q
    mkdir -p services/company-os-mcp-server/src scripts config schemas crates/{company-os-api,company-os-run-capability}/src web/company-console/app/lib/generated
    touch services/company-os-mcp-server/{src/handler.ts,package.json,bun.lock}
    touch install.sh docker-compose.company-os.yml config/quality-pack.json schemas/company_os_result.v1.json
    touch scripts/{ci-prepare-suite.mjs,provider-broker-implementation,company-os,company-os-readiness.mjs}
    touch crates/company-os-api/src/operator.rs crates/company-os-run-capability/src/lib.rs
    touch web/company-console/app/lib/generated/company-os-action-system.ts web/{unit.test.ts,package.json,unrelated.mp4}
    git add -f .
    git -c user.name=Fixture -c user.email=fixture@example.org commit -qm initial
    printf '%s' "$PATTERNS" | git sparse-checkout set --no-cone --stdin
    git ls-files --error-unmatch web/unrelated.mp4
    test ! -f web/unrelated.mp4
    for file in $(git ls-files | grep -v unrelated.mp4); do test -f "$file"; done
    `,
    fixture(t),
    { PATTERNS: paths },
  );
  assert.equal(result.status, 0, result.stderr);
});

for (const directory of ["scripts", "skills/anatomy/scripts"]) {
  test(`${directory} shards run each tracked file once even when Node randomizes execution`, (t) => {
    const root = fixture(t);
    const files = Array.from({ length: 11 }, (_, i) => `${directory}/case-${i}.test.mjs`);
    mkdirSync(join(root, directory), { recursive: true });
    for (const file of files)
      writeFileSync(
        join(root, file),
        `import test from "node:test";
        import { appendFileSync } from "node:fs";
        test("fixture", () => appendFileSync("seen", "${file}\\n"));`,
      );
    assert.equal(shell("git init -q && git add .", root).status, 0);
    const discovered = discover(
      t,
      matrixPayload([{ id: `node:${directory}`, profile: "full", inputs: files }]),
    );
    assert.equal(discovered.status, 0, discovered.stderr);
    const jobs = JSON.parse(discovered.output.match(/^suites=(.+)$/m)[1]);
    assert.ok(jobs.length > 1);
    const names = new Set();
    for (const suite of jobs) {
      const matrix = { suite };
      const name = template(suites.name, { matrix });
      assert.equal(template(suiteSteps[0].env.CI_JOB_NAME, { matrix }), name);
      names.add(name);
      const shard = template(suiteSteps[runIndex].env.CI_SCRIPT_SHARD, { matrix });
      const result = spawnSync(
        process.execPath,
        [
          new URL("./ci-suite-inventory.mjs", import.meta.url).pathname,
          "run",
          "--root",
          root,
          "--suite",
          suite.id,
        ],
        {
          encoding: "utf8",
          env: { ...env, CI_SCRIPT_SHARD: shard, NODE_OPTIONS: "--test-randomize" },
        },
      );
      assert.equal(result.status, 0, result.stdout + result.stderr);
    }
    assert.equal(names.size, jobs.length);
    assert.deepEqual(
      readFileSync(join(root, "seen"), "utf8").trim().split("\n").sort(),
      files.sort(),
    );
  });
}

test("scripts shards keep the slowest files apart wherever their names sort", (t) => {
  const root = fixture(t);
  // Dealt out by name, the first and third file would share a shard.
  const files = [
    "company-os-mutation-auth-inventory",
    "fast",
    "mutation-auth-human-locks",
    "quick",
  ].map((name) => `scripts/${name}.test.mjs`);
  mkdirSync(join(root, "scripts"));
  for (const file of files)
    writeFileSync(
      join(root, file),
      `import test from "node:test";
      import { appendFileSync } from "node:fs";
      test("fixture", () => appendFileSync(process.env.SEEN, "${file}\\n"));`,
    );
  assert.equal(shell("git init -q && git add scripts", root).status, 0);
  const run = (shard) => {
    const seen = join(root, `seen-${shard.replace("/", "-")}`);
    const result = spawnSync(
      process.execPath,
      [
        new URL("./ci-suite-inventory.mjs", import.meta.url).pathname,
        ...["run", "--root", root, "--suite", "node:scripts"],
      ],
      { encoding: "utf8", env: { ...env, CI_SCRIPT_SHARD: shard, SEEN: seen } },
    );
    return { ...result, files: () => readFileSync(seen, "utf8").trim().split("\n").sort() };
  };
  const [first, second] = [run("1/2"), run("2/2")];
  assert.equal(first.status, 0, first.stderr);
  assert.equal(second.status, 0, second.stderr);
  assert.ok(first.files().includes(files[0]) && !first.files().includes(files[2]));
  assert.ok(second.files().includes(files[2]) && !second.files().includes(files[0]));
  assert.deepEqual([...first.files(), ...second.files()].sort(), files);
  for (const shard of ["0/2", "3/2", "1", "5/5"]) {
    const refused = run(shard);
    assert.equal(refused.status, 2, shard);
    assert.match(refused.stderr, /(invalid|empty) scripts shard/);
  }
});

test("focused setup checkouts retain inventory, runtime dependencies and cross-package fixtures", (t) => {
  const checkout = suiteSteps.find((step) => step.uses?.startsWith("actions/checkout@")).with;
  for (const [id, files, excluded = ""] of [
    [
      "node:skills/anatomy/scripts",
      "skills/anatomy/scripts/drive.mjs skills/anatomy/kit/react/draw.tsx web/company-console/package.json web/company-console/bun.lock",
      "web/company-console/app/layout.tsx web/company-console/public/brand.png",
    ],
    [
      "package:integrations/company-os-chatgpt",
      "integrations/company-os-chatgpt/build.mjs services/company-os-mcp-server/src/client.ts",
    ],
    [
      "package:services/companyos-pi-durable",
      "services/companyos-pi-durable/src/index.ts docs/company-os/optchat.v1.conformance.json",
    ],
    [
      "package:web/market-desk",
      "web/market-desk/server.mjs web/research/core/desk-extensions.mjs docs/company-os/schema.json " +
        "web/research/core/json-runtime/package-lock.json web/market-desk/package-lock.json web/market-desk/bun.lock " +
        "docs/company-os/optchat.v1.conformance.json scripts/ci-npm-with-chromium.mjs scripts/ci-no-skips-reporter.mjs",
      "docs/company-os/evidence/backup.gz scripts/unrelated.sh config/unrelated.json schemas/unrelated.json",
    ],
    [
      "node:console-orphans",
      ".github/actions/desktop-source/action.yml web/company-console/scripts/package-oss-surface.mjs src/lib.rs",
    ],
    [
      "package:web/company-console",
      ".github/actions/desktop-source/action.yml web/company-console/app/layout.tsx src/lib.rs",
    ],
  ]) {
    const paths = template(checkout["sparse-checkout"], {
      matrix: { suite: { id } },
      env: suites.env,
    });
    const result = shell(
      `
      git init -q
      for file in $FILES $EXCLUDED dogfood-output/video.mp4; do mkdir -p "$(dirname "$file")"; touch "$file"; done
      git add -f .
      git -c user.name=Fixture -c user.email=fixture@example.org commit -qm initial
      printf '%s' "$PATTERNS" | git sparse-checkout set --no-cone --stdin
      test ! -f dogfood-output/video.mp4
      for file in $FILES; do test -f "$file" || { echo "missing $file"; exit 1; }; done
      for file in $EXCLUDED; do test ! -f "$file" || { echo "unnecessary $file"; exit 1; }; done
    `,
      fixture(t),
      {
        PATTERNS: paths,
        EXCLUDED: excluded,
        FILES: files + " scripts/ci-suite-inventory.mjs other/sample.test.mjs other/package.json",
      },
    );
    assert.equal(result.status, 0, id + result.stdout + result.stderr);
  }
});

test("scripts setup requires local PostgreSQL tools before publishing their path", (t) => {
  const step = suiteSteps.find((step) => step.id === "scripts_postgres");
  assert.ok(step && suiteSteps.indexOf(step) < prepareIndex);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:scripts" } } }), true);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:console-orphans" } } }), false);
  const root = fixture(t);
  const output = join(root, "env");
  const run = () => shell(step.run, root, { GITHUB_ENV: output, PATH: root + ":" + env.PATH });
  writeFileSync(output, "");
  writeFileSync(join(root, "pg_config"), '#!/bin/sh\ntest "$1" = --bindir && dirname "$0"\n', {
    mode: 0o755,
  });
  for (const bin of ["psql", "pg_ctl", "createdb", "postgres"])
    writeFileSync(join(root, bin), "#!/bin/sh\n", { mode: 0o755 });
  assert.notEqual(run().status, 0, "missing initdb must fail setup");
  assert.equal(readFileSync(output, "utf8"), "");
  writeFileSync(join(root, "initdb"), "#!/bin/sh\n", { mode: 0o755 });
  assert.equal(run().status, 0);
  assert.equal(readFileSync(output, "utf8").trim(), "HSM_TEST_PG_BIN=" + root);
});

test("script jobs initialize the tracked Beads snapshot before the parallel report readers", () => {
  const step = suiteSteps.find((candidate) => candidate.id === "scripts_beads_snapshot");
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:scripts" } } }), true);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:console-orphans" } } }), false);
  assert.ok(
    suiteSteps.findIndex((candidate) => candidate.id === "scripts_br") < suiteSteps.indexOf(step),
  );
  assert.ok(
    suiteSteps.indexOf(step) <
      suiteSteps.findIndex((candidate) => candidate.run?.includes("ci-suite-inventory.mjs run")),
  );
  assert.match(
    step.run,
    /node scripts\/br-governed\.mjs list --all --json[^\n]*\n\s*br --no-auto-flush --no-auto-import list --all --json/,
  );
  assert.match(step.run, /git diff --exit-code --quiet -- \.beads\/issues\.jsonl/);
});

test("script runners verify Beads before executing or publishing it", (t) => {
  const step = suiteSteps.find((candidate) => candidate.id === "scripts_br");
  assert.ok(step && suiteSteps.indexOf(step) < prepareIndex);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:scripts" } } }), true);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:console-orphans" } } }), false);
  assert.equal(
    evaluate(step.if, { matrix: { suite: { id: "package:web/company-console" } } }),
    true,
  );
  assert.match(step.env.BR_SHA256, /^[a-f0-9]{64}$/);
  const root = fixture(t);
  const output = join(root, "path");
  writeFileSync(output, "");
  writeFileSync(join(root, "curl"), "#!/bin/sh\ncat fixture.tgz\n", { mode: 0o755 });
  writeFileSync(join(root, "br"), '#!/bin/sh\necho invoked >> "$GITHUB_PATH"\necho "br 0.7.6"\n', {
    mode: 0o755,
  });
  const archive = shell("tar czf fixture.tgz br && shasum -a 256 fixture.tgz", root);
  assert.equal(archive.status, 0, archive.stderr);
  const run = (digest) =>
    shell(step.run, root, {
      ...step.env,
      BR_SHA256: digest,
      RUNNER_OS: "Linux",
      RUNNER_ARCH: "X64",
      RUNNER_TEMP: root,
      GITHUB_PATH: output,
      PATH: root + ":" + env.PATH,
    });
  assert.notEqual(run(step.env.BR_SHA256).status, 0);
  assert.equal(readFileSync(output, "utf8"), "", "unverified binary ran or entered PATH");
  const verified = run(archive.stdout.split(" ")[0]);
  assert.equal(verified.status, 0, verified.stderr);
  const [invoked, directory] = readFileSync(output, "utf8").trim().split("\n");
  assert.equal(invoked, "invoked");
  assert.deepEqual(readFileSync(join(directory, "br")), readFileSync(join(root, "br")));
});

test("script runners verify the Beads viewer before executing or publishing it", (t) => {
  const step = suiteSteps.find((candidate) => candidate.id === "scripts_bv");
  assert.ok(step && suiteSteps.indexOf(step) < prepareIndex);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:scripts" } } }), true);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:console-orphans" } } }), false);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:console-evidence" } } }), true);
  assert.match(step.env.BV_SHA256, /^[a-f0-9]{64}$/);
  const root = fixture(t);
  const output = join(root, "path");
  writeFileSync(output, "");
  writeFileSync(join(root, "curl"), "#!/bin/sh\ncat fixture.tgz\n", { mode: 0o755 });
  writeFileSync(
    join(root, "bv"),
    '#!/bin/sh\necho invoked >> "$GITHUB_PATH"\necho "bv v0.26.0"\n',
    {
      mode: 0o755,
    },
  );
  const archive = shell("tar czf fixture.tgz bv && shasum -a 256 fixture.tgz", root);
  assert.equal(archive.status, 0, archive.stderr);
  const run = (digest) =>
    shell(step.run, root, {
      ...step.env,
      BV_SHA256: digest,
      RUNNER_OS: "Linux",
      RUNNER_ARCH: "X64",
      RUNNER_TEMP: root,
      GITHUB_PATH: output,
      PATH: root + ":" + env.PATH,
    });
  assert.notEqual(run(step.env.BV_SHA256).status, 0);
  assert.equal(readFileSync(output, "utf8"), "", "unverified binary ran or entered PATH");
  const verified = run(archive.stdout.split(" ")[0]);
  assert.equal(verified.status, 0, verified.stderr);
  const [invoked, directory] = readFileSync(output, "utf8").trim().split("\n");
  assert.equal(invoked, "invoked");
  assert.deepEqual(readFileSync(join(directory, "bv")), readFileSync(join(root, "bv")));
});

test("desktop-binding installs the toolchain the command bootstrap pins", () => {
  const bootstrap = readFileSync(
    new URL("./company-os-command-bootstrap.sh", import.meta.url),
    "utf8",
  );
  const pinned = bootstrap.match(/export RUSTUP_TOOLCHAIN=(\S+) RUSTUP_AUTO_INSTALL=0/)?.[1];
  assert.ok(pinned, "command bootstrap pins RUSTUP_TOOLCHAIN without auto-install");
  const step = suiteSteps.find((candidate) =>
    candidate.uses?.startsWith("dtolnay/rust-toolchain@"),
  );
  assert.ok(step, "suites install a Rust toolchain");
  const toolchain = (id) => evaluate(step.with.toolchain, { matrix: { suite: { id } } });
  assert.equal(
    evaluate(step.if, { matrix: { suite: { id: "node:scripts:desktop-binding", kind: "node" } } }),
    true,
  );
  assert.equal(toolchain("node:scripts:desktop-binding"), pinned);
  assert.equal(toolchain("rust:workspace"), "stable");
});

test("desktop binding prepares the typed credential resolver before the timed broker test", (t) => {
  const index = suiteSteps.findIndex((step) => step.run?.includes("company-os-command-runner"));
  assert.ok(index >= 0 && index < runIndex);
  const step = suiteSteps[index];
  const matrix = { suite: { id: "node:scripts:desktop-binding", kind: "node" } };
  assert.equal(evaluate(step.if, { matrix }), true);

  const root = fixture(t);
  const cache = join(root, "target/company-os-commands");
  const runner = join(cache, "debug/company-os-command-runner");
  mkdirSync(join(root, "scripts"));
  writeFileSync(
    join(root, "scripts/company-os-resolve-binding.sh"),
    `set -eu
     test "$*" = --help
     test -x "$HSM_COMMAND_RUNNER_EXECUTABLE"
     test -x "$GITHUB_WORKSPACE/target/company-os-commands/debug/company-os-credentials"
     echo "$CARGO" >> "$GITHUB_WORKSPACE/resolver-calls"`,
  );
  // Execute the workflow shell with local build artifacts and a portable install -D.
  const result = shell(
    `cargo() {
      test "$1 $2 $3" = "build --locked -p"
      directory="$CARGO_TARGET_DIR/debug"
      mkdir -p "$directory"
      touch "$directory/$4"
      chmod +x "$directory/$4"
    }
    install() { mkdir -p "$(dirname "$3")"; cp "$2" "$3"; }
    ${step.run}`,
    root,
    {
      ...step.env,
      GITHUB_WORKSPACE: root,
      GITHUB_ENV: join(root, "env"),
      CARGO: "cargo",
      CARGO_TARGET_DIR: "target",
    },
  );
  assert.equal(result.status, 0, result.stderr);
  assert.equal(
    readFileSync(join(root, "env"), "utf8"),
    `HSM_COMMAND_RUNNER_EXECUTABLE=${runner}\n`,
  );
  assert.equal(readFileSync(join(root, "resolver-calls"), "utf8"), "cargo\nfalse\n");
});

test("console evidence requires a verified cm executable before setup ends", (t) => {
  const step = suiteSteps.find((candidate) => candidate.id === "console_cm");
  assert.ok(step && suiteSteps.indexOf(step) < prepareIndex);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:console-evidence" } } }), true);
  const root = fixture(t);
  const output = join(root, "path");
  writeFileSync(output, "");
  writeFileSync(join(root, "curl"), "#!/bin/sh\necho corrupted\n", { mode: 0o755 });
  const result = shell(step.run, root, {
    ...step.env,
    RUNNER_OS: "Linux",
    RUNNER_ARCH: "X64",
    RUNNER_TEMP: root,
    GITHUB_PATH: output,
    PATH: root + ":" + env.PATH,
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stdout + result.stderr, /FAILED|checksum did NOT match/i);
  assert.equal(readFileSync(output, "utf8"), "");
});

test("the Console browser suite joins native documents from the pinned checkout and its production build", (t) => {
  const steps = renderer.steps;
  const checkout = steps.findIndex((step) => step.uses === "./.github/actions/desktop-source");
  const docs = steps.findIndex((step) => step.run?.includes("bash scripts/ci-openui-documents.sh"));
  assert.ok(checkout >= 0 && checkout < docs);
  assert.equal(renderer.if, undefined);
  assert.equal(steps[checkout].if, undefined);
  const build = steps[docs];
  assert.equal(build.if, undefined);
  assert.equal(build["working-directory"], "web/company-console");
  assert.equal(build.env.HSM_WEBPACK_CACHE, "0");
  assert.match(
    build.run,
    /node \.\.\/\.\.\/scripts\/ci-budget\.mjs --seconds 150 --label console-build -- bun run build$/m,
  );
  for (const [buildCode, docsCode] of [
    [0, 0],
    [0, 42],
    [43, 0],
    [43, 42],
  ]) {
    const root = fixture(t);
    mkdirSync(join(root, "scripts"));
    const cwd = join(root, "web/company-console");
    mkdirSync(cwd, { recursive: true });
    writeFileSync(
      join(root, "scripts/ci-openui-documents.sh"),
      `
      set -eu
      touch generating
      for i in {1..100}; do
        if test -f started; then
          echo ready > joined
          exit ${docsCode}
        fi
        sleep .01
      done
      exit 99
    `,
    );
    writeFileSync(
      join(root, "node"),
      `#!/bin/bash
      set -eu
      test "$*" = "../../scripts/ci-budget.mjs --seconds 150 --label console-build -- bun run build"
      touch ../../started
      for i in {1..100}; do
        if test -f ../../generating; then exit ${buildCode}; fi
        sleep .01
      done
      exit 98
    `,
      { mode: 0o755 },
    );
    const result = shell(build.run, cwd, { PATH: root + ":" + env.PATH });
    assert.equal(result.status, buildCode || docsCode, result.stderr);
    assert.equal(readFileSync(join(root, "joined"), "utf8"), "ready\n");
  }
});

test("the renderer has its own complete setup and running clocks and transfers only to Console admission", () => {
  const steps = renderer.steps;
  const index = (name) => steps.findIndex((step) => step.name === name);
  const setup = index("Enforce complete setup budget");
  const start = index("Start running clock");
  const end = index("Enforce total running budget");
  const compiled = index("Company Console production build");
  const archived = steps.findIndex((step) => step.id === "archive");
  const upload = steps.findIndex((step) => step.uses?.startsWith("actions/upload-artifact@"));
  assert.equal(renderer["timeout-minutes"], 4);
  assert.equal(steps[0].env.CI_JOB_NAME, renderer.name);
  assert.equal(steps[0].name, "Start setup clock from the actual job start");
  assert.ok(
    0 < setup &&
      setup < start &&
      start < compiled &&
      compiled < archived &&
      archived < upload &&
      upload < end,
  );
  for (const i of [0, setup, start, end]) {
    assert.equal(steps[i].run, suiteSteps.find((step) => step.name === steps[i].name).run);
  }
  for (const step of steps) assert.equal(step.if, undefined);
  const download = suiteSteps.findIndex(
    (step) => step.name === "Download this revision's Console renderer",
  );
  const unpack = suiteSteps.findIndex((step) => step.name === "Verify and unpack Console renderer");
  const verify = suiteSteps.findIndex((step) => step.run?.includes("--phase verify"));
  assert.ok(0 < download && download < unpack && unpack < verify && verify < runIndex);
  assert.equal(steps[upload].with["if-no-files-found"], "error");
  assert.match(suiteSteps[download].uses, /^actions\/download-artifact@/);
  const github = { sha: "abc", run_attempt: 4 };
  const needs = { "console-renderer": { outputs: { attempt: 4 } } };
  const name = template(steps[upload].with.name, { github });
  assert.equal(name, "console-renderer-abc-4");
  assert.equal(
    template(suiteSteps[download].with.name, { github: { sha: "abc", run_attempt: 5 }, needs }),
    name,
  );
  for (const i of [download, unpack]) {
    for (const id of [
      "node:console-orphans",
      "node:console-keychain",
      "node:scripts",
      "package:web/company-console",
    ]) {
      assert.equal(
        evaluate(suiteSteps[i].if, { matrix: { suite: { id } } }),
        id === "node:console-orphans",
      );
    }
  }
});

test("the renderer archive rejects a stale revision or digest before extracting and preserves native documents", (t) => {
  const root = fixture(t);
  const source = join(root, "source");
  const target = join(root, "target");
  const temp = join(root, "console-renderer");
  for (const dir of [source, target, temp]) mkdirSync(dir);
  const prepare = shell(
    `
    git init -q
    git -c user.name=Fixture -c user.email=fixture@example.org commit -qm initial --allow-empty
    mkdir -p web/company-console/.next/{standalone,cache} web/company-console/public/vendor/{effectcraft,openui} integrations/company-os-openui/dist
    echo build > web/company-console/.next/BUILD_ID
    echo server > web/company-console/.next/standalone/server.js
    touch web/company-console/.next/cache/omit
    echo native > native.html
    echo compiled > compiled.html
  `,
    source,
  );
  assert.equal(prepare.status, 0, prepare.stderr);
  const archive = renderer.steps.find((step) => step.id === "archive");
  const output = join(root, "outputs");
  const pack = shell(archive.run, source, {
    RUNNER_TEMP: temp,
    GITHUB_OUTPUT: output,
    GITHUB_RUN_ATTEMPT: "4",
    COMPANY_OS_OPENUI_NATIVE_DOCUMENT: join(source, "native.html"),
    COMPANY_OS_OPENUI_COMPILED_DOCUMENT: join(source, "compiled.html"),
  });
  assert.equal(pack.status, 0, pack.stderr);
  const entries = readFileSync(output, "utf8")
    .trim()
    .split("\n")
    .map((line) => line.split("="));
  const { digest, revision, attempt } = Object.fromEntries(entries);
  assert.equal(attempt, "4");
  assert.match(digest, /^[a-f0-9]{64}$/);
  assert.match(revision, /^[a-f0-9]{40}$/);
  const unpack = suiteSteps.find((step) => step.name === "Verify and unpack Console renderer");
  const inputs = {
    RUNNER_TEMP: root,
    GITHUB_ENV: join(root, "env"),
    GITHUB_SHA: revision,
    DIGEST: digest,
    REVISION: revision,
  };
  for (const bad of [{ DIGEST: "wrong" }, { REVISION: "stale" }]) {
    assert.notEqual(shell(unpack.run, target, { ...inputs, ...bad }).status, 0);
    assert.equal(shell("test ! -e web", target).status, 0);
  }
  const restored = shell(unpack.run, target, inputs);
  assert.equal(restored.status, 0, restored.stderr);
  assert.equal(shell("test ! -e web/company-console/.next/cache", target).status, 0);
  assert.equal(readFileSync(join(target, ".ci/console-docs/revenue.html"), "utf8"), "native\n");
  assert.equal(
    readFileSync(join(target, ".ci/console-docs/revenue.compiled.html"), "utf8"),
    "compiled\n",
  );
});

test("agent chat requires the verified backend and private admission session", () => {
  const matrix = { suite: { id: "package:web/company-console" } };
  for (const name of [
    "Download this revision's admission backend",
    "Verify admission backend identity",
  ]) {
    const step = suiteSteps.find((item) => item.name === name);
    assert.equal(evaluate(step.if, { matrix }), true);
    assert.ok(suiteSteps.indexOf(step) < runIndex);
  }
  const run = template(suiteSteps[runIndex].run, {
    matrix,
    github: { event_name: "pull_request" },
  });
  assert.match(
    run,
    /HSM_ADMISSION_CHAT_ONLY=1 bash scripts\/check-committed-tree-starts\.sh HEAD --console-admission/,
  );
  const start = suiteSteps.find((item) => item.id === "agent-chat-model");
  assert.ok(start && suiteSteps.indexOf(start) < runIndex);
  for (const id of [matrix.suite.id, "node:console-orphans", "node:scripts"]) {
    assert.equal(evaluate(start.if, { matrix: { suite: { id } } }), id === matrix.suite.id);
  }
  assert.equal(start.env.OLLAMA_URL, "http://127.0.0.1:11434");
  assert.match(start.run, /bash scripts\/ci-local-ollama\.sh context/);
  assert.match(start.run, /HSM_LLM_PROVIDER_ORDER=ollama/);
  assert.doesNotMatch(start.run, /OPENROUTER|mock-provider/);
  const stop = suiteSteps.find((item) => item.name === "Stop agent chat model");
  assert.ok(stop && suiteSteps.indexOf(stop) > runIndex);
  assert.match(stop.if, /always\(\).*agent-chat-model\.outputs\.pid/);
  assert.match(stop.run, /kill "\$SERVICE_PID"/);
});

test("the Console requires a verified current-revision backend before starting the suite", (t) => {
  const root = fixture(t);
  const step = suiteSteps.find((step) => step.name === "Verify admission backend identity");
  assert.ok(step && suiteSteps.indexOf(step) < runIndex);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:console-orphans" } } }), true);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:scripts" } } }), false);
  writeFileSync(join(root, "hsm_console"), "artifact");
  const result = shell(step.run, root, { GITHUB_SHA: "abc", REVISION: "def", DIGEST: "wrong" });
  assert.notEqual(result.status, 0);
  const tampered = shell(step.run, root, { GITHUB_SHA: "abc", REVISION: "abc", DIGEST: "wrong" });
  assert.notEqual(tampered.status, 0);
  const run = template(suiteSteps[runIndex].run, {
    matrix: { suite: { id: "node:console-orphans" } },
    github: { event_name: "pull_request" },
  });
  assert.match(run, /check-committed-tree-starts\.sh HEAD --console-admission/);
  assert.notEqual(
    shell(run, root).status,
    0,
    "missing startup gate cannot silently skip admission",
  );
});

test("the macOS suite launcher stays nonempty under Bash 3 nounset", (t) => {
  const root = fixture(t);
  const run = template(suiteSteps[runIndex].run, {
    matrix: { suite: { id: "node:console-keychain" } },
    github: { event_name: "pull_request" },
  });
  assert.doesNotMatch(run, /launcher=\(\)/);
  writeFileSync(
    join(root, "node"),
    '#!/bin/bash\nset -eu\ntest "$1" = scripts/ci-budget.mjs\nexit 42\n',
    {
      mode: 0o755,
    },
  );
  const result = shell(run, root, { PATH: root + ":" + process.env.PATH });
  assert.equal(result.status, 42, result.stderr);
});

test("the console serves its built renderer to browser fixtures and preserves a red suite", (t) => {
  const root = fixture(t);
  const run = template(suiteSteps[runIndex].run, {
    matrix: { suite: { id: "node:console-orphans" } },
    github: { event_name: "pull_request" },
  });
  mkdirSync(join(root, "scripts"));
  mkdirSync(join(root, "web/company-console"), { recursive: true });
  writeFileSync(
    join(root, "scripts/check-committed-tree-starts.sh"),
    `#!/bin/bash
set -eu
test "$1" = HEAD
test "$2" = --console-admission
shift 2
exec bash scripts/ci-console-live-admission.sh "$@"
`,
  );
  writeFileSync(
    join(root, "scripts/ci-console-live-admission.sh"),
    readFileSync(new URL("./ci-console-live-admission.sh", import.meta.url)),
  );
  writeFileSync(
    join(root, "node"),
    `#!/bin/bash
set -eu
if [[ "$1" == web/company-console/.next/standalone/server.js ]]; then
  test "$HOSTNAME:$PORT" = 127.0.0.1:3050
  test "$HSM_CONSOLE_URL" = "$HSM_ADMISSION_API"
  test -n "$OPERATOR_SECRET"
  echo "$$" > started
  exec sleep 15
fi
if [[ "$1" == node_modules/next/dist/bin/next ]]; then
  test "$2" = dev
  test "$HSM_CONSOLE_URL" = "$HSM_ADMISSION_API"
  test "$HSM_DEVICE_IDENTITY_BACKEND" = file
  echo "$$" > "$TEST_ROOT/live"
  exec sleep 15
fi
test "$1" = scripts/ci-budget.mjs
test "$HSM_CONSOLE_URL" = http://127.0.0.1:3050
test "$HSM_ADMISSION_URL" = http://127.0.0.1:3051
test "$HSM_ADMISSION_LIVE" = 1
test -s "$HSM_ADMISSION_AUTH_DIR/operator"
test -f ready
test -f live-ready
exit 42
`,
    { mode: 0o755 },
  );
  writeFileSync(
    join(root, "curl"),
    `#!/bin/bash
set -eu
case "$*" in
  *"$HSM_ADMISSION_API/api/company/companies"*) test -n "$HSM_COMPANY_API_BEARER_TOKEN"; exit ;;
  *http://127.0.0.1:3050/vendor/openui/renderer.js*) pidfile=started; mark=ready ;;
  *http://127.0.0.1:3051/workspace/mission-control*) pidfile=live; mark=live-ready ;;
  *) exit 1 ;;
esac
for i in {1..100}; do
  if [[ -s "$pidfile" ]]; then touch "$mark"; exit 0; fi
  sleep 0.01
done
exit 1
`,
    { mode: 0o755 },
  );
  const result = shell(run, root, {
    PATH: root + ":" + env.PATH,
    TEST_ROOT: root,
    HSMII_HOME: join(root, "home"),
    HSM_ADMISSION_API: "http://127.0.0.1:3800",
    HSM_COMPANY_API_BEARER_TOKEN: "transport",
    HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN: "principal",
  });
  assert.equal(result.status, 42, result.stderr);
  for (const started of ["started", "live"]) {
    const pid = Number(readFileSync(join(root, started), "utf8"));
    assert.throws(() => process.kill(pid, 0), { code: "ESRCH" });
  }
});

test("both historical validators have distinct clocks for every named-case partition", (t) => {
  const snapshots = ["fixture", "recognition-red"].map((name) => ({
    id: "node:tasks/session-integration-recovery-01a134ae/human-inventory/" + name + "/scripts",
    profile: "full",
    inputs: ["inventory.test.mjs"],
  }));
  const result = discover(t, matrixPayload(snapshots));
  assert.equal(result.status, 0, result.stderr);
  const jobs = JSON.parse(result.output.match(/^suites=(.+)$/m)[1]);
  assert.equal(jobs.length, 32);
  for (const suite of snapshots) {
    const selected = jobs.filter(({ id }) => id === suite.id);
    assert.deepEqual(
      selected.map(({ shard }) => shard),
      Array.from({ length: 16 }, (_, i) => i + 1 + "/16"),
    );
    assert.equal(new Set(selected.map(({ suffix }) => suffix)).size, 16);
  }
});

test("Tern distributes its native unittest cases over three macOS jobs", (t) => {
  const id = "python:integrations/tern-spotifast:unittest";
  const result = discover(t, matrixPayload([{ id, profile: "full", inputs: ["test_player.py"] }]));
  assert.equal(result.status, 0, result.stderr);
  const jobs = JSON.parse(result.output.match(/^suites=(.+)$/m)[1]);
  assert.deepEqual(
    jobs.map((job) => job.shard),
    ["1/3", "2/3", "3/3"],
  );
  for (const suite of jobs) {
    const matrix = { suite };
    assert.equal(suite.id, id);
    assert.equal(template(suiteSteps[runIndex].env.CI_SCRIPT_SHARD, { matrix }), suite.shard);
    assert.equal(evaluate(suites["runs-on"], { matrix, vars: {} }), "macos-15");
  }
});

test("Rust setup joins fixture preparation before enforcing the original clock", (t) => {
  const launch = suiteSteps.findIndex((s) => s.run?.includes("ci-rust-workspace-prereqs.sh"));
  const cache = suiteSteps.findIndex((s) => s.uses?.startsWith("Swatinem/rust-cache@"));
  const joinSetup = suiteSteps.findIndex((s) => s.name?.startsWith("Require native tools"));
  const end = suiteSteps.findIndex((s) => s.name === "Enforce complete setup budget");
  assert.ok(0 < launch && launch < cache && cache < joinSetup && joinSetup < end);
  assert.equal(suiteSteps[launch].if, suiteSteps[joinSetup].if);
  for (const code of [0, 42]) {
    const dir = fixture(t);
    const vars = {
      RUNNER_TEMP: dir,
      GITHUB_ENV: join(dir, "environment"),
      GITHUB_PATH: join(dir, "paths"),
      CI_SETUP_STARTED: String(Math.floor(Date.now() / 1000)),
    };
    mkdirSync(join(dir, "scripts"));
    writeFileSync(
      join(dir, "scripts/ci-rust-workspace-prereqs.sh"),
      `
      echo "FIXTURE=ready" >> "$GITHUB_ENV"
      echo "/fixture/bin" >> "$GITHUB_PATH"
      exit ${code}
    `,
    );
    const started = shell(suiteSteps[launch].run, dir, vars);
    assert.equal(started.status, 0, started.stderr);
    const work = readFileSync(vars.GITHUB_ENV, "utf8")
      .trim()
      .replace(/^CI_WORKSPACE_SETUP=/, "");
    const done = shell(suiteSteps[joinSetup].run, dir, { ...vars, CI_WORKSPACE_SETUP: work });
    assert.equal(done.status === 0, code === 0, done.stderr);
    assert.equal(readFileSync(vars.GITHUB_ENV, "utf8").includes("FIXTURE=ready"), code === 0);
    if (code === 0) assert.equal(readFileSync(vars.GITHUB_PATH, "utf8").trim(), "/fixture/bin");
  }
});

test("workspace requires the same healthy database inside its setup clock", (t) => {
  const start = suiteSteps.findIndex((s) => s.name?.startsWith("Start workspace PostgreSQL"));
  const checkout = suiteSteps.findIndex((s) => s.uses?.startsWith("actions/checkout@"));
  const finish = suiteSteps.findIndex((s) => s.name?.startsWith("Require healthy workspace"));
  const stop = suiteSteps.findIndex((s) => s.name?.startsWith("Stop workspace PostgreSQL"));
  assert.ok(0 < start && start < checkout && checkout < finish && finish < prepareIndex);
  const provision = suiteSteps.findIndex((s) => s.run?.includes("ci-rust-workspace-prereqs.sh"));
  assert.ok(finish < provision && provision < prepareIndex);
  assert.equal(suiteSteps[provision].env.POSTGRES_CONTAINER, "${{ env.CI_WORKSPACE_PG }}");
  assert.ok(stop > runIndex);
  const postgres = suites.services.postgres;
  for (const [kind, id, workspace, service] of [
    ["rust", "rust:workspace", true, false],
    ["rust", "rust:other", false, true],
    ["node", "node:console-orphans", false, true],
    ["package", "package:web/company-console", false, true],
    ["node", "node:scripts", false, false],
  ]) {
    const context = { matrix: { suite: { kind, id } }, always: () => true };
    assert.equal(Boolean(evaluate(postgres.image, context)), service);
    for (const i of [start, finish, stop])
      assert.equal(evaluate(suiteSteps[i].if, context), workspace);
  }
  assert.match(suiteSteps[stop].if, /always\(\)/);
  const image = evaluate(postgres.image, { matrix: { suite: { kind: "rust" } } });
  for (const fault of ["launch", "unhealthy", "inspect", "missing", "none"]) {
    const root = fixture(t);
    const file = join(root, "env");
    const env = { GITHUB_ENV: file, RUNNER_TEMP: root, PATH: root + ":" + process.env.PATH, fault };
    writeFileSync(
      join(root, "docker"),
      `#!/bin/bash
case "$1" in
  run)
    echo "$*" > args
    test "$fault" != launch || exit 42
    if test "$fault" != missing; then echo test-container > container; fi ;;
  inspect)
    test "$4" = test-container || exit 45
    if test "$fault" = inspect; then echo healthy; exit 1; fi
    if test "$fault" = unhealthy; then echo unhealthy; else echo healthy; fi ;;
  stop) test "$2" = test-container ;;
  *) exit 43 ;;
esac
`,
      { mode: 0o755 },
    );
    const launched = shell(suiteSteps[start].run, root, env);
    assert.equal(launched.status, 0, launched.stderr);
    const dir = readFileSync(file, "utf8")
      .trim()
      .replace(/^CI_PG_DIR=/, "");
    const local = { ...env, CI_PG_DIR: dir };
    const done = shell(suiteSteps[finish].run, root, local);
    assert.equal(done.status === 0, fault === "none", done.stderr);
    assert.equal(
      readFileSync(file, "utf8").includes("CI_WORKSPACE_PG=test-container"),
      fault === "none",
    );
    const args = readFileSync(join(dir, "args"), "utf8");
    assert.ok(args.trim().endsWith(image));
    assert.ok(args.includes("127.0.0.1:5432:5432"));
    for (const [k, v] of Object.entries(postgres.env)) assert.ok(args.includes(k + "=" + v));
    assert.ok(args.includes(postgres.options.replaceAll('"', "")));
    assert.equal(shell(suiteSteps[stop].run, root, local).status, 0);
  }
});

test("every concurrent workspace prerequisite must succeed before publishing tools", (t) => {
  const script = readFileSync(new URL("./ci-rust-workspace-prereqs.sh", import.meta.url), "utf8");
  const tasks = [
    "install_packages",
    "install_executor",
    "install_components",
    "install_jj",
    "prepare_database",
  ];
  const start = script.indexOf("tasks=(");
  const finish = script.indexOf('echo "$tools" >> "$GITHUB_PATH"', start);
  assert.ok(start > 0 && finish > start);
  const commands = tasks.map(
    (task) => `${task}() { echo ${task}; test "$FAIL" != ${task}; echo ready; }`,
  );
  for (const FAIL of ["none", ...tasks]) {
    const result = shell(
      [...commands, script.slice(start, finish), "echo published"].join("\n"),
      fixture(t),
      { FAIL },
    );
    assert.equal(result.status, FAIL === "none" ? 0 : 1, result.stderr);
    const lines = result.stdout.trim().split("\n");
    assert.deepEqual(lines.filter((line) => tasks.includes(line)).sort(), [...tasks].sort());
    assert.equal(lines.filter((line) => line === "ready").length, tasks.length - result.status);
    assert.equal(lines.includes("published"), FAIL === "none");
    if (result.status) assert.ok(result.stderr.includes(FAIL));
  }
});
