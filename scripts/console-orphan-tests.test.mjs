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
const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_")));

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
  const result = spawnSync(process.execPath, [guard, "--package", dir, "--allowlist", join(dir, "orphans.allowlist")], {
    cwd: dir,
    env,
    encoding: "utf8",
  });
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
    tracked: ["scripts/pre.test.mjs", "scripts/direct.test.mjs", "scripts/hook.test.mjs", "scripts/unit.test.mjs", "app/lib/model.test.ts"],
  });
  assert.deepEqual(check(dir), { status: 0, stderr: "" });
});

test("a test outside the chain fails, even when another script runs it", (t) => {
  const dir = fixture(t, {
    scripts: { test: "node --test scripts/a.test.mjs", "test:browser": "node --test scripts/b-browser.test.mjs" },
    tracked: ["scripts/a.test.mjs", "scripts/b-browser.test.mjs", "scripts/c.test.mjs"],
  });
  const result = check(dir);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /scripts\/b-browser\.test\.mjs: not run by npm test\. Add it to the test chain/);
  assert.match(result.stderr, /scripts\/c\.test\.mjs: not run by npm test/);
});

test("another package's npm test does not count as this package's chain", (t) => {
  const dir = fixture(t, {
    scripts: { test: "npm --prefix ../other test && node --test scripts/a.test.mjs" },
    tracked: ["scripts/a.test.mjs", "scripts/b.test.mjs"],
  });
  assert.match(check(dir).stderr, /scripts\/b\.test\.mjs: not run by npm test/);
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
  assert.match(result.stderr, /remove scripts\/a\.test\.mjs; npm test runs it now/);
  assert.match(result.stderr, /remove scripts\/gone\.test\.mjs/);
});
