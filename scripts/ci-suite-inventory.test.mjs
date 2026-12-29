import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const cli =
  process.env.HSM_CI_SUITE_INVENTORY ??
  fileURLToPath(new URL("./ci-suite-inventory.mjs", import.meta.url));
const consoleGuard = readFileSync(new URL("./console-orphan-tests.mjs", import.meta.url), "utf8");
const env = Object.fromEntries(
  Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
);
const pass = 'import test from "node:test"; test("fixture", () => {});\n';
const fail =
  'import test from "node:test"; test("fixture", () => { throw new Error("fixture failure"); });\n';

function fixture(t, files = {}) {
  const root = mkdtempSync(join(tmpdir(), "hsm-ci-suite-inventory-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  execFileSync("git", ["init", "-q"], { cwd: root, env });
  const add = (entries) => {
    for (const [path, body] of Object.entries(entries)) {
      mkdirSync(dirname(join(root, path)), { recursive: true });
      writeFileSync(join(root, path), body);
    }
    if (Object.keys(entries).length)
      execFileSync("git", ["add", "--", ...Object.keys(entries)], { cwd: root, env });
  };
  add(files);
  return { root, add };
}

function invoke(root, ...args) {
  const child = spawnSync(process.execPath, [cli, ...args, "--root", root], {
    env,
    encoding: "utf8",
  });
  assert.ifError(child.error);
  return { status: child.status, stdout: child.stdout, stderr: child.stderr };
}

function listing(root) {
  const result = invoke(root, "list");
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
}

test("new tracked packages and canonical root tests immediately enter the inventory", (t) => {
  const repo = fixture(t, {
    "services/first/package.json": JSON.stringify({ scripts: { test: "node --test" } }),
    "scripts/a.test.mjs": pass,
  });
  const before = listing(repo.root);
  assert.deepEqual(
    before.suites.map(({ id }) => id),
    ["node:scripts", "package:services/first"],
  );
  repo.add({
    "services/second/package.json": JSON.stringify({ scripts: { test: "node --test" } }),
    "scripts/b.test.mjs": pass,
  });
  const after = listing(repo.root);
  assert.ok(after.suites.some(({ id }) => id === "package:services/second"));
  assert.deepEqual(after.suites.find(({ id }) => id === "node:scripts").inputs, [
    "scripts/a.test.mjs",
    "scripts/b.test.mjs",
  ]);
});

test("untracked work and explicitly documented vendor/evidence/fixture copies are not swept in", (t) => {
  const repo = fixture(t, {
    "scripts/authored.test.mjs": pass,
    "vendor/lib/package.json": "unparsed upstream manifest",
    "third_party/test_vendor.py": "not a canonical test",
    "tests/fixtures/sample/package.json": "unparsed fixture manifest",
    "scripts/fixtures/sample.test.mjs": fail,
    "docs/company-os/evidence/snapshot/test_snapshot.py": "not a current test",
    "bench/agent-loops/tasks/sample/hidden/test/hidden.test.js": fail,
  });
  writeFileSync(join(repo.root, "scripts/untracked.test.mjs"), fail);
  const inventory = listing(repo.root);
  assert.deepEqual(
    inventory.suites.map(({ id }) => id),
    ["node:scripts"],
  );
  assert.deepEqual(inventory.suites[0].inputs, ["scripts/authored.test.mjs"]);
  assert.equal(inventory.excluded.length, 6);
  assert.ok(inventory.excluded.every(({ reason }) => reason.length > 0));
});

test("suites that need local programs are scenarios and leave the full profile alone", (t) => {
  const { suites, profiles } = listing(
    fixture(t, {
      "scripts/a.test.mjs": pass,
      "scripts/agent-stack.test.mjs": pass,
      "tools/checkout/cli.test.mjs": pass,
      "tools/other/cli.test.mjs": pass,
      "bench/agent-loops/test_run.py": "import unittest\n",
      "bench/binary-triage/lua/test_build.py": "import unittest\n",
      "bench/binary-triage/test_triage.py": "import unittest\n",
      "tools/keep/test_keep.py": "import os, unittest\n",
    }).root,
  );
  assert.deepEqual(profiles, {
    full: ["node:scripts", "node:tools/other", "python:bench/binary-triage:unittest"],
    scenario: [
      "node:scripts:agent-stack",
      "node:tools/checkout",
      "python:bench/agent-loops:unittest",
      "python:bench/binary-triage/lua:unittest",
      "python:tools/keep:pytest",
    ],
  });
  assert.deepEqual(suites.find(({ id }) => id === "node:scripts").inputs, ["scripts/a.test.mjs"]);
  const checkout = suites.find(({ id }) => id === "node:tools/checkout");
  assert.match(checkout.requirements.notes.at(-1), /Blood compiler/);
});

test("node suite execution preserves a failing test", (t) => {
  const repo = fixture(t, { "scripts/failing.test.mjs": fail });
  const result = invoke(repo.root, "run", "--suite", "node:scripts");
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stdout + result.stderr, /fixture failure/);
});

test("package execution preserves its exit status and working directory", (t) => {
  const repo = fixture(t, {
    "services/fixture/package.json": JSON.stringify({ scripts: { test: "node check.mjs" } }),
    "services/fixture/check.mjs":
      'import { existsSync } from "node:fs"; process.exit(existsSync("package.json") ? 23 : 99);\n',
  });
  const result = invoke(repo.root, "run", "--suite", "package:services/fixture");
  assert.equal(result.status, 23, result.stdout + result.stderr);
});

test("only the release digest shard restores every tracked input before testing", (t) => {
  const { root } = fixture(t, {
    "scripts/a.test.mjs": pass,
    "scripts/company-os-release-spine-contract.test.mjs": `
      import test from "node:test";
      import assert from "node:assert/strict";
      import { readFileSync } from "node:fs";
      test("release inputs", () => {
        assert.equal(readFileSync("CompanyConsoleAd.mp4", "utf8"), "video");
        assert.equal(readFileSync("web/remotion-company-console-ad/public/v3/sound.wav", "utf8"), "audio");
        assert.equal(readFileSync("archive/result.json", "utf8"), "{}");
      });`,
    "CompanyConsoleAd.mp4": "video",
    "web/remotion-company-console-ad/public/v3/sound.wav": "audio",
    "archive/result.json": "{}",
  });
  const git = (...args) => execFileSync("git", args, { cwd: root, env });
  git(
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=fixture@example.org",
    "commit",
    "-qm",
    "initial",
  );
  git("sparse-checkout", "set", "--no-cone", "/scripts/");
  for (const shard of ["1/2", "2/2"]) {
    const result = spawnSync(
      process.execPath,
      [cli, "run", "--suite", "node:scripts", "--root", root],
      {
        env: { ...env, GITHUB_ACTIONS: "true", CI_SCRIPT_SHARD: shard },
        encoding: "utf8",
      },
    );
    assert.equal(result.status, 0, result.stdout + result.stderr);
    const video = git("ls-files", "-t", "CompanyConsoleAd.mp4").toString();
    assert.equal(
      video.trim(),
      shard === "1/2" ? "S CompanyConsoleAd.mp4" : "H CompanyConsoleAd.mp4",
    );
  }
});

test("a tracked Bun lock selects frozen Bun installation without a packageManager field", (t) => {
  const repo = fixture(t, {
    "services/durable/package.json": JSON.stringify({
      scripts: { test: "node --test" },
      dependencies: { fixture: "1.0.0" },
    }),
    "services/durable/bun.lock": "fixture lock\n",
  });
  const suite = listing(repo.root).suites.find(({ id }) => id === "package:services/durable");
  assert.equal(suite.runner, "bun");
  assert.deepEqual(suite.args, ["run", "test"]);
  assert.equal(suite.requirements.lockfile, "services/durable/bun.lock");
  assert.equal(suite.requirements.install, "bun install --frozen-lockfile");
});

test("unknown, missing and empty suite IDs fail instead of executing an empty selection", (t) => {
  const repo = fixture(t);
  assert.deepEqual(listing(repo.root).suites, []);
  for (const args of [["run"], ["run", "--suite", ""], ["run", "--suite", "node:scripts"]]) {
    const result = invoke(repo.root, ...args);
    assert.equal(result.status, 2, result.stdout + result.stderr);
    assert.match(result.stderr, /nonempty|missing argument|no tracked selection/);
  }
});

test("Python groups use their import directory and reject zero-test modules", (t) => {
  const repo = fixture(t, {
    "tests/test_ok.py":
      "import unittest\nclass Example(unittest.TestCase):\n    def test_ok(self): self.assertTrue(True)\n",
    "scripts/test_empty.py": "import unittest\n",
    "scripts/meta-harness/test_plain.py": "def test_example(): assert True\n",
  });
  const suites = listing(repo.root).suites;
  assert.deepEqual(
    suites.map(({ id }) => id),
    ["python:scripts/meta-harness:pytest", "python:scripts:unittest", "python:tests:unittest"],
  );
  assert.equal(suites.find(({ id }) => id === "python:tests:unittest").cwd, "tests");
  assert.equal(invoke(repo.root, "run", "--suite", "python:tests:unittest").status, 0);
  const empty = invoke(repo.root, "run", "--suite", "python:scripts:unittest");
  assert.equal(empty.status, 66, empty.stdout + empty.stderr);
  assert.match(empty.stderr, /selected zero tests/);
});

test("Tern distributes every case once and fails on either worker's skip or error", (t) => {
  const rootPath = "integrations/tern-spotifast";
  const module = rootPath + "/test_player.py";
  const id = "python:integrations/tern-spotifast:unittest";
  const source = `import unittest, os
class Player(unittest.TestCase):
    def record(self):
        with open(self.id(), "x") as out:
            out.write(str(os.getpid()))
    def test_a(self): self.record()
    def test_b(self): self.record()
    def test_c(self): self.record()
`;
  const { root } = fixture(t, { [module]: source });
  const runHeadless = (cwd) =>
    spawnSync(process.execPath, [cli, "run", "--suite", id, "--root", cwd], {
      env: { ...env, TERN_TEST_HEADLESS: "1" },
      encoding: "utf8",
    });
  const result = runHeadless(root);
  assert.equal(result.status, 0, result.stderr);
  const pids = ["a", "b", "c"].map((name) =>
    readFileSync(join(root, rootPath, "test_player.Player.test_" + name), "utf8"),
  );
  assert.equal(new Set(pids).size, 2);
  for (const failure of ['self.skipTest("missing setup")', 'self.fail("broken")']) {
    const broken = fixture(t, {
      [module]: source.replace("def test_b(self): self.record()", "def test_b(self): " + failure),
    });
    const child = runHeadless(broken.root);
    assert.notEqual(child.status, 0);
    assert.match(child.stderr, /missing setup|broken/);
  }
});

test("skipped Python tests fail full-suite execution instead of reporting success", (t) => {
  const repo = fixture(t, {
    "tests/test_skipped.py":
      'import unittest\nclass Example(unittest.TestCase):\n    @unittest.skip("fixture prerequisite missing")\n    def test_skipped(self): pass\n',
  });
  const result = invoke(repo.root, "run", "--suite", "python:tests:unittest");
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stderr, /skipped Python tests are not full-suite evidence/);
});

