import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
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
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const actionPath =
  process.env.HSM_NODE_DEPENDENCIES_ACTION ??
  fileURLToPath(new URL("../.github/actions/node-dependencies/action.yml", import.meta.url));
const action = readFileSync(actionPath, "utf8");
const budget = fileURLToPath(new URL("./ci-budget.mjs", import.meta.url));
const cleanEnv = Object.fromEntries(
  Object.entries(process.env).filter(
    ([key]) => !key.startsWith("GIT_") && key !== "NODE_TEST_CONTEXT",
  ),
);

function step(id) {
  const lines = action.split("\n");
  const start = lines.indexOf(`    - id: ${id}`);
  assert.ok(start >= 0, `missing public action step ${id}`);
  const next = lines.findIndex((line, index) => index > start && line.startsWith("    - "));
  return lines.slice(start, next < 0 ? lines.length : next);
}

function shell(id) {
  const lines = step(id);
  const start = lines.findIndex((line) => line.trim() === "run: |");
  assert.ok(start >= 0, `missing public shell for ${id}`);
  return lines
    .slice(start + 1)
    .map((line) => line.replace(/^        /, ""))
    .join("\n");
}

function fixture(t, { manager, locks = ["package-lock.json"] } = {}) {
  const root = mkdtempSync(join(tmpdir(), "hsm-node-dependencies-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const directory = "apps/with space";
  const packageRoot = join(root, directory);
  const bin = join(root, "external installers");
  const calls = join(root, "calls.jsonl");
  mkdirSync(packageRoot, { recursive: true });
  mkdirSync(bin);
  const manifest = {
    dependencies: { fixture: "1.0.0" },
    ...(manager ? { packageManager: manager } : {}),
  };
  writeFileSync(join(packageRoot, "package.json"), JSON.stringify(manifest));
  for (const lock of locks) writeFileSync(join(packageRoot, lock), "fixture lock\n");
  execFileSync("git", ["init", "-q"], { cwd: root, env: cleanEnv });
  execFileSync("git", ["add", "--", directory], { cwd: root, env: cleanEnv });
  for (const executable of ["npm", "bun"]) {
    const path = join(bin, executable);
    writeFileSync(
      path,
      `#!/usr/bin/env node
const fs = require("node:fs");
if (process.argv[2] === "--version") { console.log("1.4.4"); process.exit(Number(process.env.VERSION_EXIT || 0)); }
fs.appendFileSync(process.env.INSTALL_CALLS, JSON.stringify({ manager: ${JSON.stringify(executable)}, args: process.argv.slice(2) }) + "\\n");
if (!Number(process.env.INSTALL_EXIT || 0) && process.env.OMIT_NODE_MODULES !== "true") fs.mkdirSync("node_modules", { recursive: true });
process.exit(Number(process.env.INSTALL_EXIT || 0));
`,
    );
    chmodSync(path, 0o755);
  }
  const output = join(root, "output");
  const summary = join(root, "summary");
  const env = {
    ...cleanEnv,
    PATH: `${bin}:${process.env.PATH}`,
    PACKAGE_DIRECTORY: directory,
    GITHUB_OUTPUT: output,
    GITHUB_STEP_SUMMARY: summary,
    BUDGET_SCRIPT: budget,
    INSTALL_CALLS: calls,
  };
  const run = (id, extra = {}) =>
    spawnSync("bash", ["-c", shell(id)], {
      cwd: id === "identity" ? root : packageRoot,
      env: { ...env, ...extra },
      encoding: "utf8",
    });
  const identify = () => {
    const result = run("identity");
    assert.equal(result.status, 0, result.stdout + result.stderr);
    return Object.fromEntries(
      readFileSync(output, "utf8")
        .trim()
        .split("\n")
        .map((line) => line.split("=")),
    );
  };
  const recorded = () =>
    existsSync(calls) ? readFileSync(calls, "utf8").trim().split("\n").map(JSON.parse) : [];
  return { root, packageRoot, output, summary, run, identify, recorded };
}

test("a verified exact cache hit never invokes an installer", (t) => {
  const repo = fixture(t);
  const identity = repo.identify();
  assert.equal(identity.node, process.version);
  assert.equal(identity.bun, "1.4.4");
  mkdirSync(join(repo.packageRoot, "node_modules"));
  const result = repo.run("verify", {
    CACHE_HIT: "true",
    MANAGER: identity.manager,
    INSTALL_EXIT: "7",
  });
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(repo.recorded(), []);
  assert.match(readFileSync(repo.summary, "utf8"), /cache hit: true/);
});

for (const [name, options, manager, args] of [
  ["npm", {}, "npm", ["ci"]],
  ["Bun tracked lock", { locks: ["bun.lock"] }, "bun", ["install", "--frozen-lockfile"]],
  [
    "explicit Bun",
    { manager: "bun@1.4.4", locks: ["bun.lockb"] },
    "bun",
    ["install", "--frozen-lockfile"],
  ],
]) {
  test(`a ${name} miss performs one frozen install`, (t) => {
    const repo = fixture(t, options);
    const identity = repo.identify();
    assert.equal(identity.manager, manager);
    const result = repo.run("verify", { CACHE_HIT: "", MANAGER: manager });
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.deepEqual(repo.recorded(), [{ manager, args }]);
    assert.match(readFileSync(repo.summary, "utf8"), /cache hit: false/);
  });
}

for (const payload of ["missing", "file"])
  test(`a ${payload} cache payload fails without reinstalling`, (t) => {
    const repo = fixture(t);
    const identity = repo.identify();
    if (payload === "file")
      writeFileSync(join(repo.packageRoot, "node_modules"), "corrupt cache payload\n");
    const result = repo.run("verify", { CACHE_HIT: "true", MANAGER: identity.manager });
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, /Required node_modules is missing/);
    assert.deepEqual(repo.recorded(), []);
  });

test("runtime identity failures cannot produce an incomplete cache key", (t) => {
  const repo = fixture(t);
  const result = repo.run("identity", { VERSION_EXIT: "7" });
  assert.equal(result.status, 7, result.stderr);
  assert.doesNotMatch(readFileSync(repo.output, "utf8"), /node=|bun=/);
});

test("an original installer failure remains exit seven with no retry", (t) => {
  const repo = fixture(t);
  const identity = repo.identify();
  const result = repo.run("verify", {
    CACHE_HIT: "false",
    MANAGER: identity.manager,
    INSTALL_EXIT: "7",
  });
  assert.equal(result.status, 7, result.stderr);
  assert.equal(repo.recorded().length, 1);
});

test("successful installation without its required payload fails", (t) => {
  const repo = fixture(t);
  const identity = repo.identify();
  const result = repo.run("verify", {
    CACHE_HIT: "false",
    MANAGER: identity.manager,
    OMIT_NODE_MODULES: "true",
  });
  assert.equal(result.status, 1, result.stderr);
  assert.equal(repo.recorded().length, 1);
});

test("untracked or mismatched locks cannot authorize an unfrozen fallback", (t) => {
  const repo = fixture(t, { manager: "bun@1.4.4", locks: ["package-lock.json"] });
  writeFileSync(join(repo.packageRoot, "bun.lock"), "untracked\n");
  const result = repo.run("identity");
  assert.notEqual(result.status, 0, result.stderr);
  assert.match(result.stderr, /no matching tracked lockfile/);
  assert.deepEqual(repo.recorded(), []);
});

test("the public save condition permits only successful main runs on a miss", () => {
  const condition = step("save").find((line) => line.trim().startsWith("if:"));
  const expression = condition.match(/\$\{\{ (.*) \}\}/)[1];
  const allowed = (event, ref, hit, successful = true) =>
    Function(
      `return (${expression.replaceAll("success()", JSON.stringify(successful)).replaceAll("github.event_name", JSON.stringify(event)).replaceAll("github.ref", JSON.stringify(ref)).replaceAll("steps.restore.outputs.cache-hit", JSON.stringify(hit))});`,
    )();
  for (const event of ["push", "schedule", "workflow_dispatch"])
    assert.equal(allowed(event, "refs/heads/main", "false"), true, `${event} on main saves`);
  for (const event of ["pull_request", "pull_request_target", "merge_group"])
    assert.equal(allowed(event, "refs/heads/main", "false"), false);
  assert.equal(allowed("push", "refs/heads/feature", "false"), false);
  assert.equal(allowed("workflow_dispatch", "refs/heads/feature", "false"), false);
  assert.equal(allowed("push", "refs/heads/main", "true"), false);
  assert.equal(allowed("push", "refs/heads/main", "false", false), false);
  assert.ok(action.indexOf("- id: save") > action.indexOf("- id: verify"));
});

test("cache keys cover scoped content and actual platform/runtime versions", () => {
  const key = step("restore").find((line) => line.trim().startsWith("key:"));
  for (const input of [
    "runner.os",
    "runner.arch",
    "steps.identity.outputs.node",
    "steps.identity.outputs.bun",
    "{0}/package.json",
    "{0}/bun.lock",
    "{0}/bun.lockb",
    "{0}/package-lock.json",
    "{0}/npm-shrinkwrap.json",
  ])
    assert.ok(key.includes(input), `missing key input ${input}`);
  assert.doesNotMatch(key, /\*\*/);
  assert.match(shell("identity"), /node --version/);
  assert.match(shell("identity"), /bun --version/);
  assert.match(shell("verify"), /--seconds 30/);
  assert.match(action, /value: \$\{\{ steps\.restore\.outputs\.cache-hit == 'true' \}\}/);
  for (const id of ["restore", "save"])
    assert.match(
      step(id).join("\n"),
      /actions\/cache\/(?:restore|save)@0057852bfaa89a56745cba8c7296529d2fc39830/,
    );
});
