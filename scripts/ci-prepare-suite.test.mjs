import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const cli =
  process.env.HSM_CI_PREPARE_SUITE ??
  fileURLToPath(new URL("./ci-prepare-suite.mjs", import.meta.url));
const consoleGuard = readFileSync(new URL("./console-orphan-tests.mjs", import.meta.url), "utf8");
const env = Object.fromEntries(
  Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
);
const packageWithDependencies = JSON.stringify({
  scripts: { test: "node --test" },
  dependencies: { fixture: "1.0.0" },
});

function fixture(t, files) {
  const root = mkdtempSync(join(tmpdir(), "hsm-ci-prepare-suite-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  execFileSync("git", ["init", "-q"], { cwd: root, env });
  for (const [path, body] of Object.entries(files)) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), body);
  }
  execFileSync("git", ["add", "--", ...Object.keys(files)], { cwd: root, env });
  return root;
}

function invoke(root, args, extra = {}) {
  const result = spawnSync(process.execPath, [cli, ...args, "--root", root], {
    env: { ...env, CI_DEPENDENCIES_CACHED: "", ...extra },
    encoding: "utf8",
  });
  assert.ifError(result.error);
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

function plan(root, id, extra = {}) {
  const result = invoke(root, ["--plan", "--suite", id], extra);
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
}

function installer(root, exit) {
  const directory = join(root, "stubs");
  mkdirSync(directory);
  const calls = join(root, "installer-calls");
  writeFileSync(
    join(directory, "npm"),
    `#!/usr/bin/env bash\nprintf "called\\n" >> "$INSTALLER_CALLS"\nexit ${exit}\n`,
  );
  chmodSync(join(directory, "npm"), 0o755);
  return {
    calls,
    environment: { PATH: `${directory}:${process.env.PATH}`, INSTALLER_CALLS: calls },
  };
}

test("npm package plans use npm ci and do not execute dependency installation", (t) => {
  const root = fixture(t, {
    "services/fixture/package.json": packageWithDependencies,
    "services/fixture/package-lock.json": "{}\n",
  });
  const stub = installer(root, 0);
  assert.deepEqual(plan(root, "package:services/fixture", stub.environment).commands, [
    {
      phase: "setup",
      label: "install services/fixture",
      runner: "npm",
      args: ["ci"],
      cwd: "services/fixture",
    },
  ]);
  assert.equal(existsSync(stub.calls), false, "a dry-run plan invoked the installer");
});

test("the Research test suite installs its locked JSON runtime", (t) => {
  const runtime = "web/research/core/json-runtime";
  const suite = "node:web/research/tests";
  const root = fixture(t, {
    "web/research/tests/fixture.test.mjs":
      'import test from "node:test"; test("fixture", () => {});\n',
    "web/package.json": JSON.stringify({ dependencies: { dashboard: "1.0.0" } }),
    [`${runtime}/package.json`]: JSON.stringify({ dependencies: { fixture: "1.0.0" } }),
    [`${runtime}/package-lock.json`]: "{}\n",
  });

  assert.deepEqual(plan(root, suite).commands, [
    { phase: "setup", label: `install ${runtime}`, runner: "npm", args: ["ci"], cwd: runtime },
  ]);

  const cached = plan(root, suite, { CI_DEPENDENCIES_CACHED: "true" });
  assert.deepEqual(cached.requiredDependencyRoots, [`${runtime}/node_modules`]);
});

test("Bun-lock packages use frozen Bun installation without a packageManager declaration", (t) => {
  const root = fixture(t, {
    "services/durable/package.json": packageWithDependencies,
    "services/durable/bun.lock": "fixture lock\n",
  });
  assert.deepEqual(plan(root, "package:services/durable").commands, [
    {
      phase: "setup",
      label: "install services/durable",
      runner: "bun",
      args: ["install", "--frozen-lockfile"],
      cwd: "services/durable",
    },
  ]);
});

test("an exact dependency cache hit skips only frozen JavaScript installation", (t) => {
  const root = fixture(t, {
    "services/fixture/package.json": packageWithDependencies,
    "services/fixture/package-lock.json": "{}\n",
  });
  const result = plan(root, "package:services/fixture", { CI_DEPENDENCIES_CACHED: "true" });
  assert.deepEqual(result.phases.setup, []);
  assert.equal(result.phases.verify[0].check, "directory");
  assert.deepEqual(result.requiredDependencyRoots, ["services/fixture/node_modules"]);
  const missing = invoke(root, ["--suite", "package:services/fixture"], {
    CI_DEPENDENCIES_CACHED: "true",
  });
  assert.equal(missing.status, 2, missing.stderr);
  assert.match(missing.stderr, /cache reported a hit but required node_modules is missing/);
});

test("missing or untracked lockfiles cannot fall back to npm install", (t) => {
  const root = fixture(t, { "services/fixture/package.json": packageWithDependencies });
  writeFileSync(join(root, "services/fixture/package-lock.json"), "{}\n");
  const result = invoke(root, ["--plan", "--suite", "package:services/fixture"]);
  assert.equal(result.status, 2, result.stderr);
  assert.match(result.stderr, /no matching tracked lockfile; refusing an unfrozen install/);
});

test("an explicit Bun manager cannot borrow an npm lock as a frozen Bun install", (t) => {
  const root = fixture(t, {
    "services/fixture/package.json": JSON.stringify({
      packageManager: "bun@1.4.4",
      scripts: { test: "node --test" },
      dependencies: { fixture: "1.0.0" },
    }),
    "services/fixture/package-lock.json": "{}\n",
  });
  const result = invoke(root, ["--plan", "--suite", "package:services/fixture"]);
  assert.equal(result.status, 2, result.stderr);
  assert.match(result.stderr, /refusing an unfrozen install/);
});

test("unknown and empty suite IDs fail before any preparation", (t) => {
  const root = fixture(t, { "README.md": "fixture\n" });
  for (const args of [[], ["--suite", ""], ["--suite", "not-a-suite"]]) {
    assert.equal(
      invoke(root, args).status,
      2,
      `accepted invalid arguments: ${JSON.stringify(args)}`,
    );
  }
});

test("Python plans install declared requirements and explicit extra packages", (t) => {
  const root = fixture(t, {
    "tests/test_fixture.py": "import unittest\n",
    "requirements.txt": "fixture==1.0.0\n",
  });
  assert.deepEqual(plan(root, "python:tests:unittest").commands[0], {
    phase: "setup",
    label: "install Python suite dependencies",
    runner: "python3",
    args: ["-m", "pip", "install", "-r", "requirements.txt", "jsonschema", "pyarrow"],
    cwd: ".",
  });
  assert.equal(
    plan(root, "python:tests:unittest", { CI_DEPENDENCIES_CACHED: "true" }).commands[0].runner,
    "python3",
  );
});

test("root Node and console orphan groups prepare console imports and required Chromium", (t) => {
  const root = fixture(t, {
    "scripts/fixture.test.mjs": 'import test from "node:test"; test("fixture", () => {});\n',
    "scripts/console-orphan-tests.mjs": consoleGuard,
    "web/company-console/package.json": JSON.stringify({ dependencies: { fixture: "1.0.0" } }),
    "web/company-console/package-lock.json": "{}\n",
    "web/company-console/scripts/orphan.test.mjs":
      'import test from "node:test"; test("fixture", () => {});\n',
    "integrations/company-os-openui/package.json": packageWithDependencies,
    "integrations/company-os-openui/package-lock.json": "{}\n",
  });
  const node = plan(root, "node:scripts");
  assert.deepEqual(node.commands[0].args, ["ci"]);
  assert.equal(node.commands[0].cwd, "web/company-console");
  const orphan = plan(root, "node:console-orphans");
  assert.ok(orphan.commands.some(({ cwd }) => cwd === "integrations/company-os-openui"));
  assert.deepEqual(orphan.requiredArtifacts, ["web/company-console/.next/BUILD_ID"]);
  assert.ok(orphan.prerequisites.some((note) => note.includes("installation is not a build")));
  const ensure = orphan.phases.setup.find(({ args }) => args[0].endsWith("ci-ensure-chromium.mjs"));
  assert.equal(ensure.cwd, "web/company-console");
  assert.equal(ensure.runner, "node");
  const publish = orphan.commands.find(
    ({ label }) => label === "publish installed Chromium executable",
  );
  assert.equal(publish.runner, "node");
  assert.match(publish.args[1], /chromium\.executablePath\(\)/);
  assert.match(publish.args[1], /constants\.X_OK/);
  assert.match(publish.args[1], /HSM_CHROME_EXECUTABLE=/);
  assert.match(publish.args[1], /CHROME_PATH=/);
  const cached = plan(root, "node:console-orphans", { CI_DEPENDENCIES_CACHED: "true" });
  assert.deepEqual(cached.requiredDependencyRoots, [
    "web/company-console/node_modules",
    "integrations/company-os-openui/node_modules",
  ]);
  assert.deepEqual(cached.commands[0], ensure, "cache hit removed browser system prerequisites");
  assert.deepEqual(orphan.phases.build, [], "the workflow owns its one explicit Console build");
  const forbiddenInstaller = installer(root, 99);
  const missingBuild = invoke(
    root,
    ["--suite", "node:console-orphans", "--phase", "verify"],
    forbiddenInstaller.environment,
  );
  assert.equal(missingBuild.status, 2, missingBuild.stderr);
  assert.match(missingBuild.stderr, /actual production build artifact is required/);
  assert.equal(
    existsSync(forbiddenInstaller.calls),
    false,
    "verify invoked a dependency installer",
  );
});

test("browser preparation publishes the verified installed executable through the public CLI", (t) => {
  const root = fixture(t, {
    "scripts/console-orphan-tests.mjs": consoleGuard,
    "web/company-console/package.json": JSON.stringify({ dependencies: { playwright: "fixture" } }),
    "web/company-console/package-lock.json": "{}\n",
    "web/company-console/scripts/orphan.test.mjs":
      'import test from "node:test"; test("fixture", () => {});\n',
    "integrations/company-os-openui/package.json": packageWithDependencies,
    "integrations/company-os-openui/package-lock.json": "{}\n",
  });
  mkdirSync(join(root, "web/company-console/node_modules/playwright"), { recursive: true });
  writeFileSync(
    join(root, "web/company-console/node_modules/playwright/index.js"),
    `const started = new Set();
    exports.chromium = { executablePath: () => ${JSON.stringify(process.execPath)},
    launch: async (options) => {
      const mode = options.executablePath ? "full" : "shell";
      started.add(mode);
      await new Promise(resolve => setImmediate(resolve));
      if (started.size !== 2) throw new Error("browser probes ran serially");
      if (process.env.BROKEN_CHROME === mode) throw new Error("browser launch failed");
      console.log(options?.executablePath ? "full launched" : "shell launched");
      return { close: async () => {} };
    } };\n`,
  );
  mkdirSync(join(root, "integrations/company-os-openui/node_modules"));
  const stub = installer(root, 99);
  writeFileSync(join(root, "stubs/npx"), "#!/usr/bin/env bash\nexit 91\n");
  chmodSync(join(root, "stubs/npx"), 0o755);
  const githubEnv = join(root, "github-env");
  const result = invoke(root, ["--suite", "node:console-orphans", "--phase", "setup"], {
    ...stub.environment,
    CI_DEPENDENCIES_CACHED: "true",
    GITHUB_ENV: githubEnv,
  });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.match(result.stdout, /full launched/);
  assert.match(result.stdout, /shell launched/);
  for (const mode of ["full", "shell"]) {
    const broken = invoke(root, ["--suite", "node:console-orphans", "--phase", "setup"], {
      ...stub.environment,
      CI_DEPENDENCIES_CACHED: "true",
      BROKEN_CHROME: mode,
      GITHUB_ENV: join(root, "unsafe-env"),
    });
    assert.notEqual(broken.status, 0);
    assert.match(broken.stderr, /browser launch failed/);
    assert.equal(existsSync(join(root, "unsafe-env")), false);
  }
  assert.equal(
    readFileSync(githubEnv, "utf8"),
    `HSM_CHROME_EXECUTABLE=${process.execPath}\nCHROME_PATH=${process.execPath}\n`,
  );
  assert.equal(existsSync(stub.calls), false, "cache hit invoked the frozen installer");
  assert.equal(
    existsSync(join(root, "web/company-console/.next/BUILD_ID")),
    false,
    "setup fabricated a build artifact",
  );
  const verifyMissing = invoke(root, ["--suite", "node:console-orphans", "--phase", "verify"], {
    CI_DEPENDENCIES_CACHED: "true",
  });
  assert.equal(verifyMissing.status, 2, verifyMissing.stderr);
  assert.match(verifyMissing.stderr, /actual production build artifact is required/);
  const allMissing = invoke(root, ["--suite", "node:console-orphans"], {
    ...stub.environment,
    CI_DEPENDENCIES_CACHED: "true",
  });
  assert.equal(allMissing.status, 2, allMissing.stderr);
  assert.match(allMissing.stderr, /actual production build artifact is required/);
  // Model the workflow's separate, observable production-build step.
  mkdirSync(join(root, "web/company-console/.next"));
  writeFileSync(join(root, "web/company-console/.next/BUILD_ID"), "external build fixture\n");
  const verified = invoke(root, ["--suite", "node:console-orphans", "--phase", "verify"], {
    CI_DEPENDENCIES_CACHED: "true",
  });
  assert.equal(verified.status, 0, verified.stderr);
});

test("workspace builds the locked test targets once with the selected Cargo runner", (t) => {
  for (const wrapped of [true, false]) {
    const root = fixture(t, {
      "Cargo.toml": "[workspace]\nmembers = []\n",
      ...(wrapped ? { "scripts/cargo-reliable.sh": 'exec cargo "$@"\n' } : {}),
    });
    const id = "rust:workspace";
    const { phases } = plan(root, id, { CI_DEPENDENCIES_CACHED: "true" });
    const args = ["test", "--workspace", "--locked", "--no-run"];
    assert.deepEqual(phases.setup, []);
    assert.deepEqual(phases.verify, []);
    assert.equal(phases.build.length, 1);
    assert.equal(phases.build[0].runner, wrapped ? "bash" : "cargo");
    assert.deepEqual(phases.build[0].args, wrapped ? ["scripts/cargo-reliable.sh", ...args] : args);
    const cargo = join(root, "cargo");
    writeFileSync(cargo, '#!/bin/sh\nprintf "%s\\n" "$@" >> calls\nexit 101\n');
    chmodSync(cargo, 0o755);
    const result = invoke(root, ["--suite", id, "--phase", "build"], {
      PATH: root + ":" + env.PATH,
    });
    assert.equal(result.status, 101, result.stderr);
    assert.deepEqual(readFileSync(join(root, "calls"), "utf8").trim().split("\n"), args);
  }
});

test("native binding preparation uses the gated repository Cargo wrapper", (t) => {
  const root = fixture(t, {
    "crates/hsm-agent-bindings/package.json": JSON.stringify({
      scripts: { test: "node node-smoke.mjs" },
    }),
    "scripts/cargo-reliable.sh": "exit 0\n",
  });
  assert.deepEqual(plan(root, "package:crates/hsm-agent-bindings").commands, [
    {
      phase: "build",
      label: "build Node native bindings",
      runner: "bash",
      args: [
        "scripts/cargo-reliable.sh",
        "build",
        "--locked",
        "--features",
        "node",
        "-p",
        "hsm-agent-bindings",
      ],
      cwd: ".",
    },
  ]);
  assert.equal(
    plan(root, "package:crates/hsm-agent-bindings", { CI_DEPENDENCIES_CACHED: "true" }).commands[0]
      .label,
    "build Node native bindings",
  );
  assert.deepEqual(plan(root, "package:crates/hsm-agent-bindings").phases.setup, []);
});

test("native setup, build and verify phases are disjoint and default all builds exactly once", (t) => {
  const root = fixture(t, {
    "crates/hsm-agent-bindings/package.json": JSON.stringify({
      scripts: { test: "node node-smoke.mjs" },
    }),
    "scripts/cargo-reliable.sh": 'printf "build\\n" >> "$BUILD_CALLS"\nexit "${BUILD_EXIT:-0}"\n',
  });
  const calls = join(root, "build-calls");
  const options = { BUILD_CALLS: calls };
  for (const phase of ["setup", "build", "verify"]) {
    const result = invoke(
      root,
      ["--suite", "package:crates/hsm-agent-bindings", "--phase", phase],
      options,
    );
    assert.equal(result.status, 0, result.stderr);
    if (phase === "setup") assert.equal(existsSync(calls), false, "setup ran a native compilation");
  }
  assert.equal(readFileSync(calls, "utf8"), "build\n");
  rmSync(calls);
  const all = invoke(root, ["--suite", "package:crates/hsm-agent-bindings"], options);
  assert.equal(all.status, 0, all.stderr);
  assert.equal(readFileSync(calls, "utf8"), "build\n", "default all repeated native compilation");
});

test("a native build failure stops all preparation with its original status and no retry", (t) => {
  const root = fixture(t, {
    "crates/hsm-agent-bindings/package.json": JSON.stringify({
      scripts: { test: "node node-smoke.mjs" },
    }),
    "scripts/cargo-reliable.sh":
      'printf "build\\n" >> "$BUILD_CALLS"\nprintf "native build fixture failure\\n" >&2\nexit 37\n',
  });
  const calls = join(root, "build-calls");
  const result = invoke(root, ["--suite", "package:crates/hsm-agent-bindings"], {
    BUILD_CALLS: calls,
  });
  assert.equal(result.status, 37, result.stderr);
  assert.match(result.stderr, /native build fixture failure/);
  assert.equal(readFileSync(calls, "utf8"), "build\n");
});

test("phase plans select their own commands while exposing every reviewable phase", (t) => {
  const root = fixture(t, {
    "crates/hsm-agent-bindings/package.json": JSON.stringify({
      scripts: { test: "node node-smoke.mjs" },
    }),
    "scripts/cargo-reliable.sh": "exit 0\n",
  });
  const result = invoke(root, [
    "--suite",
    "package:crates/hsm-agent-bindings",
    "--phase",
    "setup",
    "--plan",
  ]);
  assert.equal(result.status, 0, result.stderr);
  const planned = JSON.parse(result.stdout);
  assert.deepEqual(planned.commands, []);
  assert.deepEqual(Object.keys(planned.phases), ["setup", "build", "verify"]);
  assert.equal(planned.phases.build[0].phase, "build");
  for (const phase of ["unknown", ""]) {
    assert.equal(
      invoke(root, ["--suite", "package:crates/hsm-agent-bindings", "--phase", phase]).status,
      2,
    );
  }
});

test("a failed dependency installer remains failed and is invoked once", (t) => {
  const root = fixture(t, {
    "services/fixture/package.json": packageWithDependencies,
    "services/fixture/package-lock.json": "{}\n",
  });
  const stub = installer(root, 37);
  const result = invoke(root, ["--suite", "package:services/fixture"], stub.environment);
  assert.equal(result.status, 37, result.stdout + result.stderr);
  assert.equal(readFileSync(stub.calls, "utf8"), "called\n");
});

function chatgptFixture(t) {
  const manifest = JSON.stringify({
    packageManager: "bun@1.4.4",
    scripts: { test: "node --test" },
    dependencies: { fixture: "1.0.0" },
  });
  const root = fixture(t, {
    "integrations/company-os-chatgpt/package.json": manifest,
    "integrations/company-os-chatgpt/bun.lock": "frozen fixture\n",
    "services/company-os-mcp-server/package.json": manifest,
    "services/company-os-mcp-server/bun.lock": "frozen fixture\n",
  });
  const bin = join(root, "external-tools");
  mkdirSync(bin);
  const calls = join(root, "chatgpt-calls.jsonl");
  writeFileSync(
    join(bin, "bun"),
    `#!/usr/bin/env node
const fs = require("node:fs"), path = require("node:path");
const args = process.argv.slice(2);
fs.appendFileSync(process.env.CHATGPT_CALLS, JSON.stringify({ args, cwd: path.relative(process.env.FIXTURE_ROOT, process.cwd()) }) + "\\n");
if (args[0] === "install") fs.mkdirSync("node_modules", { recursive: true });
else {
  if (!fs.existsSync(path.join(process.env.FIXTURE_ROOT, "services/company-os-mcp-server/node_modules"))) { console.error("MCP service dependencies missing"); process.exit(66); }
  if (process.env.BUILD_EXIT) process.exit(Number(process.env.BUILD_EXIT));
  fs.mkdirSync("dist", { recursive: true }); fs.writeFileSync("dist/server.js", "built integration fixture\\n");
}
`,
  );
  chmodSync(join(bin, "bun"), 0o755);
  return {
    root,
    calls,
    environment: {
      PATH: `${bin}:${process.env.PATH}`,
      CHATGPT_CALLS: calls,
      FIXTURE_ROOT: realpathSync(root),
    },
  };
}

test("ChatGPT plans frozen package and MCP dependencies before its build and artifact verification", (t) => {
  const repo = chatgptFixture(t);
  const result = plan(repo.root, "package:integrations/company-os-chatgpt", repo.environment);
  assert.deepEqual(
    result.phases.setup.map(({ runner, args, cwd }) => ({ runner, args, cwd })),
    [
      {
        runner: "bun",
        args: ["install", "--frozen-lockfile"],
        cwd: "integrations/company-os-chatgpt",
      },
      {
        runner: "bun",
        args: ["install", "--frozen-lockfile"],
        cwd: "services/company-os-mcp-server",
      },
    ],
  );
  assert.deepEqual(result.phases.build, [
    {
      phase: "build",
      label: "build ChatGPT integration",
      runner: "bun",
      args: ["run", "build"],
      cwd: "integrations/company-os-chatgpt",
    },
  ]);
  assert.deepEqual(result.requiredArtifacts, ["integrations/company-os-chatgpt/dist/server.js"]);
  assert.equal(existsSync(repo.calls), false, "planning executed a dependency or build command");
});

test("ChatGPT preparation builds once with actual prerequisite paths and verify never repairs a missing artifact", (t) => {
  const repo = chatgptFixture(t);
  const result = invoke(
    repo.root,
    ["--suite", "package:integrations/company-os-chatgpt"],
    repo.environment,
  );
  assert.equal(result.status, 0, result.stdout + result.stderr);
  const calls = readFileSync(repo.calls, "utf8").trim().split("\n").map(JSON.parse);
  assert.deepEqual(
    calls.map(({ args, cwd }) => ({ args, cwd })),
    [
      { args: ["install", "--frozen-lockfile"], cwd: "integrations/company-os-chatgpt" },
      { args: ["install", "--frozen-lockfile"], cwd: "services/company-os-mcp-server" },
      { args: ["run", "build"], cwd: "integrations/company-os-chatgpt" },
    ],
  );
  rmSync(join(repo.root, "integrations/company-os-chatgpt/dist/server.js"));
  const verify = invoke(
    repo.root,
    ["--suite", "package:integrations/company-os-chatgpt", "--phase", "verify"],
    repo.environment,
  );
  assert.equal(verify.status, 2, verify.stderr);
  assert.match(verify.stderr, /required.*integrations\/company-os-chatgpt\/dist\/server.js/);
  assert.equal(
    readFileSync(repo.calls, "utf8").trim().split("\n").length,
    3,
    "verify repaired or reran a command",
  );
});

test("ChatGPT cache hits still build and verify both dependency roots", (t) => {
  const repo = chatgptFixture(t);
  for (const directory of ["integrations/company-os-chatgpt", "services/company-os-mcp-server"])
    mkdirSync(join(repo.root, directory, "node_modules"));
  const options = { ...repo.environment, CI_DEPENDENCIES_CACHED: "true" };
  const result = plan(repo.root, "package:integrations/company-os-chatgpt", options);
  assert.deepEqual(result.requiredDependencyRoots, [
    "integrations/company-os-chatgpt/node_modules",
    "services/company-os-mcp-server/node_modules",
  ]);
  const run = invoke(repo.root, ["--suite", "package:integrations/company-os-chatgpt"], options);
  assert.equal(run.status, 0, run.stderr);
  assert.deepEqual(
    readFileSync(repo.calls, "utf8")
      .trim()
      .split("\n")
      .map(JSON.parse)
      .map(({ args }) => args),
    [["run", "build"]],
  );
});

test("ChatGPT build failure remains its original exit and is never retried", (t) => {
  const repo = chatgptFixture(t);
  const result = invoke(repo.root, ["--suite", "package:integrations/company-os-chatgpt"], {
    ...repo.environment,
    BUILD_EXIT: "7",
  });
  assert.equal(result.status, 7, result.stderr);
  assert.equal(readFileSync(repo.calls, "utf8").trim().split("\n").length, 3);
  assert.equal(
    existsSync(join(repo.root, "integrations/company-os-chatgpt/dist/server.js")),
    false,
  );
});

test("Research core prepares its own imports, the JSON runtime and the composer UI", (t) => {
  const pkg = "web/research/core";
  const runtime = pkg + "/json-runtime";
  const ui = "web/research/ui";
  const root = fixture(t, {
    [pkg + "/package.json"]: packageWithDependencies,
    [pkg + "/package-lock.json"]: "{}",
    [runtime + "/package.json"]: JSON.stringify({ dependencies: { react: "fixture" } }),
    [runtime + "/package-lock.json"]: "{}",
    [ui + "/package.json"]: JSON.stringify({ devDependencies: { esbuild: "fixture" } }),
    [ui + "/package-lock.json"]: "{}",
  });
  const id = "package:" + pkg;
  assert.deepEqual(
    plan(root, id).phases.setup.map(({ runner, args, cwd }) => [runner, args, cwd]),
    [
      ["npm", ["ci"], pkg],
      ["npm", ["ci"], runtime],
      ["npm", ["ci"], ui],
    ],
  );
  const cached = { CI_DEPENDENCIES_CACHED: "true" };
  assert.deepEqual(plan(root, id, cached).requiredDependencyRoots, [
    pkg + "/node_modules",
    runtime + "/node_modules",
    ui + "/node_modules",
  ]);
  mkdirSync(join(root, pkg, "node_modules"));
  const missing = invoke(root, ["--suite", id, "--phase", "verify"], cached);
  assert.equal(missing.status, 2);
  assert.match(missing.stderr, /json-runtime\/node_modules/);
  mkdirSync(join(root, runtime, "node_modules"));
  const noUI = invoke(root, ["--suite", id, "--phase", "verify"], cached);
  assert.equal(noUI.status, 2);
  assert.match(noUI.stderr, /ui\/node_modules/);
});

test("cold Market Desk setup overlaps only the locked browser and still requires npm ci", (t) => {
  const root = fixture(t, {
    "web/research/core/json-runtime/package.json": packageWithDependencies,
    "web/research/core/json-runtime/package-lock.json": "{}\n",
    "web/market-desk/package.json": packageWithDependencies,
    "web/market-desk/package-lock.json": JSON.stringify({
      packages: {
        "node_modules/playwright": {
          version: "1.2.3",
          integrity: "sha512-" + "A".repeat(86) + "==",
          dependencies: { "playwright-core": "1.2.3" },
        },
        "node_modules/playwright-core": {
          version: "1.2.3",
          integrity: "sha512-" + "A".repeat(86) + "==",
        },
      },
    }),
  });
  const stub = installer(root, 98);
  writeFileSync(
    join(root, "stubs/npm"),
    `#!/usr/bin/env bash
set -eu
test "$1" = ci
if [[ "$PWD" == */web/market-desk ]]; then
  for i in {1..100}; do
    if [[ -e "$INSTALLER_CALLS.browser" ]];then exit 83;fi
    sleep 0.02
  done
  exit 81
fi
node -e 'const core=require("./package-lock.json").packages["node_modules/playwright-core"]; if(core.version!=="1.2.3"||core.integrity!=="sha512-"+"A".repeat(86)+"==") process.exit(77)'
mkdir -p node_modules/playwright-core
echo 'if(process.argv.slice(2).join(" ")!=="install chromium")process.exit(76);require("node:fs").writeFileSync(process.env.INSTALLER_CALLS+".browser","done")' >node_modules/playwright-core/cli.js
`,
  );
  const args = ["--suite", "package:web/market-desk", "--phase", "setup"];
  const cold = invoke(root, args, {
    ...stub.environment,
    CI_CHROMIUM_CACHED: "false",
    PLAYWRIGHT_BROWSERS_PATH: join(root, "browsers"),
  });
  assert.equal(cold.status, 83, cold.stderr);
  const warm = plan(root, "package:web/market-desk", { CI_CHROMIUM_CACHED: "true" });
  assert.deepEqual(warm.commands[0].args, ["ci"]);
  const render = warm.phases.setup.find((step) => step.cwd === "web/research/core/json-runtime");
  assert.equal(render?.runner, "npm");
  assert.deepEqual(render.args, ["ci"]);
  mkdirSync(join(root, "web/market-desk/node_modules"), { recursive: true });
  const missing = invoke(root, ["--suite", "package:web/market-desk", "--phase", "verify"], {
    CI_DEPENDENCIES_CACHED: "true",
  });
  assert.notEqual(missing.status, 0);
  assert.match(missing.stderr, /json-runtime\/node_modules/);
});

test("both Market Desk browser launches overlap npm ci and must match the installed release", (t) => {
  const locked = { version: "1.2.3", integrity: "sha512-" + "A".repeat(86) + "==" };
  const root = fixture(t, {
    "web/research/core/json-runtime/package.json": packageWithDependencies,
    "web/research/core/json-runtime/package-lock.json": "{}\n",
    "web/market-desk/package.json": packageWithDependencies,
    "web/market-desk/package-lock.json": JSON.stringify({
      packages: {
        "node_modules/playwright-core": locked,
        "node_modules/playwright": {
          ...locked,
          dependencies: { "playwright-core": locked.version },
        },
      },
    }),
  });
  const stub = installer(root, 99);
  writeFileSync(
    join(root, "stubs/npm"),
    `#!/usr/bin/env bash
set -eu
test "$*" = ci
if [[ "$PWD" == */json-runtime ]]; then
  test "$npm_config_install_strategy" != linked
  if [[ "$FAULT" == renderer ]]; then exit 73; fi
  exit 0
fi
if [[ "$PWD" == */web/market-desk ]]; then
  test "$npm_config_install_strategy" = linked
  [[ "$NODE_OPTIONS" == *"--max-semi-space-size=64"* ]]
else
  test "$npm_config_install_strategy" = hoisted
fi
mkdir -p node_modules/{playwright,playwright-core}
echo 'if(process.argv.slice(2).join(" ")!=="install chromium")process.exit(76)' > node_modules/playwright-core/cli.js
cat >node_modules/playwright/index.js <<'JS'
const {writeFileSync, appendFileSync} = require("node:fs");
const workspace = __dirname.includes("/web/market-desk/");
if (workspace) appendFileSync(process.env.PROBE + ".loads", "loaded");

exports.chromium = {
  executablePath: () => {
    if (workspace && process.env.FAULT === "path") return "/wrong/browser";
    if (process.env.FAULT === "absent") return process.env.PROBE + ".missing";
    return process.execPath;
  },
  launch: async options => {
    const kind = options.executablePath ? "full" : "shell";
    writeFileSync(process.env.PROBE + "." + kind, "started");
    if (process.env.FAULT === kind) throw Error("failed " + kind);
    return {close: async () => {}};
  }
};
JS
if [[ "$PWD" == */web/market-desk ]]; then
  if [[ "$FAULT" == drift || "$FAULT" == linked-drift ]]; then echo '/* different */' >>node_modules/playwright-core/cli.js; fi
  if [[ "$FAULT" == linked* ]]; then
    mkdir -p node_modules/.store/{pw,core}/node_modules
    mv node_modules/playwright node_modules/.store/pw/node_modules/
    mv node_modules/playwright-core node_modules/.store/core/node_modules/
    ln -s .store/pw/node_modules/playwright node_modules/playwright
    ln -s ../../core/node_modules/playwright-core node_modules/.store/pw/node_modules/playwright-core
  fi
  for i in {1..100}; do
    if [[ -f "$PROBE.full" && -f "$PROBE.shell" ]]; then exit 0; fi
    sleep 0.02
  done
  exit 87
fi
`,
  );
  for (const fault of [
    "none",
    "linked",
    "full",
    "shell",
    "drift",
    "linked-drift",
    "path",
    "absent",
    "renderer",
  ]) {
    // Model npm ci starting each case with an empty install tree.
    rmSync(join(root, "web/market-desk/node_modules"), { recursive: true, force: true });
    const probe = join(root, fault);
    const result = invoke(root, ["--suite", "package:web/market-desk", "--phase", "setup"], {
      ...stub.environment,
      npm_config_install_strategy: "hoisted",
      PROBE: probe,
      FAULT: fault,
      GITHUB_ENV: probe + ".env",
      PLAYWRIGHT_BROWSERS_PATH: join(root, "browsers"),
      CI_CHROMIUM_CACHED: "false",
    });
    if (fault === "none" || fault === "linked") {
      assert.equal(result.status, 0, result.stderr);
      assert.equal(
        readFileSync(probe + ".env", "utf8"),
        `HSM_CHROME_EXECUTABLE=${process.execPath}\nCHROME_PATH=${process.execPath}\n`,
      );
      assert.equal(readFileSync(probe + ".loads", "utf8"), "loaded");
    } else {
      assert.notEqual(result.status, 0, fault);
      assert.equal(existsSync(probe + ".env"), false);
      if (fault === "renderer") assert.equal(result.status, 73);
      else if (fault === "path") assert.match(result.stderr, /executable changed/);
      else if (fault === "absent") assert.match(result.stderr, /ENOENT/);
      else if (fault === "drift" || fault === "linked-drift")
        assert.match(result.stderr, /playwright-core/);
      else assert.match(result.stderr, new RegExp("failed " + fault));
    }
  }
});

test("script settlement tests require a built MCP client even on a dependency cache hit", (t) => {
  const service = "services/company-os-mcp-server";
  const root = fixture(t, {
    "scripts/console-orphan-tests.mjs": consoleGuard,
    "scripts/company-os-chat-finish.test.mjs":
      'import "../services/company-os-mcp-server/dist/client.js";\n',
    "web/company-console/package.json": packageWithDependencies,
    "web/company-console/package-lock.json": "{}\n",
    [`${service}/package.json`]: packageWithDependencies,
    [`${service}/bun.lock`]: "frozen fixture\n",
  });
  const cold = plan(root, "node:scripts");
  assert.deepEqual(cold.phases.setup.find((step) => step.cwd === service)?.args, [
    "install",
    "--frozen-lockfile",
  ]);
  const args = ["--suite", "node:scripts"];
  const cached = { CI_DEPENDENCIES_CACHED: "true" };
  const warm = invoke(root, [...args, "--plan"], cached);
  assert.equal(warm.status, 0, warm.stderr);
  const phases = JSON.parse(warm.stdout).phases;
  assert.deepEqual(phases.build, cold.phases.build);
  assert.ok(
    phases.build.some(
      (step) =>
        step.cwd === service && step.runner === "bun" && step.args.join(" ") === "run build",
    ),
  );
  for (const cwd of [service, "web/company-console"]) mkdirSync(join(root, cwd, "node_modules"));
  const missing = invoke(root, [...args, "--phase", "verify"], cached);
  assert.notEqual(missing.status, 0);
  assert.match(missing.stderr, /company-os-mcp-server\/dist\/client\.js/);
});

test("Market Desk joins both frozen installs before probing Chromium and propagates a renderer failure", (t) => {
  const root = fixture(t, {
    "web/research/core/json-runtime/package.json": packageWithDependencies,
    "web/research/core/json-runtime/package-lock.json": "{}\n",
    "web/market-desk/package.json": packageWithDependencies,
    "web/market-desk/package-lock.json": "{}\n",
  });
  const stub = installer(root, 98);
  writeFileSync(
    join(root, "stubs/npm"),
    `#!/usr/bin/env bash
set -eu
test "$#" = 1 && test "$1" = ci || exit 91
case "$PWD" in
  */web/market-desk) mine=desk; other=renderer; status=0 ;;
  */web/research/core/json-runtime) mine=renderer; other=desk; status=73 ;;
  *) exit 92 ;;
esac
echo "$mine" >> "$INSTALLER_CALLS"
for i in {1..100}; do
  if grep -qx "$other" "$INSTALLER_CALLS"; then exit "$status"; fi
  sleep 0.02
done
exit 93
`,
  );
  const result = invoke(root, ["--suite", "package:web/market-desk", "--phase", "setup"], {
    ...stub.environment,
    CI_CHROMIUM_CACHED: "true",
  });
  assert.equal(result.status, 73, result.stderr);
  assert.deepEqual(readFileSync(stub.calls, "utf8").trim().split("\n").sort(), [
    "desk",
    "renderer",
  ]);
  assert.doesNotMatch(result.stderr, /verify or install Chromium/);
});
