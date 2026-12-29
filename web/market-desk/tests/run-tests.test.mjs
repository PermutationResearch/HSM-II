import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

function fixture(t, serial) {
  const root = mkdtempSync(join(tmpdir(), "market-runner-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "scripts"));
  mkdirSync(join(root, "tests"));
  copyFileSync(
    new URL("../scripts/run-tests.mjs", import.meta.url),
    join(root, "scripts/run-tests.mjs"),
  );
  writeFileSync(join(root, "package.json"), JSON.stringify({ scripts: { "test:serial": serial } }));
  const calls = join(root, "calls");
  const write = (file, code) =>
    writeFileSync(
      join(root, "tests", file),
      'import { appendFileSync } from "node:fs";\n' +
        `appendFileSync("calls", "${file}\\n");\n${code}`,
    );
  write("first.mjs", "process.exitCode = 42;");
  write(
    "last.test.mjs",
    'if(!process.execArgv.includes("--no-warnings")) throw Error("missing flag");',
  );
  const { NODE_TEST_CONTEXT, ...env } = process.env;
  const child = spawnSync(process.execPath, ["scripts/run-tests.mjs"], {
    cwd: root,
    encoding: "utf8",
    env,
  });
  assert.ifError(child.error);
  return { ...child, calls };
}

test("the scheduler runs each original command once, preserves flags and reports a failing child", (t) => {
  const result = fixture(t, "node tests/first.mjs && node --no-warnings tests/last.test.mjs");
  assert.equal(result.status, 42, result.stderr);
  assert.deepEqual(readFileSync(result.calls, "utf8").trim().split("\n").sort(), [
    "first.mjs",
    "last.test.mjs",
  ]);
  assert.doesNotMatch(result.stderr, /missing flag/);
});

test("a duplicate or unrecognized test command cannot silently disappear", (t) => {
  for (const bad of ["node tests/first.mjs", "echo ok"]) {
    const result = fixture(t, "node tests/first.mjs && " + bad);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /(?:Duplicate|Unsupported) test command/);
  }
});