test("pytest framework output is verified once and skipped output cannot report success", (t) => {
  const repo = fixture(t, { "tests/test_fixture.py": "def test_fixture(): assert True\n" });
  // pytest is the external framework seam. This scratch module writes the same
  // public JUnit artifact; it does not import or replace inventory internals.
  writeFileSync(
    join(repo.root, "tests/pytest.py"),
    `import pathlib, sys
pathlib.Path("calls").open("a").write("called\\n")
report = next(arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--junitxml="))
pathlib.Path(report).write_text('<testsuite><testcase><skipped/></testcase></testsuite>')
`,
  );
  const result = invoke(repo.root, "run", "--suite", "python:tests:pytest");
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stderr, /skipped tests are not full-suite evidence/);
  assert.equal(readFileSync(join(repo.root, "tests/calls"), "utf8"), "called\n");
});

test("pytest framework nonzero exit is preserved without requiring a report or rerunning", (t) => {
  const repo = fixture(t, { "tests/test_fixture.py": "def test_fixture(): assert True\n" });
  writeFileSync(
    join(repo.root, "tests/pytest.py"),
    'import pathlib, sys\npathlib.Path("calls").open("a").write("called\\n")\nprint("fixture pytest failure", file=sys.stderr)\nsys.exit(7)\n',
  );
  const result = invoke(repo.root, "run", "--suite", "python:tests:pytest");
  assert.equal(result.status, 7, result.stdout + result.stderr);
  assert.match(result.stderr, /fixture pytest failure/);
  assert.equal(readFileSync(join(repo.root, "tests/calls"), "utf8"), "called\n");
});

