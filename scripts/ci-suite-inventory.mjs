#!/usr/bin/env node
// Tracked entrypoints, not an assertion-coverage claim. No install, retry,
// selection fallback or allowlist exclusion occurs when a suite is run.
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, posix, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const exclusions = [
  ["vendor/", "vendored upstream source; its own upstream suite is not a product entrypoint"],
  ["third_party/", "vendored upstream source; its own upstream suite is not a product entrypoint"],
  ["tools/perps-arb-scanner/contracts/lib/", "vendored Solidity libraries, including forge-std"],
  ["fixtures/", "test input copies, not authored test entrypoints"],
  ["tests/fixtures/", "test input copies, not authored test entrypoints"],
  ["scripts/fixtures/", "test input copies, not authored test entrypoints"],
  ["docs/company-os/evidence/", "recorded evidence snapshots, not current executable test sources"],
  ["claudedocs/", "reports and QA snapshots, not current executable test sources"],
  ["bench/agent-loops/tasks/", "sample projects with planted faults, scored by each task's check"],
];
// Real suites that need programs the hosted runners do not have. They stay in
// the inventory as scenarios, with what each one needs.
const blood = "The program built with the Blood compiler; see the tool's README";
const localSuites = new Map([
  ["node:tools/abhost", blood],
  ["node:tools/agent", blood],
  ["node:tools/checkout", blood],
  ["node:tools/code-index", blood],
  ["node:tools/desk", blood],
  ["node:tools/durable-js", `${blood}; also needs the pinned dquickts library`],
  ["node:tools/e2b", blood],
  ["node:tools/flywheel", blood],
  ["node:tools/grouped-commit", `${blood}; set BLOOD_DURABLE to the built server`],
  ["node:tools/issues", `${blood}; also needs CHECKOUT_BIN and AGENT_BIN`],
  ["node:tools/knowledge:native", "Trusted Blood and HSM executables, see tools/ci/README.md"],
  ["node:tools/look", `${blood}; build the terminal workspace first`],
  ["node:tools/term", `${blood}; built bterm, look and keep in one bundle`],
  ["node:tools/term/session", "KEEP_BIN set to the built Keep program"],
  ["node:tools/term/web", "macOS: the tests compile Cocoa fixtures"],
  ["node:tools/microvm", `${blood}; boots microVMs`],
  ["node:scripts:agent-stack", "macOS sandbox-exec, ovnfs, code-index, oc and omp"],
  ["python:bench/agent-loops:unittest", "The four agents it compares, built from tools/"],
  ["python:bench/binary-triage/lua:unittest", "LUA_TARBALL set to the Lua 5.4.9 source archive"],
  ["python:tools/keep:pytest", blood],
  ["node:scripts:srt", "macOS and the real sandbox: npm ci --ignore-scripts --prefix tools/srt"],
  [
    "bun:tools/omp-extensions/tests/sandbox-real",
    "macOS and the real sandbox: bun install --frozen-lockfile in tools/omp-extensions",
  ],
]);
// Forwarding Node's test-child marker makes nested `node --test` skip its files
// and return success. Each selected suite must start a real runner.
const cleanEnv = Object.fromEntries(
  Object.entries(process.env).filter(
    ([key]) => !key.startsWith("GIT_") && key !== "NODE_TEST_CONTEXT" && key !== "CI_SCRIPT_SHARD",
  ),
);
const rootDefault = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const jsTest = /\.(?:test|spec)\.[cm]?[jt]sx?$/;
const pythonTest = /(?:^|\/)test_[^/]+\.py$/;
const unittestRunner = `import sys, unittest
shard = sys.argv[2] if sys.argv[1:2] == ["--shard"] else None
if shard is not None:
    del sys.argv[1:3]
suite = unittest.defaultTestLoader.loadTestsFromNames(sys.argv[1:])
if shard is not None:
    if unittest.defaultTestLoader.errors:
        sys.exit("\\n".join(unittest.defaultTestLoader.errors))
    def cases(group):
        for item in group:
            if isinstance(item, unittest.TestSuite):
                yield from cases(item)
            else:
                yield item
    tests = sorted(cases(suite), key=lambda case: case.id())
    ids = {case.id() for case in tests}
    if None in ids or "" in ids or len(ids) != len(tests):
        sys.exit("ci-suite-inventory: missing or duplicate Python test ID")
    index, count = map(int, shard.split("/"))
    if not 1 <= index <= count <= len(tests):
        sys.exit("ci-suite-inventory: invalid or empty Python shard: " + shard)
    suite = unittest.TestSuite(tests[index-1::count])
if suite.countTestCases() == 0:
    print("ci-suite-inventory: Python suite selected zero tests", file=sys.stderr)
    sys.exit(66)
result = unittest.TextTestRunner(verbosity=2).run(suite)
if result.skipped:
    print("ci-suite-inventory: skipped Python tests are not full-suite evidence", file=sys.stderr)
sys.exit(0 if result.wasSuccessful() and not result.skipped else 1)`;

