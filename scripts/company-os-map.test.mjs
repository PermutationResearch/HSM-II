import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";

import { countLines, isTestPath, parseChurn } from "./company-os-map.mjs";

const SCRIPT = join(resolve(import.meta.dirname, ".."), "scripts", "company-os-map.mjs");

function git(cwd, ...args) {
  const result = spawnSync("git", args, {
    cwd,
    encoding: "utf8",
    env: {
      ...process.env,
      GIT_AUTHOR_NAME: "t",
      GIT_AUTHOR_EMAIL: "t@example.test",
      GIT_COMMITTER_NAME: "t",
      GIT_COMMITTER_EMAIL: "t@example.test",
      GIT_CONFIG_GLOBAL: "/dev/null",
      GIT_CONFIG_NOSYSTEM: "1",
    },
  });
  assert.equal(result.status, 0, `git ${args.join(" ")}: ${result.stderr}`);
  return result.stdout;
}

function write(root, path, text) {
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), text);
}

// A checkout with three commits: app.ts is touched by all three, its test by
// one, README.md is not source, and build/ output is ignored.
function withRepo(run) {
  const root = mkdtempSync(join(tmpdir(), "company-os-map-"));
  try {
    git(root, "init", "-q", "-b", "main");
    write(root, ".gitignore", "build/\n");
    write(root, "src/app.ts", "a\nb\n");
    write(root, "src/app.test.ts", "t\n");
    write(root, "README.md", "# readme\n");
    write(root, "lib/core.rs", "fn main() {}");
    git(root, "add", ".");
    git(root, "commit", "-q", "-m", "one");
    write(root, "src/app.ts", "a\nb\nc\n");
    git(root, "commit", "-q", "-am", "two");
    write(root, "src/app.ts", "a\nb\nc\nd\n");
    write(root, "src/app.test.ts", "t\nu\n");
    git(root, "commit", "-q", "-am", "three");
    write(root, "build/out.js", "x\n".repeat(50));
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function map(root, ...args) {
  const result = spawnSync(process.execPath, [SCRIPT, "--root", root, ...args], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
}

test("isTestPath recognizes test directories and test file names", () => {
  for (const path of [
    "tests/e2e.rs",
    "src/foo/tests/mod.rs",
    "web/__tests__/a.tsx",
    "scripts/x.test.mjs",
    "a/b.spec.ts",
    "crates/x/src/thing_test.rs",
    "tools/test_scan.py",
    "src/company_os/tests.rs",
  ]) {
    assert.equal(isTestPath(path), true, path);
  }
  for (const path of ["src/main.rs", "src/testing.rs", "web/latest.ts", "src/contest/a.ts"]) {
    assert.equal(isTestPath(path), false, path);
  }
});

test("countLines counts a final unterminated line", () => {
  assert.equal(countLines(Buffer.from("")), 0);
  assert.equal(countLines(Buffer.from("a\nb\n")), 2);
  assert.equal(countLines(Buffer.from("a\nb")), 2);
});

test("parseChurn counts each path once per commit", () => {
  const edits = parseChurn("\x01\0\na.ts\0a.ts\0b.ts\0\x01\0\na.ts\0");
  assert.deepEqual(Object.fromEntries(edits), { "a.ts": 2, "b.ts": 1 });
});

test("--json measures tracked source files with lines, tests and commit counts", () => {
  withRepo((root) => {
    const document = map(root, "--json");
    assert.equal(document.schema, "hsm.company_os.code_map.v1");
    assert.match(document.head, /^[0-9a-f]{40}$/);
    assert.equal(document.days, 60);
    assert.deepEqual(document.files, [
      { path: "lib/core.rs", lines: 1, test: false, edits: 1 },
      { path: "src/app.test.ts", lines: 2, test: true, edits: 2 },
      { path: "src/app.ts", lines: 4, test: false, edits: 3 },
    ]);
    assert.deepEqual(document.totals, { files: 3, lines: 7, testLines: 2, edits: 6 });
  });
});

test("--summary ranks hottest files and rolls up top-level areas", () => {
  withRepo((root) => {
    const summary = map(root, "--summary", "--top", "2");
    assert.equal(summary.schema, "hsm.company_os.code_map_summary.v1");
    assert.equal(summary.files, undefined, "summary must not carry every file");
    assert.deepEqual(
      summary.hottest.map((file) => [file.path, file.edits]),
      [["src/app.ts", 3], ["src/app.test.ts", 2]],
    );
    assert.deepEqual(summary.areas, [
      { name: "src", files: 2, lines: 6, edits: 5 },
      { name: "lib", files: 1, lines: 1, edits: 1 },
    ]);
  });
});

test("rejects unknown arguments with a usage exit code", () => {
  const result = spawnSync(process.execPath, [SCRIPT, "--bogus"], { encoding: "utf8" });
  assert.equal(result.status, 2);
  assert.match(result.stderr, /unknown argument: --bogus/);
});

function withTempRepo(setup, run) {
  const root = mkdtempSync(join(tmpdir(), "company-os-map-"));
  try {
    git(root, "init", "-q", "-b", "main");
    setup(root);
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("churn counts edits for paths git would C-quote (quote, tab, backslash, non-ASCII)", () => {
  const names = ['q"uote.ts', "tab\there.ts", "back\\slash.ts", "café.ts", "plain.ts"];
  withTempRepo(
    (root) => {
      for (const name of names) write(root, name, "a\n");
      git(root, "add", ".");
      git(root, "commit", "-q", "-m", "one");
      for (const name of names) write(root, name, "a\nb\n");
      git(root, "commit", "-q", "-am", "two");
    },
    (root) => {
      const document = map(root, "--json");
      assert.deepEqual(
        Object.fromEntries(document.files.map((file) => [file.path, file.edits])),
        Object.fromEntries(names.map((name) => [name, 2])),
      );
    },
  );
});

test("--root inside a repo reports edits for files relative to that subdirectory", () => {
  withTempRepo(
    (root) => {
      write(root, "top.ts", "t\n");
      write(root, "pkg/x.ts", "a\n");
      write(root, "pkg/y.ts", "a\n");
      git(root, "add", ".");
      git(root, "commit", "-q", "-m", "one");
      write(root, "pkg/x.ts", "a\nb\n");
      write(root, "top.ts", "t\nu\n");
      git(root, "commit", "-q", "-am", "two");
      write(root, "top.ts", "t\nu\nv\n");
      git(root, "commit", "-q", "-am", "three: outside --root only");
    },
    (root) => {
      const document = map(join(root, "pkg"), "--json");
      assert.deepEqual(document.files, [
        { path: "x.ts", lines: 2, test: false, edits: 2 },
        { path: "y.ts", lines: 1, test: false, edits: 1 },
      ]);
    },
  );
});

test("a repository with no commits yet maps its staged files with no churn", () => {
  withTempRepo(
    (root) => {
      write(root, "src/new.ts", "a\nb\n");
      git(root, "add", ".");
    },
    (root) => {
      const document = map(root, "--json");
      assert.equal(document.head ?? null, null, "an unborn HEAD has no commit");
      assert.ok(JSON.stringify(document).includes("src/new.ts"), "staged source files are still measured");
    },
  );
});