test("console allowlisted orphans remain executable with the existing Node loader", (t) => {
  const repo = fixture(t, {
    "web/company-console/package.json": JSON.stringify({
      scripts: { test: "node --test scripts/a.test.mjs" },
    }),
    "web/company-console/scripts/a.test.mjs": pass,
    "web/company-console/scripts/b.test.mjs": fail,
    "web/company-console/scripts/register-tsx.mjs": "export {};\n",
    "scripts/console-orphan-tests.mjs": consoleGuard,
    "scripts/console-orphan-tests.allowlist": "scripts/b.test.mjs\n",
  });
  const orphan = listing(repo.root).suites.find(({ id }) => id === "node:console-orphans");
  assert.deepEqual(orphan.inputs, ["web/company-console/scripts/b.test.mjs"]);
  assert.ok(orphan.args.includes("./scripts/register-tsx.mjs"));
  const result = invoke(repo.root, "run", "--suite", orphan.id);
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stdout + result.stderr, /fixture failure/);
});

test("a missing console reachability guard fails discovery", (t) => {
  const repo = fixture(t, {
    "web/company-console/package.json": JSON.stringify({ scripts: { test: "node --test" } }),
  });
  const result = invoke(repo.root, "list");
  assert.equal(result.status, 2);
  assert.match(result.stderr, /reachability guard is missing/);
});

