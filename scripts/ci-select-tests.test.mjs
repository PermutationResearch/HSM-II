import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const cli =
  process.env.HSM_CI_TEST_SELECTOR ??
  fileURLToPath(new URL("./ci-select-tests.mjs", import.meta.url));
const env = Object.fromEntries(
  Object.entries(process.env).filter(
    ([key]) => !key.startsWith("GIT_") && key !== "NODE_TEST_CONTEXT",
  ),
);
const dep = "export const value = 1;\n";
const dependent =
  'import test from "node:test"; import assert from "node:assert/strict"; import { value } from "../src/value.mjs"; test("value", () => assert.equal(value, 1));\n';

function fixture(t, files = {}) {
  const root = mkdtempSync(join(tmpdir(), "ci-select-tests-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", args, { cwd: root, env, stdio: "pipe" });
  const put = (path, body) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), body);
  };
  git("init", "-q");
  for (const [path, body] of Object.entries({
    "src/value.mjs": dep,
    "tests/value.test.mjs": dependent,
    ...files,
  }))
    put(path, body);
  git("add", ".");
  git(
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=fixture@example.invalid",
    "commit",
    "-qm",
    "base",
  );
  git("update-ref", "refs/remotes/origin/main", "HEAD");
  return { root, git, put };
}

function invoke(repo, ...args) {
  const child = spawnSync(
    process.execPath,
    [cli, "--root", repo.root, "--base", "origin/main", "--event", "pull_request", ...args],
    { env, encoding: "utf8" },
  );
  assert.ifError(child.error);
  return { status: child.status, stdout: child.stdout, stderr: child.stderr };
}

function selection(repo, ...args) {
  const result = invoke(repo, ...args);
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
}

test("a real changed dependency selects a failing test through a transitive re-export", (t) => {
  const repo = fixture(t, {
    "src/bridge.mjs": 'export { value } from "./value.mjs";\n',
    "tests/value.test.mjs": dependent.replace("../src/value.mjs", "../src/bridge.mjs"),
    "tests/unrelated.test.mjs": 'import test from "node:test"; test("unrelated", () => {});\n',
  });
  repo.put("src/value.mjs", "export const value = 2;\n");
  const result = selection(repo);
  assert.equal(result.mode, "selected");
  assert.deepEqual(result.tests, ["tests/value.test.mjs"]);
  assert.deepEqual(result.diff.paths, ["src/value.mjs"]);
  const run = spawnSync(process.execPath, ["--test", ...result.tests], {
    cwd: repo.root,
    env,
    encoding: "utf8",
  });
  assert.equal(run.status, 1, run.stdout + run.stderr);
  assert.match(run.stdout + run.stderr, /2 !== 1/);
});

test("a supplied manifest cannot hide an actual second change", (t) => {
  const repo = fixture(t, { "src/other.mjs": dep });
  repo.put("src/value.mjs", "export const value = 2;\n");
  repo.put("src/other.mjs", "export const value = 3;\n");
  const manifest = join(repo.root, "manifest.json");
  writeFileSync(manifest, JSON.stringify(["src/value.mjs"]));
  const result = invoke(repo, "--changed-file", manifest);
  assert.equal(result.status, 2);
  assert.match(result.stderr, /actual Git diff.*hidden changes/);
  writeFileSync(manifest, JSON.stringify(["src/value.mjs", "src/other.mjs"]));
  assert.equal(selection(repo, "--changed-file", manifest).mode, "selected");
});

test("configuration, lockfile, fixture, migration, generated and unknown inputs force full mode", (t) => {
  for (const path of [
    "web/vitest.config.ts",
    "web/bun.lock",
    "tests/shared-fixtures.ts",
    "src/generated/client.ts",
    "migrations/001.sql",
    "README.md",
    "src/global.d.ts",
  ]) {
    const repo = fixture(t, { [path]: "initial\n" });
    repo.put(path, "changed\n");
    repo.put("src/value.mjs", "export const value = 2;\n");
    const result = selection(repo);
    assert.equal(result.mode, "full", path);
    assert.deepEqual(result.tests, []);
  }
});

test("unresolved imports and dynamic or non-imported runtime inputs force full mode", (t) => {
  for (const [extra, reason] of [
    ['import "./missing.mjs";', /unresolved import/],
    ['await import("../src/value.mjs");', /dynamic import/],
    ['import { readFileSync } from "node:fs";', /non-imported runtime inputs/],
  ]) {
    const repo = fixture(t, { "tests/value.test.mjs": `${extra}\n${dependent}` });
    repo.put("src/value.mjs", "export const value = 2;\n");
    const result = selection(repo);
    assert.equal(result.mode, "full", extra);
    assert.match(result.reason, reason);
  }
});

test("TypeScript paths aliases resolve through the existing compiler API", (t) => {
  const repo = fixture(t, {
    "tsconfig.json": JSON.stringify({
      compilerOptions: {
        moduleResolution: "bundler",
        module: "esnext",
        paths: { "@/*": ["./src/*"] },
      },
    }),
    "src/typed.ts": "export const typed = 1;\n",
    "tests/alias.test.ts": 'import { typed } from "@/typed"; void typed;\n',
  });
  repo.put("src/typed.ts", "export const typed = 2;\n");
  const result = selection(repo);
  assert.equal(result.mode, "selected", result.reason);
  assert.deepEqual(result.tests, ["tests/alias.test.ts"]);
});

test("main, merge queue and unspecified events always require the full suite", (t) => {
  const repo = fixture(t);
  repo.put("src/value.mjs", "export const value = 2;\n");
  for (const event of ["push", "merge_group", "local"])
    assert.equal(selection(repo, "--event", event).mode, "full", event);
});

test("renames, deletions, empty diffs and unreachable changes never yield a zero-test selection", (t) => {
  const unchanged = fixture(t);
  assert.equal(selection(unchanged).mode, "full");
  const renamed = fixture(t);
  renamed.git("mv", "src/value.mjs", "src/renamed.mjs");
  assert.equal(selection(renamed).mode, "full");
  const deleted = fixture(t);
  deleted.git("rm", "src/value.mjs");
  assert.equal(selection(deleted).mode, "full");
  const unused = fixture(t, { "src/unused.mjs": dep });
  unused.put("src/unused.mjs", "export const value = 2;\n");
  assert.equal(selection(unused).mode, "full");
});

test("implicit setup files force full mode even when a changed module has a direct importer", (t) => {
  const repo = fixture(t, { "tests/setup.ts": "export {};\n" });
  repo.put("src/value.mjs", "export const value = 2;\n");
  assert.equal(selection(repo).mode, "full");
});

test("unchanged runner configuration and package commands cannot hide arbitrary bootstrap dependencies", (t) => {
  for (const files of [
    { "vitest.config.ts": 'export default { test: { setupFiles: ["src/bootstrap.ts"] } };\n' },
    {
      "package.json": JSON.stringify({
        scripts: { test: "node --import ./src/bootstrap.mjs --test" },
      }),
    },
  ]) {
    const repo = fixture(t, files);
    repo.put("src/value.mjs", "export const value = 2;\n");
    const result = selection(repo);
    assert.equal(result.mode, "full");
    assert.match(result.reason, /configuration|package test commands/);
  }
});

test("selection comes from Git changes rather than comments that resemble imports", (t) => {
  const repo = fixture(t, {
    "tests/comment.test.mjs": '// import { value } from "../src/value.mjs";\n',
  });
  repo.put("src/value.mjs", "export const value = 2;\n");
  assert.deepEqual(selection(repo).tests, ["tests/value.test.mjs"]);
});