function git(root, args) {
  const result = spawnSync("git", args, { cwd: root, env: cleanEnv, encoding: "utf8" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(result.stderr.trim() || "git discovery failed");
  return result.stdout;
}

// Preparation and the matrix cache must agree on every installed package,
// including the companions imported by a suite outside its own directory.
function dependencyInputs(root, tracked, suite) {
  const directories = new Set();
  if (suite.id === "node:web/research/tests") directories.add("web/research/core/json-runtime");
  else if (suite.kind === "package") directories.add(suite.cwd);
  else if (suite.requirements?.manifest)
    directories.add(posix.dirname(suite.requirements.manifest));
  // The decision-audit review page test drives its DOM through Company Console's jsdom.
  if (
    [
      "node:scripts",
      "node:console-orphans",
      "node:console-keychain",
      "node:console-evidence",
      "node:skills/anatomy/scripts",
      "node:services/agent-decision-audit/tests",
    ].includes(suite.id)
  )
    directories.add("web/company-console");
  if (suite.id === "node:console-orphans") directories.add("integrations/company-os-openui");
  if (suite.id === "package:web/research/core" || suite.id === "package:web/market-desk")
    directories.add("web/research/core/json-runtime");
  // Composer tests resolve esbuild and React from the UI package.
  if (suite.id === "package:web/research/core") directories.add("web/research/ui");
  if (
    suite.id === "package:integrations/company-os-chatgpt" ||
    suite.inputs.includes("scripts/company-os-chat-finish.test.mjs")
  )
    directories.add("services/company-os-mcp-server");

  const inputs = new Set();
  let workspace = tracked.has("package.json");
  for (const directory of directories) {
    const manifest = posix.join(directory, "package.json");
    // A missing manifest or lock still fails in ci-prepare-suite, even on a cache hit.
    if (!tracked.has(manifest)) continue;
    const pkg = JSON.parse(readFileSync(join(root, manifest), "utf8"));
    const deps = Object.values({ ...pkg.dependencies, ...pkg.devDependencies });
    if (deps.length === 0) continue;
    workspace ||=
      !!pkg.workspaces || deps.some((spec) => /^(workspace:|link:|file:|\.\.?\/)/.test(spec));
    for (const name of [
      "package.json",
      "bun.lock",
      "bun.lockb",
      "package-lock.json",
      "npm-shrinkwrap.json",
      ".npmrc",
      "bunfig.toml",
    ]) {
      const file = posix.join(directory, name);
      if (tracked.has(file)) inputs.add(file);
    }
  }
  const setup = { installDirectories: [...directories], cacheDependencies: inputs.size > 0 };
  if (
    ["package:web/company-console", "node:console-orphans", "node:skills/anatomy/scripts"].includes(
      suite.id,
    )
  )
    setup.browserPackage = "web/company-console";
  if (suite.id === "package:web/market-desk") setup.browserPackage = "web/market-desk";
  // Workspace links may resolve outside the package. Keep the repository-wide
  // cache key for those instead of guessing the transitive install boundary.
  if (setup.cacheDependencies && !workspace) {
    for (const file of [".npmrc", "bunfig.toml"]) if (tracked.has(file)) inputs.add(file);
    const hash = createHash("sha256");
    for (const path of [...inputs].sort()) {
      const contents = readFileSync(join(root, path));
      hash.update(path).update("\0").update(String(contents.length)).update("\0").update(contents);
    }
    setup.dependencyDigest = hash.digest("hex");
    if (directories.size === 1 && directories.has("web/company-console")) {
      setup.dependencyScope = "package:web/company-console";
    }
  }
  return setup;
}

function inventory(root) {
  const tracked = git(root, ["ls-files", "-z"]).split("\0").filter(Boolean).sort();
  const trackedSet = new Set(tracked);
  const excluded = [];
  const canonical = tracked.filter((path) => {
    const match = exclusions.find(([prefix]) => path.startsWith(prefix));
    if (match && (path.endsWith("package.json") || jsTest.test(path) || pythonTest.test(path))) {
      excluded.push({ path, reason: match[1] });
    }
    return !match;
  });
  const suites = [];
  const gaps = [
    "Package test scripts are declared entrypoints; file reachability is checked separately only for Company Console.",
  ];
  const packages = canonical.filter(
    (path) => path === "package.json" || path.endsWith("/package.json"),
  );
  for (const manifest of packages) {
    const pkg = JSON.parse(readFileSync(join(root, manifest), "utf8"));
    if (typeof pkg.scripts?.test !== "string" || !pkg.scripts.test.trim()) continue;
    const cwd = posix.dirname(manifest);
    const bunLock = ["bun.lock", "bun.lockb"]
      .map((name) => posix.join(cwd, name))
      .find((path) => trackedSet.has(path));
    const runner =
      pkg.packageManager?.startsWith("bun@") || (!pkg.packageManager && bunLock) ? "bun" : "npm";
    const lockfile =
      (runner === "bun" ? ["bun.lock", "bun.lockb"] : ["package-lock.json", "npm-shrinkwrap.json"])
        .map((name) => posix.join(cwd, name))
        .find((path) => trackedSet.has(path)) ?? null;
    const dependencies = Object.keys({ ...pkg.dependencies, ...pkg.devDependencies }).sort();
    if (dependencies.length && !lockfile)
      gaps.push(`${cwd}: dependencies have no tracked lockfile for a frozen install`);
    suites.push({
      id: `package:${cwd}`,
      kind: "package",
      runner,
      cwd,
      args: runner === "bun" ? ["run", "test"] : ["test"],
      inputs: [manifest],
      requirements: {
        dependencies,
        lockfile,
        install: dependencies.length
          ? runner === "bun"
            ? "bun install --frozen-lockfile"
            : "npm ci"
          : null,
      },
    });
  }

  // Keep the package's ordinary Linux entrypoint. Seatbelt requires a real
  // macOS kernel and runs under the same strict reporter and matrix gate.
  const executor = suites.find((suite) => suite.id === "package:services/executor");
  if (executor) {
    const native = "src/seatbelt/kernel-sandbox.test.ts";
    const input = posix.join(executor.cwd, native);
    if (!trackedSet.has(input)) throw new Error(`missing Seatbelt suite: ${input}`);
    suites.push({
      id: "node:services/executor/seatbelt",
      kind: "node",
      runner: "node",
      cwd: executor.cwd,
      args: ["--import", "tsx", "--test", native],
      inputs: [input],
      requirements: { manifest: executor.inputs[0] },
    });
  }

  // Keep infrastructure-specific fixtures in the full matrix without
  // requiring every ordinary script shard to start pgvector or build Rust.
  const nativeScripts = new Map([
    ["scripts/handbook-approval-race.test.mjs", "scripts:handbook"],
    ["scripts/handbook-publication-admission-race.test.mjs", "scripts:handbook"],
    ["scripts/handbook-proposals-postgres.test.mjs", "scripts:handbook"],
    ["scripts/db-artifact-safety.test.mjs", "scripts:desktop-binding"],
    ["scripts/company-os-desktop-task-binding.test.mjs", "scripts:desktop-binding"],
    ["scripts/company-os-local-auth.test.mjs", "scripts:desktop-binding"],
    ["scripts/srt-run.test.mjs", "scripts:srt"],
    ["scripts/agent-stack.test.mjs", "scripts:agent-stack"],
  ]);
  const nodeGroups = new Map();
  for (const path of canonical.filter(
    (path) => path.startsWith("scripts/") && path.endsWith(".test.mjs"),
  )) {
    const cwd = nativeScripts.get(path) ?? posix.dirname(path);
    if (!nodeGroups.has(cwd)) nodeGroups.set(cwd, []);
    nodeGroups.get(cwd).push(path);
  }
  for (const [directory, files] of nodeGroups) {
    suites.push({
      id: `node:${directory}`,
      kind: "node",
      runner: "node",
      cwd: ".",
      args: ["--test", ...files],
      inputs: files,
      requirements: {
        notes: [
          "Node 24; individual tests may require installed product dependencies and local toolchains",
        ],
      },
    });
  }

  const consoleDir = "web/company-console";
  if (canonical.includes(`${consoleDir}/package.json`)) {
    const guard = "scripts/console-orphan-tests.mjs";
    if (!trackedSet.has(guard)) throw new Error("console test reachability guard is missing");
    const result = spawnSync(
      process.execPath,
      [join(root, guard), "--list", "--package", join(root, consoleDir)],
      {
        cwd: root,
        env: cleanEnv,
        encoding: "utf8",
      },
    );
    if (result.error) throw result.error;
    if (result.status !== 0)
      throw new Error(result.stderr.trim() || "console test reachability discovery failed");
    const orphans = result.stdout.trim().split(/\r?\n/).filter(Boolean).sort();
    for (const path of orphans) {
      if (!trackedSet.has(`${consoleDir}/${path}`) || !jsTest.test(path)) {
        throw new Error(`console guard returned an untracked or invalid test: ${path}`);
      }
    }
    // Keep all guard-discovered tests blocking, with native prerequisites
    // on the runners that supply them. Each file belongs to exactly one job.
    const nativeSuites = new Map([
      ["scripts/device-keychain-scope.test.mjs", "node:console-keychain"],
      ["scripts/device-file-backend.test.mjs", "node:console-keychain"],
      ["scripts/beads-viewer-evidence.test.mjs", "node:console-evidence"],
      ["scripts/cass-memory-promotion.test.mjs", "node:console-evidence"],
    ]);
    for (const [id, files] of Object.entries(
      Object.groupBy(orphans, (path) => nativeSuites.get(path) ?? "node:console-orphans"),
    )) {
      suites.push({
        id,
        kind: "node",
        runner: "node",
        cwd: consoleDir,
        args: [
          "--experimental-strip-types",
          "--import",
          "./scripts/register-tsx.mjs",
          "--test",
          ...files,
        ],
        inputs: files.map((path) => `${consoleDir}/${path}`),
        requirements: {
          notes: [
            "Console dependencies, including sucrase and the existing TypeScript/TSX resolver; browser tests require Playwright browsers",
          ],
        },
      });
    }
  }

  const pythonGroups = new Map();
  for (const path of canonical.filter((path) => pythonTest.test(path))) {
    const directory = posix.dirname(path);
    const source = readFileSync(join(root, path), "utf8");
    const framework = /^(?:import unittest\b|from unittest\b)/m.test(source)
      ? "unittest"
      : "pytest";
    const key = `${directory}:${framework}`;
    if (!pythonGroups.has(key)) pythonGroups.set(key, { directory, framework, files: [] });
    pythonGroups.get(key).files.push(path);
  }
  for (const [id, { directory, framework, files }] of pythonGroups) {
    const requirements = canonical.filter(
      (path) =>
        /(?:^|\/)requirements[^/]*\.txt$/.test(path) &&
        (posix.dirname(path) === "." ||
          directory === posix.dirname(path) ||
          directory.startsWith(`${posix.dirname(path)}/`)),
    );
    const notes = [
      "Python dependencies beyond nearby requirements files require import/runtime validation",
    ];
    if (framework === "pytest") notes.push("pytest");
    const scenario = directory.startsWith("eval/harbor-tasks/");
    if (scenario)
      notes.push(
        "Harbor task execution artifacts under /app; not a standalone repository unit suite",
      );
    suites.push({
      id: `python:${id}`,
      kind: "python",
      runner: "python3",
      cwd: directory,
      profile: scenario ? "scenario" : "full",
      args:
        framework === "unittest"
          ? ["-c", unittestRunner, ...files.map((path) => posix.basename(path, ".py"))]
          : ["-m", "pytest", ...files.map((path) => posix.basename(path))],
      inputs: files,
      requirements: {
        files: requirements,
        additionalPackages: [
          ...(framework === "pytest" ? ["pytest"] : []),
          ...(directory === "tests" ? ["jsonschema", "pyarrow"] : []),
        ],
        notes,
      },
    });
  }

  if (canonical.includes("Cargo.toml")) {
    const wrapped = trackedSet.has("scripts/cargo-reliable.sh");
    suites.push({
      id: "rust:workspace",
      kind: "rust",
      runner: wrapped ? "bash" : "cargo",
      cwd: ".",
      args: [
        ...(wrapped ? ["scripts/cargo-reliable.sh"] : []),
        "test",
        "--workspace",
        "--locked",
        "--",
        "--include-ignored",
      ],
      inputs: ["Cargo.toml", ...(trackedSet.has("Cargo.lock") ? ["Cargo.lock"] : [])],
      requirements: {
        notes: [
          "Pinned Rust toolchains, native build dependencies and PostgreSQL/pgvector for database suites; optional feature profiles remain separate gates",
        ],
      },
    });
  }
  const researchLiveSeries = "web/research/tests/series-catalog-live.test.mjs";
  // Research core's npm test owns sibling files outside the package directory.
  // Record them before standalone discovery to avoid a second offline run.
  const researchCore = suites.find(({ id }) => id === "package:web/research/core");
  if (researchCore) {
    researchCore.inputs.push(
      ...canonical.filter(
        (path) =>
          path !== researchLiveSeries && posix.matchesGlob(path, "web/research/tests/*.test.mjs"),
      ),
    );
  }
  if (canonical.includes(researchLiveSeries)) {
    suites.push({
      id: "node:web/research/tests/series-catalog-live",
      kind: "node",
      runner: "node",
      cwd: ".",
      profile: "scenario",
      args: ["--test", researchLiveSeries],
      inputs: [researchLiveSeries],
      requirements: {
        notes: ["Run with RESEARCH_LIVE_SERIES=1 and network access to the market data providers"],
      },
    });
  }

  // Split from its siblings so that localSuites can keep only this file local.
  const ompSandbox = "tools/omp-extensions/tests/sandbox-real.test.ts";
  if (canonical.includes(ompSandbox)) {
    suites.push({
      id: "bun:tools/omp-extensions/tests/sandbox-real",
      kind: "bun",
      runner: "bun",
      cwd: "tools/omp-extensions",
      args: ["test", "./tests/sandbox-real.test.ts"],
      inputs: [ompSandbox],
      requirements: {
        manifest: "tools/omp-extensions/package.json",
        notes: [],
      },
    });
  }

  const packageDirs = suites.filter(({ kind }) => kind === "package").map(({ cwd }) => cwd);
  const standalone = canonical.filter(
    (path) =>
      jsTest.test(path) &&
      !suites.some(({ inputs }) => inputs.includes(path)) &&
      !packageDirs.some((directory) => directory === "." || path.startsWith(`${directory}/`)),
  );
  const extraGroups = new Map();
  const unassignedJavaScriptTests = [];
  // Only these integration files need native programs. New knowledge tests
  // default to full CI, whose reporter rejects skips.
  const nativeKnowledge = new Set(
    [
      "cache",
      "context",
      "cross-worker",
      "delta",
      "feedback",
      "integration",
      "omp-cache-benchmark",
      "project",
      "transport-benchmark",
    ].map((name) => `tools/knowledge/${name}.test.mjs`),
  );
  for (const path of standalone) {
    const source = readFileSync(join(root, path), "utf8");
    const runner = /["']bun:test["']/.test(source)
      ? "bun"
      : /["']node:test["']/.test(source) && !path.endsWith(".tsx")
        ? "node"
        : null;
    if (!runner) {
      unassignedJavaScriptTests.push(path);
      continue;
    }
    let cwd = posix.dirname(path);
    while (
      cwd !== "." &&
      !trackedSet.has(`${cwd}/package.json`) &&
      !trackedSet.has(`${cwd}/SKILL.md`)
    )
      cwd = posix.dirname(cwd);
    const id = nativeKnowledge.has(path)
      ? "node:tools/knowledge:native"
      : path === "tools/term/limits_scope.test.mjs"
        ? "node:tools/term:limits"
        : `${runner}:${posix.dirname(path)}`;
    if (!extraGroups.has(id)) extraGroups.set(id, { runner, cwd, inputs: [] });
    extraGroups.get(id).inputs.push(path);
  }
  for (const [id, { runner, cwd, inputs }] of extraGroups) {
    if (id === "node:tools/knowledge:native") {
      suites.push({
        id,
        kind: "node",
        runner: "bash",
        cwd: ".",
        args: ["tools/ci/native.sh", ...inputs],
        inputs,
        requirements: { notes: ["Local offline fixtures with explicit executable paths"] },
      });
      continue;
    }
    const args = runner === "bun" ? ["test"] : ["--experimental-strip-types", "--test"];
    if (id === "node:tools/term") args.push("--test-concurrency=1");
    const notes = [
      "Runner identified from the authored test's explicit node:test or bun:test import; success is not assumed",
    ];
    if (cwd === "skills/anatomy")
      notes.push(
        "Chrome plus esbuild, react and react-dom on NODE_PATH; browser/React fixtures run from the skill root",
      );
    const manifest = packages.find((path) => posix.dirname(path) === cwd);
    const pkg = manifest ? JSON.parse(readFileSync(join(root, manifest), "utf8")) : {};
    suites.push({
      id,
      kind: runner,
      runner,
      cwd,
      args: [
        ...args,
        ...inputs.map((path) => `${runner === "bun" ? "./" : ""}${posix.relative(cwd, path)}`),
      ],
      inputs,
      requirements: {
        manifest: manifest ?? null,
        dependencies: Object.keys({ ...pkg.dependencies, ...pkg.devDependencies }).sort(),
        notes,
      },
    });
  }
  suites.sort((left, right) => (left.id < right.id ? -1 : left.id > right.id ? 1 : 0));
  for (const suite of suites) {
    const needs = localSuites.get(suite.id);
    if (needs) {
      suite.profile = "scenario";
      suite.requirements.notes.push(needs);
    }
    suite.profile ??= "full";
    Object.assign(suite, dependencyInputs(root, trackedSet, suite));
  }
  if (unassignedJavaScriptTests.length)
    gaps.push(
      "Authored JavaScript tests outside detected suite entrypoints need an explicit runner; see unassignedJavaScriptTests.",
    );
  const profiles = Object.fromEntries(
    ["full", "scenario"].map((name) => [
      name,
      suites.filter(({ profile }) => profile === name).map(({ id }) => id),
    ]),
  );
  return {
    schema: "hsm.ci-suite-inventory.v1",
    suites,
    profiles,
    excluded,
    gaps,
    unassignedJavaScriptTests,
    coverage:
      "Tracked entrypoints and named test files only; not proof that every assertion, feature profile or runtime-specific scenario executed.",
  };
}

// Seconds each slow script test took alone on a Mac (2026-12-24). Every other file counts as one.
// The shards differ only in speed if this is out of date: each file still runs exactly once.
const slowScriptTests = {
  "company-os-mutation-auth-inventory": 17,
  "mutation-auth-human-locks": 14,
  "company-os-mutation-receipt-coverage": 12,
  "company-os-state-home": 12,
  "mutation-auth-classes": 12,
  "mutation-auth-gate": 12,
  "mutation-auth-issuers": 12,
  "br-bv-tldraw-generator": 11,
  "mutation-auth-human": 11,
  "mutation-auth-proofs": 9,
  "agent-red-squigglies": 8,
  "ci-smoke-contract": 8,
  "company-os-integrate": 8,
  "company-os-world-repair-worker": 7,
  "br-governed": 6,
  "runtime-inventory-contract": 6,
  "beads-verification-gates": 5,
  "ci-prepare-suite": 5,
  "company-os-provider-readiness": 5,
  "decision-curation-admission-contract": 5,
  "governed-analytics-admission-contract": 5,
};

// Node's own --test-shard deals files out by name, so one new file can put the slowest together.
// Slowest first, each file goes to the shard with the least work so far.
function scriptShardArgs(suite, shard) {
  const [index, count] = shard.split("/").map(Number);
  if (!(Number.isInteger(index) && Number.isInteger(count) && index >= 1 && index <= count))
    throw new Error(`invalid scripts shard: ${shard}`);
  const seconds = (file) => slowScriptTests[basename(file, ".test.mjs")] ?? 1;
  const shards = Array.from({ length: count }, () => ({ total: 0, files: new Set() }));
  for (const file of [...suite.inputs].sort(
    (a, b) => seconds(b) - seconds(a) || (a < b ? -1 : 1),
  )) {
    const lightest = shards.reduce((best, next) => (next.total < best.total ? next : best));
    lightest.files.add(file);
    lightest.total += seconds(file);
  }
  const { files } = shards[index - 1];
  if (!files.size) throw new Error(`empty scripts shard: ${shard}`);
  const inputs = new Set(suite.inputs);
  return suite.args.filter((arg) => !inputs.has(arg) || files.has(arg));
}

function main(argv) {
  const mode = argv.shift() ?? "list";
  let root = rootDefault;
  let selected;
  while (argv.length) {
    const option = argv.shift();
    if (option === "--root" && argv[0]) root = resolve(argv.shift());
    else if (option === "--suite" && argv[0]) selected = argv.shift();
    else throw new Error(`unknown or missing argument: ${option}`);
  }
  if (!["list", "run"].includes(mode)) throw new Error(`unknown command: ${mode}`);
  if (mode === "run" && !selected?.trim()) throw new Error("run requires a nonempty --suite ID");
  const result = inventory(root);
  if (mode === "list") {
    if (selected !== undefined) throw new Error("--suite is only valid with run");
    console.log(JSON.stringify(result, null, 2));
    return 0;
  }
  const suite = result.suites.find(({ id }) => id === selected);
  if (!suite || suite.inputs.length === 0)
    throw new Error(`suite has no tracked selection: ${selected}`);
  const reported = suite.kind === "bun" || (suite.kind === "python" && suite.args[1] === "pytest");
  const temporary = reported ? mkdtempSync(join(tmpdir(), "hsm-ci-test-report-")) : null;
  try {
    let args = [...suite.args];
    // Only the outer runner owns the shard. Nested test commands must run in full.
    if (
      /^node:tasks\/session-integration-recovery-01a134ae\/human-inventory\/(fixture|recognition-red)\/scripts$/.test(
        suite.id,
      )
    ) {
      args = ["scripts/ci-recovery-replay.mjs", ...suite.inputs];
      if (process.env.CI_SCRIPT_SHARD) args.push("--shard", process.env.CI_SCRIPT_SHARD);
    } else if (process.env.CI_SCRIPT_SHARD) {
      if (suite.id === "node:scripts") {
        args = scriptShardArgs(suite, process.env.CI_SCRIPT_SHARD);
        // The release digest hashes every tracked byte, including the audio
        // excluded from the initial matrix checkout. Only its owner needs it.
        if (
          process.env.GITHUB_ACTIONS === "true" &&
          args.includes("scripts/company-os-release-spine-contract.test.mjs")
        ) {
          git(root, ["sparse-checkout", "add", "/web/remotion-company-console-ad/public/**/*.wav"]);
        }
      } else if (suite.id === "node:skills/anatomy/scripts") {
        args.splice(args.indexOf("--test") + 1, 0, "--test-shard=" + process.env.CI_SCRIPT_SHARD);
      } else if (suite.id === "python:integrations/tern-spotifast:unittest") {
        // Most cases share one module. Partition by case, keeping the class
        // fixture (its own renderer and socket) local to each worker.
        const shard = process.env.CI_SCRIPT_SHARD;
        if (!/^[1-9]\d*\/[1-9]\d*$/.test(shard)) throw new Error(`invalid Python shard: ${shard}`);
        args.splice(2, 0, "--shard", shard);
        args.unshift("-B");
      } else throw new Error("unexpected scripts shard");
    }
    if (
      suite.id ===
      "node:tasks/session-integration-recovery-01a134ae/legacy-profile/proposed/infrastructure/docker"
    )
      args = ["scripts/ci-recovery-replay.mjs", ...suite.inputs];
    const report = temporary && join(temporary, "results.xml");
    if (suite.kind === "bun") {
      const seed = process.env.CI_TEST_SEED ?? "1";
      if (!/^\d+$/.test(seed)) throw new Error("CI_TEST_SEED must be an unsigned integer");
      args.push(
        "--randomize",
        `--seed=${seed}`,
        "--reporter=junit",
        `--reporter-outfile=${report}`,
      );
    } else if (reported) args.push(`--junitxml=${report}`);
    const child = spawnSync(suite.runner, args, {
      cwd: join(root, suite.cwd),
      env: cleanEnv,
      stdio: "inherit",
    });
    if (child.error) throw child.error;
    if (child.status !== 0) return child.status ?? 1;
    if (!reported) return 0;
    const verification = spawnSync(
      "python3",
      [join(dirname(fileURLToPath(import.meta.url)), "ci-test-report.py"), report],
      { env: cleanEnv, stdio: "inherit" },
    );
    if (verification.error) throw verification.error;
    return verification.status ?? 1;
  } finally {
    if (temporary) rmSync(temporary, { recursive: true, force: true });
  }
}

try {
  process.exitCode = main(process.argv.slice(2));
} catch (error) {
  console.error(`ci-suite-inventory: ${error.message}`);
  process.exitCode = 2;
}
