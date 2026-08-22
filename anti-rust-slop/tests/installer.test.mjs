import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import test from "node:test";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const installer = join(root, "skills/install-anti-rust-slop/scripts/install.mjs");

function repository() {
  const path = mkdtempSync(join(tmpdir(), "anti-rust-slop-install-"));
  writeFileSync(
    join(path, "Cargo.toml"),
    "[package]\nname='install-fixture'\nversion='0.1.0'\n",
  );
  return path;
}

function run(cwd, ...arguments_) {
  return spawnSync(process.execPath, [installer, ...arguments_], {
    cwd,
    encoding: "utf8",
  });
}

test("dry run is non-mutating and reports the target", () => {
  const cwd = repository();
  const result = run(cwd, "--dry-run");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /Would copy anti-rust-slop/);
  assert.throws(() => readFileSync(join(cwd, "tools/anti-rust-slop/Cargo.toml")));
});

test("installation is idempotent for identical assets", () => {
  const cwd = repository();
  const first = run(cwd);
  assert.equal(first.status, 0, first.stderr);
  assert.match(
    readFileSync(join(cwd, "tools/anti-rust-slop/Cargo.toml"), "utf8"),
    /anti-rust-slop/,
  );
  assert.equal(existsSync(join(cwd, "tools/anti-rust-slop/Cargo.toml.template")), false);

  const second = run(cwd);
  assert.equal(second.status, 0, second.stderr);
  assert.match(second.stdout, /already matches/);
});

test("installer refuses a divergent existing destination", () => {
  const cwd = repository();
  assert.equal(run(cwd).status, 0);
  writeFileSync(join(cwd, "tools/anti-rust-slop/policy.toml"), "locally modified=true\n");

  const result = run(cwd);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Refusing to overwrite/);
});

test("generated target artifacts do not break idempotency", () => {
  const cwd = repository();
  assert.equal(run(cwd).status, 0);
  const generated = join(cwd, "tools/anti-rust-slop/target/debug");
  mkdirSync(generated, { recursive: true });
  writeFileSync(join(generated, "build-artifact"), "generated\n");

  const result = run(cwd);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /already matches/);
});

test("installer refuses paths outside the target repository", () => {
  const cwd = repository();
  const result = run(cwd, "../escaped");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /must stay inside/);
});