test("Rust workspace execution forwards include-ignored through the repository build wrapper", (t) => {
  const repo = fixture(t, {
    "Cargo.toml": "[workspace]\nmembers = []\n",
    "scripts/cargo-reliable.sh": 'exec cargo "$@"\n',
  });
  const rust = listing(repo.root).suites.find(({ id }) => id === "rust:workspace");
  assert.equal(rust.runner, "bash");
  assert.deepEqual(rust.args, [
    "scripts/cargo-reliable.sh",
    "test",
    "--workspace",
    "--locked",
    "--",
    "--include-ignored",
  ]);
  const bin = join(repo.root, "bin");
  mkdirSync(bin);
  const cargo = join(bin, "cargo");
  writeFileSync(cargo, '#!/bin/sh\nprintf "%s\\n" "$@" > "$CI_CARGO_ARGS"\n');
  chmodSync(cargo, 0o755);
  const argsFile = join(repo.root, "cargo-args");
  const child = spawnSync(process.execPath, [cli, "run", "--suite", rust.id, "--root", repo.root], {
    env: { ...env, PATH: `${bin}:${env.PATH}`, CI_CARGO_ARGS: argsFile },
    encoding: "utf8",
  });
  assert.ifError(child.error);
  assert.equal(child.status, 0, child.stdout + child.stderr);
  assert.deepEqual(readFileSync(argsFile, "utf8").trim().split("\n"), [
    "test",
    "--workspace",
    "--locked",
    "--",
    "--include-ignored",
  ]);
});

test("authored standalone Node/Bun tests use a known runner and their package or skill boundary", (t) => {
  const repo = fixture(t, {
    "skills/example/SKILL.md": "# Test skill\n",
    "skills/example/scripts/standalone.test.mjs": pass,
    "tools/extension/package.json": JSON.stringify({}),
    "tools/extension/tests/example.test.ts":
      'import { test } from "bun:test"; test("fixture", () => {});\n',
  });
  const result = listing(repo.root);
  const node = result.suites.find(({ id }) => id === "node:skills/example/scripts");
  assert.equal(node.cwd, "skills/example");
  assert.deepEqual(node.args, [
    "--experimental-strip-types",
    "--test",
    "scripts/standalone.test.mjs",
  ]);
  const bun = result.suites.find(({ id }) => id === "bun:tools/extension/tests");
  assert.equal(bun.cwd, "tools/extension");
  assert.deepEqual(bun.args, ["test", "./tests/example.test.ts"]);
  assert.deepEqual(result.unassignedJavaScriptTests, []);
});

