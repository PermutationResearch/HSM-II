import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const reporter =
  process.env.HSM_CI_NO_SKIPS_REPORTER ??
  fileURLToPath(new URL("./ci-no-skips-reporter.mjs", import.meta.url));
function run(t, body, strict = true) {
  const root = mkdtempSync(join(tmpdir(), "ci-complete-run-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const path = join(root, "fixture.test.mjs");
  writeFileSync(path, `import test from 'node:test'; ${body}\n`);
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT;
  delete env.NODE_OPTIONS;
  if (strict) env.NODE_OPTIONS = `--test-reporter=${JSON.stringify(reporter)}`;
  const child = spawnSync(process.execPath, ["--test", path], { env, encoding: "utf8" });
  assert.ifError(child.error);
  return { status: child.status, output: child.stdout + child.stderr };
}
test("a complete passing suite keeps its result and readable output", (t) => {
  const result = run(t, "test('observable pass', () => {});");
  assert.equal(result.status, 0, result.output);
  assert.match(result.output, /observable pass/);
});
test("a real failure stays red with its original diagnostic", (t) => {
  const result = run(t, "test('failure', () => { throw new Error('original failure'); });");
  assert.notEqual(result.status, 0);
  assert.match(result.output, /original failure/);
});
for (const [name, body] of [
  ["skip", "test.skip('missing prerequisite', () => {});"],
  ["todo", "test.todo('unfinished');"],
  ["empty", ""],
])
  test(`${name} cannot report success`, (t) => {
    assert.equal(run(t, body, false).status, 0, "prove stock Node accepts this incomplete run");
    const result = run(t, body);
    assert.notEqual(result.status, 0, result.output);
    assert.match(result.output, /Incomplete test run/);
  });
