import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { cases, coverage, tools } from "./regressions.mjs";

test("all recorded cases retain a source suite and an unambiguous identity", () => {
  const all = Object.values(cases).flat();
  assert.ok(all.length >= 260, "losing a regression requires an explicit review");
  for (const [file, names] of Object.entries(cases)) {
    assert.ok(names.length && new Set(names).size === names.length, file);
    const source = readFileSync(join(tools, file), "utf8");
    assert.ok(
      source.length && names.every((name) => typeof name === "string" && name.trim()),
      file,
    );
  }
});

test("a pass from another file or a duplicate cannot cover a missing case", () => {
  const proof = coverage(["a"], { a: ["one", "two"] });
  proof.record("b", "one", "passed");
  proof.record("a", "two", "passed");
  proof.record("a", "two", "passed");
  assert.throws(() => proof.check(), /missing: a — one\nduplicate: a — two/);
});

test("Node reporter fails closed on skip, todo, filtering, deletion and ordinary failures", (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "test proof "));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  mkdirSync(join(cwd, "ci"));
  for (const file of ["reporter.mjs", "regressions.mjs"]) {
    copyFileSync(join(tools, "ci", file), join(cwd, "ci", file));
  }
  writeFileSync(join(cwd, "ci/regressions.json"), JSON.stringify({ "case.mjs": ["required"] }));
  const run = (body, ...flags) => {
    writeFileSync(join(cwd, "case.mjs"), 'import test from "node:test";\n' + body);
    // The fixture supplies its own reporter. Inheriting the parent CI reporter
    // registers two reporters for a single destination and aborts before testing.
    const env = { PATH: process.env.PATH };
    const r = spawnSync(
      process.execPath,
      ["--test", "--test-reporter=./ci/reporter.mjs", ...flags, "case.mjs"],
      { cwd, encoding: "utf8", env, timeout: 10000 },
    );
    assert.ifError(r.error);
    return r;
  };
  const pass = 'test("required", () => {});';
  const good = run(pass);
  assert.equal(good.status, 0, good.stderr);
  assert.match(good.stdout, /Historical cases passed: 1/);
  for (const result of [
    run('test.skip("required");'),
    run('test.todo("required");'),
    run(pass, "--test-name-pattern=no-match"),
    run('console.log("ok 1 - required");'),
    run(pass + 'test("new", () => {throw Error("additional failure")});'),
  ]) {
    assert.equal(result.status, 1, result.stdout + result.stderr);
  }
});

test("stand-in requires all steps, a clean final summary and successful process", () => {
  for (const file of ["cluster.mjs", "admin.mjs", "page.mjs"]) {
    const lines = cases["microvm/standin/" + file].map((name) => "ok   " + name);
    const run = (...rows) =>
      spawnSync(process.execPath, [join(tools, "ci/standin.mjs"), file], {
        input: rows.join("\n"),
        encoding: "utf8",
        timeout: 5000,
      }).status;
    assert.equal(run(...lines, "0 failed"), 0);
    assert.equal(run(...lines.slice(1), "0 failed"), 1);
    assert.equal(run(...lines), 1);
    assert.equal(run(...lines, "FAIL unexpected", "0 failed"), 1);
  }
});
