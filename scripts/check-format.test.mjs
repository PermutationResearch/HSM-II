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

const cli =
  process.env.HSM_CHECK_FORMAT ?? fileURLToPath(new URL("./check-format.mjs", import.meta.url));
const cleanEnv = Object.fromEntries(
  Object.entries(process.env).filter(
    ([key]) => !key.startsWith("GIT_") && key !== "NODE_TEST_CONTEXT",
  ),
);

function fixture(t, initial = { "README.md": "fixture\n" }) {
  const root = mkdtempSync(join(tmpdir(), "hsm-check-format-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const git = (...args) =>
    execFileSync("git", args, { cwd: root, env: cleanEnv, encoding: "utf8" }).trim();
  git("init", "-q");
  const write = (files) => {
    for (const [path, body] of Object.entries(files)) {
      mkdirSync(dirname(join(root, path)), { recursive: true });
      writeFileSync(join(root, path), body);
    }
  };
  const commit = (paths) => {
    git("add", "--", ...paths);
    git(
      "-c",
      "user.name=CI Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "commit",
      "-qm",
      "fixture",
    );
    return git("rev-parse", "HEAD");
  };
  write(initial);
  const base = commit(Object.keys(initial));
  const stub = join(root, "bun-stub");
  const log = join(root, "formatter.jsonl");
  writeFileSync(
    stub,
    `#!/usr/bin/env node
const fs = require("node:fs");
fs.appendFileSync(process.env.BUN_LOG, JSON.stringify(process.argv.slice(2)) + "\\n");
console.error("formatter fixture diagnostic");
process.exit(Number(process.env.BUN_EXIT || 0));
`,
  );
  chmodSync(stub, 0o755);
  const invoke = (args = ["--base", base], extra = {}) => {
    const result = spawnSync(process.execPath, [cli, ...args], {
      cwd: root,
      env: { ...cleanEnv, BUN_BIN: stub, BUN_LOG: log, ...extra },
      encoding: "utf8",
    });
    assert.ifError(result.error);
    return result;
  };
  const calls = () =>
    existsSync(log) ? readFileSync(log, "utf8").trim().split("\n").map(JSON.parse) : [];
  return { root, git, write, commit, base, invoke, calls };
}

test("one read-only formatter receives only eligible committed changes with exact unusual filenames", (t) => {
  const repo = fixture(t, {
    "unchanged.ts": "const unchanged = 1;\n",
    "deleted.ts": "const removed = 1;\n",
    "rename-old.ts": "const renamed = 1;\n",
  });
  const files = {
    "source/with space.ts": "export const a=1;\n",
    "source/with\nnewline.jsx": "export const b=2;\n",
    "source/style.css": "body{}\n",
    "source/query.graphql": "query{hello}\n",
    "data.json": "{}\n",
    "docs/notes.md": "# Notes\n",
    ".github/example.yaml": "name: fixture\n",
    "src/main.rs": "fn main() {}\n",
    "vendor/upstream.js": "unaltered upstream\n",
    "third_party/lib.ts": "unaltered upstream\n",
    "tools/perps-arb-scanner/contracts/lib/upstream.js": "upstream\n",
    "tests/fixtures/malformed.json": "not valid json\n",
    "docs/company-os/evidence/snapshot.json": "bytes\n",
    "web/company-console/app/lib/generated/client.ts": "generated\n",
    "web/research/core/dense.mjs": "export const a=1;\n",
    "web/market-desk/tests/dense.test.mjs": "export const b=2;\n",
    "ARCHITECTURE.generated.md": "generated\n",
    "package-lock.json": "{}\n",
    "pnpm-lock.yaml": "lockfileVersion: 1\n",
  };
  repo.write(files);
  repo.git("mv", "rename-old.ts", "renamed.ts");
  rmSync(join(repo.root, "deleted.ts"));
  repo.commit([...Object.keys(files), "renamed.ts", "deleted.ts"]);
  writeFileSync(join(repo.root, "untracked.ts"), "not selected\n");
  const result = repo.invoke();
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(repo.calls(), [
    [
      "fmt",
      "--check",
      "--no-script",
      "--flavor=oxfmt",
      "--",
      ".github/example.yaml",
      "data.json",
      "docs/notes.md",
      "renamed.ts",
      "source/query.graphql",
      "source/style.css",
      "source/with\nnewline.jsx",
      "source/with space.ts",
    ],
  ]);
  assert.equal(
    readFileSync(join(repo.root, "source/with space.ts"), "utf8"),
    files["source/with space.ts"],
  );
});

test("no eligible changes report Skipped and never invoke a formatter", (t) => {
  const repo = fixture(t);
  repo.write({ "src/main.rs": "fn main() {}\n" });
  repo.commit(["src/main.rs"]);
  const result = repo.invoke();
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /Skipped \(no eligible changed files\)/);
  assert.doesNotMatch(result.stdout, /Passed/i);
  assert.deepEqual(repo.calls(), []);
});

test("formatter failures and diagnostics propagate after exactly one invocation", (t) => {
  const repo = fixture(t);
  repo.write({ "changed.ts": "const value=1\n" });
  repo.commit(["changed.ts"]);
  const result = repo.invoke(undefined, { BUN_EXIT: "37" });
  assert.equal(result.status, 37, result.stderr);
  assert.match(result.stderr, /formatter fixture diagnostic/);
  assert.equal(repo.calls().length, 1);
});

test("invalid Git bases preserve the Git failure and never invoke the formatter", (t) => {
  const repo = fixture(t);
  const expected = spawnSync(
    "git",
    ["rev-parse", "--verify", "--end-of-options", "nonexistent^{commit}"],
    { cwd: repo.root, env: cleanEnv },
  );
  const result = repo.invoke(["--base", "nonexistent"]);
  assert.equal(result.status, expected.status);
  assert.match(result.stderr, /fatal:/);
  assert.deepEqual(repo.calls(), []);
});

test("a comparison commit is mandatory", (t) => {
  const repo = fixture(t);
  for (const args of [[], ["--base"], ["--base", ""], ["--changed", repo.base]]) {
    assert.equal(repo.invoke(args).status, 2);
  }
  assert.deepEqual(repo.calls(), []);
});
