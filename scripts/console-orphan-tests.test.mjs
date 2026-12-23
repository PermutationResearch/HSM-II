// node --test scripts/console-orphan-tests.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const guard = join(dirname(fileURLToPath(import.meta.url)), "console-orphan-tests.mjs");
// Git hooks export GIT_DIR. Inherited, it points every fixture git command at
// the real repository instead of the scratch one.
const env = Object.fromEntries(
  Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_")),
);

// A git repo holding one package. `tracked` files are committed to the index;
// `untracked` files exist on disk only, like another session's work.
function fixture(t, { scripts, tracked, untracked = [], allowlist = "" }) {
  const dir = mkdtempSync(join(tmpdir(), "orphan-tests-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  writeFileSync(join(dir, "package.json"), JSON.stringify({ scripts }));
  for (const path of [...tracked, ...untracked]) {
    mkdirSync(dirname(join(dir, path)), { recursive: true });
    writeFileSync(join(dir, path), "");
  }
  execFileSync("git", ["init", "-q"], { cwd: dir, env });
  if (tracked.length) execFileSync("git", ["add", "--", ...tracked], { cwd: dir, env });
  writeFileSync(join(dir, "orphans.allowlist"), allowlist);
  return dir;
}

function check(dir) {
  const result = spawnSync(
    process.execPath,
    [guard, "--package", dir, "--allowlist", join(dir, "orphans.allowlist")],
    {
      cwd: dir,
      env,
      encoding: "utf8",
    },
  );
  return { status: result.status, stderr: result.stderr };
}

test("tests reached through pretest, nested npm run and its hooks are not orphans", (t) => {
  const dir = fixture(t, {
    scripts: {
      pretest: "node --test scripts/pre.test.mjs",
      test: "node --test ./scripts/direct.test.mjs && npm run -s test:unit",
      "pretest:unit": "node --test scripts/hook.test.mjs",
      "test:unit": "node --test scripts/unit.test.mjs app/lib/model.test.ts",
    },
    tracked: [
      "scripts/pre.test.mjs",
      "scripts/direct.test.mjs",
      "scripts/hook.test.mjs",
      "scripts/unit.test.mjs",
      "app/lib/model.test.ts",
    ],
  });
  assert.deepEqual(check(dir), { status: 0, stderr: "" });
});

test("nested bun run chains include each script's pre/post hooks", (t) => {
  const dir = fixture(t, {
    scripts: {
      pretest: "node --test scripts/pre.test.mjs",
      test: "bun run --silent test:unit",
      "pretest:unit": "node --test scripts/unit-pre.test.mjs",
      "test:unit": "bun --silent run test:leaf",
      "posttest:unit": "node --test scripts/unit-post.test.mjs",
      "pretest:leaf": "node --test scripts/leaf-pre.test.mjs",
      "test:leaf": "node --test scripts/leaf.test.mjs",
      "posttest:leaf": "node --test scripts/leaf-post.test.mjs",
      posttest: "node --test scripts/post.test.mjs",
    },
    tracked: [
      "scripts/pre.test.mjs",
      "scripts/unit-pre.test.mjs",
      "scripts/unit-post.test.mjs",
      "scripts/leaf-pre.test.mjs",
      "scripts/leaf.test.mjs",
      "scripts/leaf-post.test.mjs",
      "scripts/post.test.mjs",
    ],
  });
  assert.deepEqual(check(dir), { status: 0, stderr: "" });
});

test("a Bun chain still rejects tests reachable only from a detached script", (t) => {
  const dir = fixture(t, {
    scripts: {
      test: "bun run test:unit",
      "test:unit": "node --test scripts/unit.test.mjs",
      "test:detached": "bun run test:orphan",
      "test:orphan": "node --test scripts/orphan.test.mjs",
    },
    tracked: ["scripts/unit.test.mjs", "scripts/orphan.test.mjs"],
  });
  const result = check(dir);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /scripts\/orphan\.test\.mjs: not run/);
  assert.doesNotMatch(result.stderr, /scripts\/unit\.test\.mjs: not run/);
});

test("Bun's built-in test command does not imply a package script is reached", (t) => {
  const dir = fixture(t, {
    scripts: { test: "bun test", "test:unit": "node --test scripts/unit.test.mjs" },
    tracked: ["scripts/unit.test.mjs"],
  });
  assert.equal(check(dir).status, 1);
});

for (const command of ["bun --cwd ../other run test:unit", "bun run --cwd ../other test:unit"]) {
  test(`another package's ${command} does not count as local coverage`, (t) => {
    const dir = fixture(t, {
      scripts: { test: command, "test:unit": "node --test scripts/unit.test.mjs" },
      tracked: ["scripts/unit.test.mjs"],
    });
    assert.equal(check(dir).status, 1);
  });
}

test("a test outside the chain fails, even when another script runs it", (t) => {
  const dir = fixture(t, {
    scripts: {
      test: "node --test scripts/a.test.mjs",
      "test:browser": "node --test scripts/b-browser.test.mjs",
    },
    tracked: ["scripts/a.test.mjs", "scripts/b-browser.test.mjs", "scripts/c.test.mjs"],
  });
  const result = check(dir);
  assert.equal(result.status, 1);
  assert.match(
    result.stderr,
    /scripts\/b-browser\.test\.mjs: not run by the package test script\. Add it to the test chain/,
  );
  assert.match(result.stderr, /scripts\/c\.test\.mjs: not run by the package test script/);
});

test("another package's npm test does not count as this package's chain", (t) => {
  const dir = fixture(t, {
    scripts: { test: "npm --prefix ../other test && node --test scripts/a.test.mjs" },
    tracked: ["scripts/a.test.mjs", "scripts/b.test.mjs"],
  });
  assert.match(check(dir).stderr, /scripts\/b\.test\.mjs: not run by the package test script/);
});

test("allowlisted orphans pass, and untracked test files are ignored", (t) => {
  const dir = fixture(t, {
    scripts: { test: "node --test scripts/a.test.mjs" },
    tracked: ["scripts/a.test.mjs", "scripts/old.test.mjs"],
    untracked: ["scripts/someone-elses.test.mjs"],
    allowlist: "# known orphans\nscripts/old.test.mjs  # npm run nothing\n",
  });
  assert.deepEqual(check(dir), { status: 0, stderr: "" });
});

test("an allowlist entry that is now run, or deleted, must be removed", (t) => {
  const dir = fixture(t, {
    scripts: { test: "node --test scripts/a.test.mjs" },
    tracked: ["scripts/a.test.mjs"],
    allowlist: "scripts/a.test.mjs\nscripts/gone.test.mjs\n",
  });
  const result = check(dir);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /remove scripts\/a\.test\.mjs; the package test script runs it now/);
  assert.match(result.stderr, /remove scripts\/gone\.test\.mjs/);
});