test("unknown test runtimes are reported as coverage gaps instead of guessed", (t) => {
  const repo = fixture(t, {
    "web/standalone.test.mjs": "import { test } from 'unknown-runtime';\n",
  });
  const result = listing(repo.root);
  assert.deepEqual(result.unassignedJavaScriptTests, ["web/standalone.test.mjs"]);
  assert.ok(result.gaps.some((gap) => gap.includes("explicit runner")));
});

for (const [behavior, body, expected] of [
  ["real selected tests", 'test("fixture", () => {});', 0],
  ["skipped tests", 'test.skip("fixture", () => {});', 1],
  ["failing tests", 'test("fixture", () => { throw new Error("Bun fixture failure"); });', 1],
]) {
  test(`Bun suite execution rejects skips and preserves failures: ${behavior}`, (t) => {
    const repo = fixture(t, {
      "tools/extension/package.json": "{}\n",
      "tools/extension/tests/fixture.test.ts": `import { test } from "bun:test"; ${body}\n`,
    });
    const result = invoke(repo.root, "run", "--suite", "bun:tools/extension/tests");
    assert.equal(result.status, expected, result.stdout + result.stderr);
    if (behavior === "skipped tests")
      assert.match(result.stderr, /skipped tests are not full-suite evidence/);
    if (behavior === "real selected tests") assert.match(result.stdout, /verified 1 tests/);
    if (behavior === "failing tests") assert.match(result.stderr, /Bun fixture failure/);
  });
}

test("the real sandbox test stays out of the ordinary scripts suite", (t) => {
  const ordinary = "scripts/plain.test.mjs";
  const sandbox = "scripts/srt-run.test.mjs";
  const repo = fixture(t, { [ordinary]: pass, [sandbox]: pass });

  const result = listing(repo.root);
  assert.deepEqual(result.suites.find(({ id }) => id === "node:scripts").inputs, [ordinary]);
  const suite = result.suites.find(({ id }) => id === "node:scripts:srt");
  assert.deepEqual(suite.inputs, [sandbox]);
  assert.equal(suite.profile, "scenario");
  assert.ok(suite.requirements.notes.some((note) => note.includes("tools/srt")));
});

test("the omp real sandbox test stays out of the ordinary omp suite", (t) => {
  const bunPass = 'import { test } from "bun:test"; test("pass", () => {});';
  const ordinary = "tools/omp-extensions/tests/plain.test.ts";
  const sandbox = "tools/omp-extensions/tests/sandbox-real.test.ts";
  const repo = fixture(t, {
    "tools/omp-extensions/package.json": "{}",
    [ordinary]: bunPass,
    [sandbox]: bunPass,
  });

  const result = listing(repo.root);
  const full = result.suites.find(({ id }) => id === "bun:tools/omp-extensions/tests");
  assert.deepEqual(full.inputs, [ordinary]);
  const suite = result.suites.find(({ inputs }) => inputs.includes(sandbox));
  assert.equal(suite.id, "bun:tools/omp-extensions/tests/sandbox-real");
  assert.equal(suite.profile, "scenario");
});

test("live Research series remain inventoried separately from offline Research tests", (t) => {
  const offline = "web/research/tests/series-catalog.test.mjs";
  const live = "web/research/tests/series-catalog-live.test.mjs";
  const repo = fixture(t, { [offline]: pass, [live]: pass });

  const result = listing(repo.root);
  const offlineSuite = result.suites.find(({ id }) => id === "node:web/research/tests");
  assert.deepEqual(offlineSuite.inputs, [offline]);
  assert.deepEqual(offlineSuite.args, ["--experimental-strip-types", "--test", offline]);
  assert.equal(offlineSuite.profile, "full");
  const liveSuite = result.suites.find(({ inputs }) => inputs.includes(live));
  assert.ok(liveSuite, "the live Research test should have its own inventory entry");
  assert.deepEqual(
    { id: liveSuite.id, args: liveSuite.args },
    { id: "node:web/research/tests/series-catalog-live", args: ["--test", live] },
  );
  assert.deepEqual(liveSuite.inputs, [live]);
  assert.equal(liveSuite.profile, "scenario");
  assert.ok(liveSuite.requirements.notes.some((note) => note.includes("RESEARCH_LIVE_SERIES=1")));
  assert.deepEqual(result.unassignedJavaScriptTests, []);
});

