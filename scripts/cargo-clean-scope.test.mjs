import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const wrapper = new URL("./cargo-reliable.sh", import.meta.url).pathname;

function run(t, args) {
  const directory = mkdtempSync(join(tmpdir(), "cargo-clean-scope-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const target = join(directory, "target");
  mkdirSync(join(target, "debug"), { recursive: true });
  const sentinel = join(target, "debug", "native-artifact");
  writeFileSync(sentinel, "preserve native cache\n");
  // The external executable is inert: no test ever invokes destructive Cargo.
  symlinkSync("/usr/bin/true", join(directory, "cargo"));
  const result = spawnSync("bash", [wrapper, "clean", ...args], {
    encoding: "utf8",
    env: { ...process.env, PATH: `${directory}:${process.env.PATH}`, HSM_CARGO_TARGET_DIR: target },
    timeout: 10_000,
  });
  assert.equal(readFileSync(sentinel, "utf8"), "preserve native cache\n");
  return result;
}

test("platform-only clean requires an explicit artifact subtree", (t) => {
  const result = run(t, ["--target", "wasm32-unknown-unknown"]);
  assert.equal(result.status, 64, result.stderr);
  assert.match(result.stderr, /--target-dir/);
});

test("inline platform-only clean also refuses ambiguous scope", (t) => {
  assert.equal(run(t, ["--target=wasm32-unknown-unknown"]).status, 64);
});

test("explicit target-directory clean remains available", (t) => {
  const result = run(t, ["--target=wasm32-unknown-unknown", "--target-dir=/private/tmp/task-owned-wasm-fixture"]);
  assert.equal(result.status, 0, result.stderr);
});

test("package-scoped clean retains existing behavior", (t) => {
  const result = run(t, ["-p", "hyper-stigmergy"]);
  assert.equal(result.status, 0, result.stderr);
});
