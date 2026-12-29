import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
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
const suiteSteps = suites.steps;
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
  const helpers = { startsWith: (value, prefix) => value.startsWith(prefix), ...context };
  return Function(...Object.keys(helpers), `return (${body});`)(...Object.values(helpers));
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

const payload = (entries, unassignedJavaScriptTests = []) => ({
  suites: entries,
  unassignedJavaScriptTests,
  profiles: { scenario: [] },
  gaps: [],
});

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
  const discovered = discover(t, payload([...full, { id: "scenario:c", profile: "scenario" }]));
  assert.equal(discovered.status, 0, discovered.stderr);
  const emitted = JSON.parse(discovered.output.match(/^suites=(.+)$/m)?.[1] ?? "null");
  assert.deepEqual(emitted, full);
  assert.equal(suites.needs, "inventory");
  const output = evaluate(inventory.outputs.suites, {
    steps: { inventory: { outputs: { suites: JSON.stringify(emitted) } } },
  });
  assert.deepEqual(
    evaluate(suites.strategy.matrix.suite, {
      needs: { inventory: { outputs: { suites: output } } },
      fromJSON: JSON.parse,
    }),
    full,
  );
  assert.equal(
    suites.strategy["fail-fast"],
    false,
    "one failed suite must not cancel sibling evidence",
  );
});

test("the actual inventory shell rejects empty full profiles and unassigned authored tests", (t) => {
  for (const input of [
    payload([]),
    payload([{ id: "scenario:a", profile: "scenario" }]),
    payload([{ id: "node:a", profile: "full" }], ["web/lost.test.mjs"]),
  ]) {
    const child = discover(t, input);
    assert.notEqual(child.status, 0, child.stdout + child.stderr);
    assert.equal(child.output, "", "invalid inventory cannot produce a successful matrix output");
  }
});