test("Research package runs each offline file once and leaves live sources to the scenario", (t) => {
  const manifest = "web/research/core/package.json";
  const offline = "web/research/tests/series-catalog.test.mjs";
  const timed = "web/research/tests/agent-latency.test.mjs";
  const deadline = "web/research/tests/source-calls.test.mjs";
  const other = "web/research/tests/another-live.test.mjs";
  const live = "web/research/tests/series-catalog-live.test.mjs";
  const repo = fixture(t, {
    [manifest]: readFileSync(new URL("../web/research/core/package.json", import.meta.url)),
    [offline]: pass.replace("fixture", "offline catalog"),
    [timed]: pass.replace("fixture", "timed source reads"),
    [deadline]: pass.replace("fixture", "source deadline"),
    [other]: pass.replace("fixture", "another offline test"),
    [live]: `import test from "node:test";
      test("live catalog", () => {
        if (process.env.RESEARCH_LIVE_SERIES !== "1") throw Error("unexpected live execution");
      });`,
  });
  const offlineRun = invoke(repo.root, "run", "--suite", "package:web/research/core");
  assert.equal(offlineRun.status, 0, offlineRun.stdout + offlineRun.stderr);
  // Both timing files run serially before the batch of unrelated tests.
  assert.equal(offlineRun.stdout.match(/timed source reads/g)?.length, 1);
  const batches = offlineRun.stdout.split(/(?:ℹ|#) tests \d+/);
  assert.equal(batches.length, 3, offlineRun.stdout);
  assert.match(batches[0], /timed source reads/);
  assert.equal(offlineRun.stdout.match(/source deadline/g)?.length, 1);
  assert.match(batches[0], /source deadline/);
  assert.match(
    JSON.parse(readFileSync(join(repo.root, manifest))).scripts.test,
    /^node --test --test-concurrency=1 /,
  );
  assert.match(batches[1], /offline catalog/);
  assert.match(offlineRun.stdout, /offline catalog/);
  assert.match(offlineRun.stdout, /another offline test/);
  assert.doesNotMatch(offlineRun.stdout, /live catalog/);
  const { suites } = listing(repo.root);
  for (const path of [offline, timed, deadline, other, live]) {
    const owners = suites.filter((suite) => suite.inputs.includes(path));
    assert.deepEqual(
      owners.map(({ id, profile }) => [id, profile]),
      path === live
        ? [["node:web/research/tests/series-catalog-live", "scenario"]]
        : [["package:web/research/core", "full"]],
      path,
    );
  }
  const liveRun = spawnSync("npm", ["run", "test:live"], {
    cwd: join(repo.root, "web/research/core"),
    env: { ...env, NODE_TEST_CONTEXT: undefined },
    encoding: "utf8",
  });
  assert.equal(liveRun.status, 0, liveRun.stdout + liveRun.stderr);
  assert.match(liveRun.stdout, /live catalog/);
  assert.doesNotMatch(liveRun.stdout, /offline/);
});

test("external Harbor verifiers remain declared scenario profiles with their prerequisites", (t) => {
  const repo = fixture(t, {
    "eval/harbor-tasks/example/tests/test_outputs.py": "def test_example(): assert True\n",
  });
  const result = listing(repo.root);
  const suite = result.suites[0];
  assert.equal(suite.profile, "scenario");
  assert.deepEqual(result.profiles.full, []);
  assert.deepEqual(result.profiles.scenario, [suite.id]);
  assert.ok(suite.requirements.notes.some((note) => note.includes("/app")));
});

test("the dependency key follows both installed packages without unrelated invalidations", (t) => {
  const manifest = JSON.stringify({
    scripts: { test: "node --test" },
    packageManager: "bun@1.4.4",
    dependencies: { dep: "1" },
  });
  const app = "integrations/company-os-chatgpt";
  const peer = "services/company-os-mcp-server";
  const repo = fixture(t, {
    [app + "/package.json"]: manifest,
    [app + "/bun.lock"]: "one",
    [peer + "/package.json"]: manifest,
    [peer + "/bun.lock"]: "two",
    "tools/other/package.json": manifest,
    "tools/other/bun.lock": "three",
  });
  const current = () => listing(repo.root).suites.find(({ id }) => id === "package:" + app);
  const original = current();
  assert.match(original.dependencyDigest, /^[a-f0-9]{64}$/);
  repo.add({ "tools/other/bun.lock": "unrelated" });
  assert.equal(current().dependencyDigest, original.dependencyDigest);
  let previous = original.dependencyDigest;
  for (const path of [
    app + "/bun.lock",
    peer + "/bun.lock",
    peer + "/package.json",
    app + "/package.json",
  ]) {
    repo.add({ [path]: path.endsWith(".json") ? manifest + "\n" : "updated" });
    const digest = current().dependencyDigest;
    assert.notEqual(digest, previous, path);
    previous = digest;
  }
});

test("an empty package setup cannot schedule an empty module cache", (t) => {
  const repo = fixture(t, {
    "services/plain/package.json": JSON.stringify({ scripts: { test: "node --test" } }),
    "scripts/test_one.py": "import unittest\n",
    "services/deps/package.json": JSON.stringify({
      scripts: { test: "node --test" },
      dependencies: { dep: "1" },
    }),
    "services/deps/package-lock.json": "{}",
  });
  const suites = listing(repo.root).suites;
  const byId = (id) => suites.find((s) => s.id === id);
  assert.equal(byId("package:services/plain").cacheDependencies, false);
  assert.equal(byId("python:scripts:unittest").cacheDependencies, false);
  assert.equal(byId("package:services/deps").cacheDependencies, true);
});

test("script fixtures with native prerequisites run once in dedicated full suites", (t) => {
  const repo = fixture(t, {
    "scripts/other.test.mjs": pass,
    "scripts/handbook-approval-race.test.mjs": pass,
    "scripts/handbook-publication-admission-race.test.mjs": pass,
    "scripts/handbook-proposals-postgres.test.mjs": pass,
    "scripts/db-artifact-safety.test.mjs": pass,
    "scripts/company-os-desktop-task-binding.test.mjs": pass,
    "scripts/company-os-local-auth.test.mjs": pass,
  });
  const { suites } = listing(repo.root);
  const full = Object.fromEntries(
    suites.filter((s) => s.profile === "full").map((s) => [s.id, s.inputs]),
  );
  assert.deepEqual(full, {
    "node:scripts": ["scripts/other.test.mjs"],
    "node:scripts:handbook": [
      "scripts/handbook-approval-race.test.mjs",
      "scripts/handbook-proposals-postgres.test.mjs",
      "scripts/handbook-publication-admission-race.test.mjs",
    ],
    "node:scripts:desktop-binding": [
      "scripts/company-os-desktop-task-binding.test.mjs",
      "scripts/company-os-local-auth.test.mjs",
      "scripts/db-artifact-safety.test.mjs",
    ],
  });
});

test("all Console files keep one full-suite owner across native runners", (t) => {
  const files = [
    "device-file-backend",
    "device-keychain-scope",
    "beads-viewer-evidence",
    "cass-memory-promotion",
    "other",
  ].map((name) => `scripts/${name}.test.mjs`);
  const repo = fixture(t, {
    "web/company-console/package.json": JSON.stringify({
      scripts: { test: "node --test scripts/a.test.mjs" },
    }),
    "web/company-console/scripts/a.test.mjs": pass,
    "scripts/console-orphan-tests.mjs": consoleGuard,
    "scripts/console-orphan-tests.allowlist": files.join("\n") + "\n",
    ...Object.fromEntries(files.map((path) => [`web/company-console/${path}`, pass])),
  });
  const full = listing(repo.root).suites.filter(
    (s) => s.profile === "full" && s.id.startsWith("node:console-"),
  );
  assert.deepEqual(
    full.flatMap((s) => s.inputs).sort(),
    files.map((path) => `web/company-console/${path}`).sort(),
  );
  for (const [id, selected] of [
    ["keychain", files.slice(0, 2)],
    ["evidence", files.slice(2, 4)],
    ["orphans", files.slice(4)],
  ]) {
    const suite = full.find((s) => s.id === `node:console-${id}`);
    assert.deepEqual(suite.args.slice(suite.args.indexOf("--test") + 1).sort(), selected.sort());
    assert.ok(suite.installDirectories.includes("web/company-console"));
  }
});