test("the actual final gate shell accepts only successful inventory and suites", (t) => {
  assert.deepEqual([...gate.needs].sort(), ["inventory", "suites"]);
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
  for (const first of ["success", "failure", "cancelled", "skipped", ""]) {
    for (const second of ["success", "failure", "cancelled", "skipped", ""]) {
      const context = { needs: { inventory: { result: first }, suites: { result: second } } };
      const values = Object.fromEntries(
        Object.entries(gate.env).map(([key, value]) => [key, evaluate(value, context)]),
      );
      const child = shell(gate.steps.map((step) => step.run).join("\n"), root, values);
      assert.equal(
        child.status === 0,
        first === "success" && second === "success",
        `${first}/${second}`,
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
      Number(evaluate(seconds.replace(/^(["'])(.*)\1$/, "$2"), { github: { event_name } })),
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

test("workspace readiness probes the TCP server before the runner's second poll", () => {
  const { options, env } = suites.services.postgres;
  const { hostname, pathname } = new URL(suites.env.DATABASE_URL);
  assert.ok(
    options.includes(
      `--health-cmd "pg_isready -h ${hostname} -U ${env.POSTGRES_USER} -d ${pathname.slice(1)}"`,
    ),
    "the temporary socket-only init server must not satisfy readiness",
  );
  assert.match(options, /--health-timeout 1s\b/);
  const interval = Number(options.match(/--health-interval (\d+)ms\b/)?.[1]);
  const retries = Number(options.match(/--health-retries (\d+)\b/)?.[1]);
  assert.ok(interval > 0 && interval <= 500);
  assert.equal(interval * retries, 10_000, "keep the ten-second health check window");
});

test("workspace pulls pgvector during checkout and requires a healthy job-local server before setup ends", (t) => {
  const byId = (id) => suiteSteps.find((step) => step.id === id);
  const pull = byId("workspace_pg_pull");
  const start = byId("workspace_pg_start");
  const ready = byId("workspace_pg_ready");
  const stop = byId("workspace_pg_stop");
  const checkout = suiteSteps.findIndex((step) => step.uses?.startsWith("actions/checkout@"));
  const budget = suiteSteps.findIndex((step) => step.name === "Enforce complete setup budget");
  const at = (step) => suiteSteps.indexOf(step);
  assert.ok(at(pull) > 0 && at(pull) < checkout && checkout < at(start));
  assert.ok(at(start) < at(ready) && at(ready) < budget && at(stop) > runIndex);
  const postgres = suites.services.postgres;
  for (const [id, kind, service] of [
    ["rust:workspace", "rust", false],
    ["node:scripts:handbook", "node", true],
    ["rust:extra", "rust", true],
    ["node:scripts", "node", false],
  ]) {
    const context = { matrix: { suite: { id, kind } } };
    for (const step of [pull, start, ready])
      assert.equal(evaluate(step.if, context), id === "rust:workspace");
    assert.equal(Boolean(evaluate(postgres.image, context)), service);
  }
  assert.deepEqual(start.env.POSTGRES_USER, postgres.env.POSTGRES_USER);
  assert.equal(start.env.POSTGRES_PASSWORD, postgres.env.POSTGRES_PASSWORD);
  assert.equal(start.env.POSTGRES_DB, postgres.env.POSTGRES_DB);
  assert.ok(start.run.replaceAll(/\\\s*\n\s*/g, "").includes(postgres.options));
  assert.match(stop.if, /always\(\).*workspace_pg_start.outputs.container/);
  assert.equal(start.env.STATE, "${{ steps.workspace_pg_pull.outputs.state }}");
  for (const step of [ready, stop])
    assert.equal(step.env.CONTAINER, "${{ steps.workspace_pg_start.outputs.container }}");
  const root = fixture(t);
  const output = join(root, "output");
  const environment = {
    PATH: root + ":" + env.PATH,
    GITHUB_OUTPUT: output,
    RUNNER_TEMP: root,
    CI_SETUP_STARTED: String(Math.floor(Date.now() / 1000)),
  };
  const docker = join(root, "docker");
  writeFileSync(
    docker,
    `#!/bin/bash
set -eu
case "$1" in
  pull) test "$2" = pgvector/pgvector:pg16; exit "$PULL_EXIT" ;;
  run)
    [[ "$*" == *"--pull=never"* && "$*" == *"127.0.0.1:5432:5432"* && "$*" == *"pgvector/pgvector:pg16" ]]
    [[ "$*" == *"-e POSTGRES_USER -e POSTGRES_PASSWORD -e POSTGRES_DB"* ]]
    echo database-id ;;
  inspect) [[ "$*" == *database-id ]]; echo "$HEALTH" ;;
  stop) test "$2" = database-id ;;
  *) exit 1 ;;
esac
`,
    { mode: 0o755 },
  );
  for (const code of [45, 0]) {
    writeFileSync(output, "");
    const launched = shell(pull.run, root, { ...environment, PULL_EXIT: String(code) });
    assert.equal(launched.status, 0, launched.stderr);
    const state = readFileSync(output, "utf8").trim().split("=")[1];
    const result = shell(start.run, root, { ...environment, ...start.env, STATE: state });
    assert.equal(result.status, code, result.stderr);
  }
  assert.match(readFileSync(output, "utf8"), /container=database-id/);
  const active = { ...environment, CONTAINER: "database-id" };
  for (const health of ["healthy", "unhealthy", ""]) {
    const result = shell(ready.run, root, { ...active, HEALTH: health });
    assert.equal(result.status === 0, health === "healthy", result.stderr);
  }
  assert.equal(
    shell(ready.run, root, { ...active, HEALTH: "starting", CI_SETUP_STARTED: "0" }).status,
    124,
  );
  assert.equal(
    shell(start.run, root, { ...environment, STATE: root, CI_SETUP_STARTED: "0" }).status,
    124,
  );
  assert.equal(shell(stop.run, root, active).status, 0);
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

test("script shards retain source, recovery inputs and manifests without archived builds or media", (t) => {
  const checkout = suiteSteps.find((step) => step.uses?.startsWith("actions/checkout@")).with;
  const paths = template(checkout["sparse-checkout"], {
    matrix: { suite: { id: "node:scripts" } },
    env: suites.env,
  });
  const result = shell(
    `
    git init -q
    keep="scripts/a.test.mjs web_interface/company-os-harness-atlas.js claudedocs/runtime-baseline.json
          claudedocs/2026-10-13-zeron-desktop-qa/run/package.json
          tasks/session-integration-recovery-01a134ae/human-inventory/fixture/migrations/source.sql"
    omit="claudedocs/zeron-pi-review-01a11964/verification/native-transport/transport-tests
          claudedocs/2026-10-13-zeron-desktop-qa/run/C7/trace.json
          dogfood-output/company-os-desktop/screenshots/01-launch.png
          Skills-Keychain-mascot-scene.glb CompanyConsoleAd.mp4
          web/remotion-company-console-ad/public/skills-keychain-mascot-scene.glb"
    for file in $keep $omit; do mkdir -p "$(dirname "$file")"; touch "$file"; done
    git add -f -- $keep $omit
    git -c user.name=Fixture -c user.email=fixture@example.org commit -qm initial
    printf '%s' "$PATTERNS" | git sparse-checkout set --no-cone --stdin
    for file in $keep; do test -f "$file" || { echo "missing $file"; exit 1; }; done
    for file in $omit; do
      git ls-files --error-unmatch -- "$file" >/dev/null
      test ! -f "$file" || { echo "unexpected $file"; exit 1; }
    done
    `,
    fixture(t),
    { PATTERNS: paths },
  );
  assert.equal(result.status, 0, result.stdout + result.stderr);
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
    ctx.steps.workspace_probe = { outputs: { "cache-hit": "" } };
    ctx.steps.cold_market = ctx.steps.cold_console = { outputs: { modules: "", browser: "" } };
    ctx.steps[`cold_${app}`] = { outputs };
    const needs = { suites: { outputs: values(suites.outputs) } };
    assert.equal(evaluate(seed.if, { ...ctx, needs }), true);
    assert.equal(
      evaluate(seed.if, {
        ...ctx,
        needs: {
          suites: {
            outputs: Object.fromEntries(Object.keys(suites.outputs).map((key) => [key, ""])),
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

test("the main-only cache seed compiles all workspace libraries with the real test profile", (t) => {
  const seed = workflow.jobs["seed-workspace"];
  assert.equal(seed.needs, "suites");
  assert.equal(
    suites.outputs.workspace_cache_hit,
    "${{ steps.workspace_probe.outputs.cache-hit }}",
  );
  const shouldSeed = (github, hit, cancelled = false) =>
    evaluate(seed.if, {
      github,
      needs: { suites: { outputs: { workspace_cache_hit: hit } } },
      cancelled: () => cancelled,
    });
  for (const [event_name, ref, expected] of [
    ["push", "refs/heads/main", true],
    ["push", "refs/heads/feature", false],
    ["pull_request", "refs/pull/1/merge", false],
    ["workflow_dispatch", "refs/heads/main", false],
    ["merge_group", "refs/heads/gh-readonly-queue/main/pr-1", false],
  ]) {
    const github = { event_name, ref };
    assert.equal(shouldSeed(github, "false"), expected);
    assert.equal(shouldSeed(github, "true"), false);
    assert.equal(shouldSeed(github, ""), false);
    assert.equal(shouldSeed(github, "false", true), false);
  }
  const checkout = seed.steps.find((s) => s.uses?.startsWith("actions/checkout@"));
  assert.equal(checkout.with["sparse-checkout"], suites.env.WORKSPACE_CHECKOUT);
  assert.equal(checkout.with.submodules, "recursive");
  assert.equal(checkout.with["persist-credentials"], false);
  const probe = suiteSteps.find((s) => s.id === "workspace_probe");
  const writer = seed.steps.find((s) => s.id === "workspace_seed");
  const restore = suiteSteps.find((s) => s.id === "rust_cache");
  assert.equal(writer.uses, restore.uses);
  assert.equal(probe.uses, restore.uses);
  assert.equal(writer.with["shared-key"], "workspace-test-libs-v1");
  assert.equal(probe.with["shared-key"], writer.with["shared-key"]);
  assert.equal(probe.with["lookup-only"], true);
  assert.equal(probe.with["save-if"], false);
  assert.equal(writer.with["cache-on-failure"], false);
  assert.equal(writer.with["cache-workspace-crates"], false);
  assert.ok(suiteSteps.indexOf(probe) < suiteSteps.indexOf(restore));
  for (const id of ["rust:workspace", "node:scripts:desktop-binding", "node:scripts"]) {
    assert.equal(evaluate(probe.if, { matrix: { suite: { id } } }), id === "rust:workspace");
  }
  const build = seed.steps.at(-1);
  assert.ok(seed.steps.indexOf(writer) < seed.steps.indexOf(build));
  assert.equal(
    build.run.trim(),
    "bash scripts/cargo-reliable.sh test --workspace --lib --locked --no-run",
  );
  for (const hit of ["true", "false", ""]) {
    const steps = { workspace_seed: { outputs: { "cache-hit": hit } } };
    assert.equal(evaluate(build.if, { steps }), hit !== "true");
  }
  const root = fixture(t);
  const output = join(root, "settings");
  const settings = seed.steps.find((s) => s.run?.includes("CARGO_BUILD_JOBS"));
  assert.ok(seed.steps.indexOf(settings) < seed.steps.indexOf(writer));
  const result = shell(settings.run, root, { GITHUB_ENV: output });
  assert.equal(result.status, 0, result.stderr);
  assert.match(readFileSync(output, "utf8"), /^HSM_CARGO_TEST_JOBS=(\d+)\nCARGO_BUILD_JOBS=\1$/m);
});

test("only workspace PRs borrow the read-only cognitive dependency cache", (t) => {
  const index = suiteSteps.findIndex((step) => step.id === "rust_cache");
  assert.ok(index > 0 && index < prepareIndex);
  const cache = suiteSteps[index];
  const key = (id, event_name) =>
    evaluate(suites.env.CI_RUST_CACHE_KEY, {
      matrix: { suite: { id } },
      github: { event_name },
      format: (template, value) => template.replace("{0}", value),
    });
  assert.match(cache.uses, /^Swatinem\/rust-cache@/);
  for (const event of ["push", "pull_request", "merge_group"]) {
    const fallback = key("rust:workspace", event);
    for (const hit of ["true", "false", ""]) {
      const steps = { workspace_probe: { outputs: { "cache-hit": hit } } };
      const selected = evaluate(cache.with["shared-key"], {
        steps,
        env: { CI_RUST_CACHE_KEY: fallback },
      });
      assert.equal(selected, hit === "true" ? "workspace-test-libs-v1" : fallback);
    }
  }
  assert.equal(key("rust:workspace", "pull_request"), "cognitive-default");
  // rust-cache fingerprints RUST* and CARGO* even for sparse-checkout strings.
  // A checkout-only variable produced a different key with the same lockfiles.
  assert.deepEqual(
    Object.keys(suites.env).filter((k) => /^(RUST|CARGO)/.test(k)),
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
    evaluate(suiteSteps[stack].if, { matrix: { suite: { id: "rust:workspace" } } }),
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
  for (const cache of ["cognitive-default", "full-rust:workspace"]) {
    writeFileSync(envFile, "");
    const workspace = execute({}, cache);
    assert.equal(workspace.status, 0, workspace.stderr);
    const settings = readFileSync(envFile, "utf8");
    assert.match(settings, /^HSM_CARGO_TEST_JOBS=(\d+)\nCARGO_BUILD_JOBS=\1$/m);
    assert.equal(suites.env.RUST_MIN_STACK, undefined);
    assert.doesNotMatch(settings, /RUST_MIN_STACK/);
  }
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

test("Console traces overlap compilation without dropping type checks or the standalone build", () => {
  const build = suiteSteps.find((step) => step.name === "Company Console production build");
  assert.equal(build.env.HSM_NEXT_PARALLEL_BUILD, "1");
  assert.match(build.run, /--seconds 150 --label console-build -- bun run build$/);
  const config = new URL("../web/company-console/next.config.mjs", import.meta.url);
  const load = (enabled) => {
    const result = spawnSync(
      process.execPath,
      [
        "--input-type=module",
        "-e",
        `import app from "${config.href}"; console.log(JSON.stringify(app))`,
      ],
      { env: { ...env, HSM_NEXT_PARALLEL_BUILD: enabled }, encoding: "utf8" },
    );
    assert.equal(result.status, 0, result.stderr);
    return JSON.parse(result.stdout);
  };
  const ci = load("1");
  assert.equal(ci.experimental.webpackBuildWorker, true);
  assert.equal(ci.experimental.parallelServerBuildTraces, true);
  assert.equal(ci.experimental.parallelServerCompiles, true);
  assert.equal(ci.output, "standalone");
  assert.ok(!ci.typescript?.ignoreBuildErrors);
  assert.deepEqual(ci.outputFileTracingIncludes, load("0").outputFileTracingIncludes);
  assert.ok(!load("0").experimental?.parallelServerBuildTraces);
});

test("Console browser checks require both real desktop documents from this build", (t) => {
  const index = suiteSteps.findIndex((step) => step.id === "native_openui");
  const clock = suiteSteps.findIndex((step) => step.run?.includes("CI_RUNNING_STARTED="));
  assert.ok(clock >= 0 && index > clock && index < runIndex);
  const step = suiteSteps[index];
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:console-orphans" } } }), true);
  assert.match(step.run, /cargo test --locked --lib --manifest-path/);
  const root = fixture(t);
  for (const file of [
    "external/company-os-desktop/crates/ui/src/openui_visualization.rs",
    "integrations/company-os-openui/dist/renderer.js",
    "web/company-console/public/vendor/openui/renderer.js",
  ]) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), "fixture");
  }
  const bin = join(root, "bin");
  const docs = join(root, ".github/actions/desktop-source/openui/target/documents");
  mkdirSync(bin);
  mkdirSync(docs, { recursive: true });
  const file = join(root, "env");
  const build = join(bin, "cargo");
  writeFileSync(build, "#!/bin/sh\nexit 0\n", { mode: 0o755 });
  const consoleRoot = join(root, "web/company-console");
  assert.equal(step["working-directory"], "web/company-console");
  const pack = join(consoleRoot, "scripts/package-oss-surface.mjs");
  mkdirSync(dirname(pack), { recursive: true });
  writeFileSync(
    pack,
    'import assert from "node:assert/strict"; assert.equal(process.argv[2], "package");',
  );
  const run = () =>
    shell(step.run, consoleRoot, {
      PATH: `${bin}:${env.PATH}`,
      GITHUB_WORKSPACE: root,
      GITHUB_ENV: file,
    });
  for (const name of ["revenue.html", "compiled.html"]) {
    assert.notEqual(run().status, 0);
    writeFileSync(join(docs, name), "proof");
  }
  assert.equal(run().status, 0);
  assert.deepEqual(readFileSync(file, "utf8").trim().split("\n"), [
    `COMPANY_OS_OPENUI_NATIVE_DOCUMENT=${docs}/revenue.html`,
    `COMPANY_OS_OPENUI_COMPILED_DOCUMENT=${docs}/compiled.html`,
    `COMPANY_OS_OPENUI_INTERACTIVE_NATIVE_DOCUMENT=${docs}/compiled.html`,
  ]);
  writeFileSync(build, "#!/bin/sh\nexit 42\n");
  assert.equal(run().status, 42);
  writeFileSync(build, "#!/bin/sh\nexit 0\n");
  writeFileSync(pack, "process.exit(43)");
  assert.equal(run().status, 43);
  writeFileSync(pack, "process.exit(0)");
  writeFileSync(join(root, "integrations/company-os-openui/dist/renderer.js"), "different");
  assert.notEqual(run().status, 0);
});

test("Anatomy verifies the native browser on Linux before publishing its path", (t) => {
  const start = suiteSteps.findIndex((step) => step.id === "start_native_chrome");
  const checkout = suiteSteps.findIndex((step) => step.uses?.startsWith("actions/checkout@"));
  const index = suiteSteps.findIndex((step) => step.id === "native_chrome");
  const budget = suiteSteps.findIndex((step) => step.name === "Enforce complete setup budget");
  assert.ok(0 < start && start < checkout && checkout < prepareIndex);
  assert.ok(index > prepareIndex && index < budget && budget < runIndex);
  const step = suiteSteps[index];
  assert.equal(step.env.STATE, "${{ steps.start_native_chrome.outputs.state }}");
  for (const candidate of [suiteSteps[start], step]) {
    for (const id of ["node:skills/anatomy/scripts", "package:web/company-console"]) {
      for (const os of ["Linux", "macOS"]) {
        assert.equal(
          evaluate(candidate.if, { matrix: { suite: { id } }, runner: { os } }),
          os === "Linux" && id === "node:skills/anatomy/scripts",
        );
      }
    }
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
  *" --headless=new "*" --dump-dom about:blank "*) ;;
  *) exit 12 ;;
esac
for i in $(seq 1 100); do
  if test -f "$READY"; then exit "$NATIVE_STATUS"; fi
  sleep 0.02
done
exit 13
`,
  );
  chmodSync(bin, 0o755);
  const launch = (status) => {
    const resultPath = join(root, "result-" + status);
    const ready = join(root, "setup-" + status);
    const child = shell(suiteSteps[start].run, root, {
      GITHUB_ENV: output,
      GITHUB_OUTPUT: resultPath,
      RUNNER_TEMP: root,
      PATH: root + ":" + env.PATH,
      READY: ready,
      NATIVE_STATUS: String(status),
    });
    assert.equal(child.status, 0, child.stderr);
    assert.equal(readFileSync(output, "utf8"), "");
    const state = readFileSync(resultPath, "utf8").trim().slice("state=".length);
    writeFileSync(ready, "prepared");
    return shell(step.run, root, {
      GITHUB_ENV: output,
      STATE: state,
      CI_SETUP_STARTED: String(Math.floor(Date.now() / 1000)),
    });
  };
  assert.equal(launch(1).status, 1);
  assert.equal(readFileSync(output, "utf8"), "");
  const expired = shell(step.run, root, { STATE: root, CI_SETUP_STARTED: "0", GITHUB_ENV: output });
  assert.equal(expired.status, 124);
  assert.equal(readFileSync(output, "utf8"), "");
  assert.equal(launch(0).status, 0);
  assert.equal(readFileSync(output, "utf8").trim(), "CHROME_PATH=" + bin);
});

test("the full matrix runs the executor package on Linux and its Seatbelt cases on macOS", () => {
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
      payload([{ id: `node:${directory}`, profile: "full", inputs: files }]),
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
  const writeFixture = (file) =>
    writeFileSync(
      join(root, file),
      `import test from "node:test";
      import { appendFileSync } from "node:fs";
      test("fixture", () => appendFileSync(process.env.SEEN, "${file}\\n"));`,
    );
  for (const file of files) writeFixture(file);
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
  assert.ok(first.files().includes(files[2]) && !first.files().includes(files[0]));
  assert.ok(second.files().includes(files[0]) && !second.files().includes(files[2]));
  assert.deepEqual([...first.files(), ...second.files()].sort(), files);
  for (const shard of ["0/2", "3/2", "1", "5/5"]) {
    const refused = run(shard);
    assert.equal(refused.status, 2, shard);
    assert.match(refused.stderr, /(invalid|empty) scripts shard/);
  }

  // The six longest hosted files need separate workers even alongside other slow files.
  const longest = [
    "br-bv-tldraw-generator",
    "mutation-auth-gate",
    "mutation-auth-human-locks",
    "company-os-mutation-receipt-coverage",
    "mutation-auth-issuers",
    "mutation-auth-classes",
  ].map((name) => `scripts/${name}.test.mjs`);
  const expanded = [...new Set([...files, ...longest, "scripts/company-os-state-home.test.mjs"])];
  for (const file of expanded) writeFixture(file);
  assert.equal(shell("git add scripts", root).status, 0);
  const seen = [];
  for (let i = 1; i <= 6; i++) {
    const result = run(`${i}/6`);
    assert.equal(result.status, 0, result.stderr);
    const selected = result.files();
    assert.equal(selected.filter((file) => longest.includes(file)).length, 1, selected.join(", "));
    seen.push(...selected);
  }
  assert.deepEqual(seen.sort(), expanded.sort());
});

test("focused setup checkouts retain inventory, runtime dependencies and cross-package fixtures", (t) => {
  const checkout = suiteSteps.find((step) => step.uses?.startsWith("actions/checkout@")).with;
  const archived = "tasks/session-integration-recovery-01a134ae/human-inventory";
  for (const [id, files] of [
    ...["fixture", "recognition-red"].map((snapshot) => [
      `node:${archived}/${snapshot}/scripts`,
      [
        "scripts/ci-recovery-human.mjs",
        "scripts/ci-recovery-replay.mjs",
        `${archived}/frozen-input-pins.json`,
        `${archived}/proof.json`,
        `${archived}/fixture/scripts/company-os-mutation-auth-inventory.mjs`,
        `${archived}/recognition-red/scripts/company-os-mutation-auth-inventory.mjs`,
        `${archived}/${snapshot}/migrations/001.sql`,
        `${archived}/${snapshot}/src/company_os/http_ops.rs`,
      ].join(" "),
    ]),
    [
      "python:services/agent-decision-audit/tests:unittest",
      "services/agent-decision-audit/decision-audit.py services/agent-decision-audit/decision_audit/audit.py services/agent-decision-audit/examples/synthetic.trace-pack.json services/agent-decision-audit/tests/test_audit.py services/requirements.txt",
    ],
    [
      "node:web/research/sources/espn",
      "web/research/sources/espn/espn.mjs web/research/sources/espn/manifest.json",
    ],
    [
      "node:web/research/sources/london-strategic-edge",
      "web/research/sources/london-strategic-edge/london-strategic-edge.mjs",
    ],
    [
      "rust:workspace",
      "Cargo.toml Cargo.lock .cargo/config.toml src/lib.rs crates/a/src/lib.rs tests/workspace.rs claudedocs/runtime-baseline.json",
    ],
    [
      "node:skills/anatomy/scripts",
      "skills/anatomy/scripts/drive.mjs web/company-console/bun.lock",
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
      "package:services/vendor-cli-shim",
      "services/vendor-cli-shim/bun.lock services/vendor-cli-shim/tsconfig.json services/vendor-cli-shim/src/index.ts services/vendor-cli-shim/src/providers/usage.ts",
    ],
    [
      "package:web/market-desk",
      "web/market-desk/server.mjs web/research/core/desk-extensions.mjs docs/company-os/schema.json",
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
      for file in $FILES dogfood-output/video.mp4; do mkdir -p "$(dirname "$file")"; touch "$file"; done
      git add -f .
      git -c user.name=Fixture -c user.email=fixture@example.org commit -qm initial
      printf '%s' "$PATTERNS" | git sparse-checkout set --no-cone --stdin
      test ! -f dogfood-output/video.mp4
      for file in $FILES; do test -f "$file" || { echo "missing $file"; exit 1; }; done
    `,
      fixture(t),
      {
        PATTERNS: paths,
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

test("script suites import the tracked Beads ledger before concurrent readers start", (t) => {
  const index = suiteSteps.findIndex((step) => step.id === "scripts_ledger");
  assert.ok(index > suiteSteps.findIndex((step) => step.id === "scripts_br") && index < runIndex);
  assert.ok(index > suiteSteps.findIndex((step) => step.run?.includes("CI_RUNNING_STARTED=")));
  const step = suiteSteps[index];
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:scripts" } } }), true);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "rust:workspace" } } }), false);
  const root = fixture(t);
  const ledger = join(root, ".beads/issues.jsonl");
  const wrapper = join(root, "scripts/br-governed.mjs");
  mkdirSync(dirname(ledger), { recursive: true });
  mkdirSync(dirname(wrapper), { recursive: true });
  writeFileSync(ledger, '{"id":"fixture"}\n');
  assert.equal(shell("git init -q && git add -f .beads/issues.jsonl", root).status, 0);
  const run = (body) => {
    writeFileSync(
      wrapper,
      `import {writeFileSync} from "node:fs";
      if (process.argv.slice(2).join(" ") !== "sync --import-only --json") process.exit(2);
      ${body}`,
    );
    return shell(step.run, root, { GITHUB_WORKSPACE: root });
  };
  assert.equal(run("process.exit(19)").status, 19);
  assert.notEqual(run("").status, 0);
  const create = "writeFileSync('.beads/beads.db','fixture');";
  assert.equal(run(create).status, 0);
  assert.notEqual(run(create + "writeFileSync('.beads/issues.jsonl','');").status, 0);
});

test("script runners verify Beads before executing or publishing it", (t) => {
  const step = suiteSteps.find((candidate) => candidate.id === "scripts_br");
  assert.ok(step && suiteSteps.indexOf(step) < prepareIndex);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:scripts" } } }), true);
  assert.equal(evaluate(step.if, { matrix: { suite: { id: "node:console-orphans" } } }), false);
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

test("workspace stable update overlaps checkout and fails closed before pinned setup", (t) => {
  const start = suiteSteps.findIndex((step) => step.id === "workspace_rust");
  const checkout = suiteSteps.findIndex((step) => step.uses?.startsWith("actions/checkout@"));
  const joinUpdate = suiteSteps.findIndex(
    (step) => step.env?.STATE === "${{ steps.workspace_rust.outputs.state }}",
  );
  const toolchain = suiteSteps.findIndex((step) =>
    step.uses?.startsWith("dtolnay/rust-toolchain@"),
  );
  assert.ok(0 < start && start < checkout && checkout < joinUpdate && joinUpdate < toolchain);
  for (const step of [suiteSteps[start], suiteSteps[joinUpdate]]) {
    for (const id of ["rust:workspace", "node:scripts:desktop-binding", "node:scripts"]) {
      assert.equal(evaluate(step.if, { matrix: { suite: { id } } }), id === "rust:workspace");
    }
  }

  const root = fixture(t);
  const rustup = join(root, "rustup");
  writeFileSync(
    rustup,
    `#!/bin/bash
set -eu
echo "$*"
for i in {1..100}; do
  if test -f "$GATE"; then exit "$RESULT"; fi
  sleep 0.05
done
exit 99
`,
    { mode: 0o755 },
  );
  for (const result of [0, 17]) {
    const output = join(root, "output-" + result);
    const gate = join(root, "gate-" + result);
    const child = shell(suiteSteps[start].run, root, {
      RUNNER_TEMP: root,
      PATH: root + ":" + env.PATH,
      GITHUB_OUTPUT: output,
      GATE: gate,
      RESULT: String(result),
    });
    assert.equal(child.status, 0, child.stderr);
    const state = readFileSync(output, "utf8").trim().slice("state=".length);
    writeFileSync(gate, "checkout finished");
    const joined = shell(suiteSteps[joinUpdate].run, root, {
      STATE: state,
      CI_SETUP_STARTED: String(Math.floor(Date.now() / 1000)),
    });
    assert.equal(joined.status, result, joined.stderr);
    assert.equal(
      joined.stdout.trim(),
      "toolchain install stable --profile minimal --no-self-update",
    );
  }
  writeFileSync(join(root, "install.log"), "unfinished");
  const expired = shell(suiteSteps[joinUpdate].run, root, { STATE: root, CI_SETUP_STARTED: "0" });
  assert.equal(expired.status, 124);
  assert.match(expired.stdout, /unfinished/);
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

test("the console serves its built renderer to browser fixtures and preserves a red suite", (t) => {
  const root = fixture(t);
  const run = template(suiteSteps[runIndex].run, {
    matrix: { suite: { id: "node:console-orphans" } },
    github: { event_name: "pull_request" },
  });
  writeFileSync(
    join(root, "node"),
    `#!/bin/bash
set -eu
if [[ "$1" == web/company-console/.next/standalone/server.js ]]; then
  test "$HOSTNAME:$PORT" = 127.0.0.1:3050
  test -z "$HSM_CONSOLE_URL"
  echo "$$" > started
  exec sleep 15
fi
test "$1" = scripts/ci-budget.mjs
test "$HSM_CONSOLE_URL" = http://127.0.0.1:3050
test -f ready
exit 42
`,
    { mode: 0o755 },
  );
  writeFileSync(
    join(root, "curl"),
    `#!/bin/bash
set -eu
[[ "$*" == *http://127.0.0.1:3050/vendor/openui/renderer.js* ]]
for i in {1..100}; do
  if [[ -s started ]]; then touch ready; exit 0; fi
  sleep 0.01
done
exit 1
`,
    { mode: 0o755 },
  );
  const result = shell(run, root, { PATH: root + ":" + env.PATH, HSM_CONSOLE_URL: "" });
  assert.equal(result.status, 42, result.stderr);
  const pid = Number(readFileSync(join(root, "started"), "utf8"));
  assert.throws(() => process.kill(pid, 0), { code: "ESRCH" });
});

test("both historical validators have distinct clocks for every named-case partition", (t) => {
  const snapshots = ["fixture", "recognition-red"].map((name) => ({
    id: "node:tasks/session-integration-recovery-01a134ae/human-inventory/" + name + "/scripts",
    profile: "full",
    inputs: ["inventory.test.mjs"],
  }));
  const result = discover(t, payload(snapshots));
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

test("only cold hosted Linux Market Desk installs unpack into fresh memory-backed storage", (t) => {
  const step = suiteSteps.find((s) => s.id === "market_storage");
  const restore = suiteSteps.findIndex((s) => s.id === "dependencies");
  const at = suiteSteps.indexOf(step);
  assert.ok(restore >= 0 && restore < at && at < prepareIndex);
  const active = (id, hit, environment = "github-hosted", os = "Linux") =>
    evaluate(step.if, {
      matrix: { suite: { id } },
      runner: { environment, os },
      steps: { dependencies: { outputs: { "cache-hit": hit } } },
    });
  const desk = "package:web/market-desk";
  assert.equal(active(desk, ""), true);
  assert.equal(active(desk, "false"), true);
  assert.equal(active(desk, "true"), false);
  assert.equal(active(desk, "", "self-hosted"), false);
  assert.equal(active(desk, "", "github-hosted", "macOS"), false);
  assert.equal(active("package:web/company-console", ""), false);
  const workers = (id, outcome) =>
    evaluate(suiteSteps[prepareIndex].env.UV_THREADPOOL_SIZE, {
      matrix: { suite: { id } },
      steps: { market_storage: { outcome } },
    });
  assert.equal(workers(desk, "success"), "2");
  assert.equal(workers(desk, "skipped"), "16");
  assert.equal(workers("package:web/company-console", "skipped"), "4");
  assert.equal(workers("package:services/companyos-pi-durable", "skipped"), "16");
  const root = realpathSync(fixture(t));
  const target = join(root, "web/market-desk/node_modules");
  mkdirSync(dirname(target), { recursive: true });
  const shim = join(root, "sudo");
  writeFileSync(shim, '#!/bin/sh\nprintf "%s\\n" "$@" > mount.args\nexit 73\n', { mode: 0o755 });
  const run = () => shell(step.run, root, { GITHUB_WORKSPACE: root, PATH: root + ":" + env.PATH });
  assert.equal(run().status, 73, "mount failure must fail setup");
  const args = readFileSync(join(root, "mount.args"), "utf8").trim().split("\n");
  assert.deepEqual(args.slice(0, 5), ["-n", "mount", "-t", "tmpfs", "-o"]);
  assert.match(args[5], /size=2G,nr_inodes=500000,nosuid,nodev,uid=\d+,gid=\d+,mode=0755/);
  assert.deepEqual(args.slice(6), ["tmpfs", target]);
  writeFileSync(join(target, "preserve"), "existing");
  assert.equal(run().status, 1, "never cover existing modules");
  assert.equal(readFileSync(join(target, "preserve"), "utf8"), "existing");

  const fresh = realpathSync(fixture(t));
  mkdirSync(join(fresh, "web/market-desk"), { recursive: true });
  writeFileSync(join(fresh, "sudo"), "#!/bin/sh\nexit 0\n", { mode: 0o755 });
  writeFileSync(
    join(fresh, "mktemp"),
    '#!/bin/sh\n[ "$*" = "-d /dev/shm/hsm-npm.XXXXXXXX" ] || exit 72\necho /dev/shm/hsm-npm.testcase\n',
    { mode: 0o755 },
  );
  const output = join(fresh, "env");
  const result = shell(step.run, fresh, {
    GITHUB_WORKSPACE: fresh,
    GITHUB_ENV: output,
    PATH: fresh + ":" + env.PATH,
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(readFileSync(output, "utf8"), "npm_config_cache=/dev/shm/hsm-npm.testcase\n");
});
