import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "../..");
const SCRIPT = "scripts/company-os-mutation-auth-inventory.mjs";
const ADMISSION_PATH = "src/company_os/http_ops.rs";

function runInventory(cwd = root, args = ["--summary", "--check"]) {
  const result = spawnSync(process.execPath, [SCRIPT, ...args], { cwd, encoding: "utf8" });
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

// A gate that only ever passes proves nothing. Each case below reproduces a real weakening of the
// runtime against an isolated copy of the tree and requires the gate to fail closed.
const FIXTURE_PATHS = [
  SCRIPT,
  "config/company-os-mutation-auth-classifications.json",
  "crates/company-os-api/src/http.rs",
  "migrations",
  "src/console/mod.rs",
  "src/company_os",
];

function withFixture(run) {
  const fixture = mkdtempSync(join(tmpdir(), "hsm-mutation-auth-gate-"));
  try {
    for (const path of FIXTURE_PATHS) {
      const target = join(fixture, path);
      mkdirSync(dirname(target), { recursive: true });
      cpSync(join(root, path), target, { recursive: true });
    }
    const patch = (path, mutate) => {
      const target = join(fixture, path);
      const original = readFileSync(target, "utf8");
      const mutated = mutate(original);
      assert.notEqual(mutated, original, `adversarial mutation did not apply to ${path}`);
      writeFileSync(target, mutated);
      return () => writeFileSync(target, original);
    };
    // The fixture must start green, otherwise a later failure proves nothing.
    assert.equal(runInventory(fixture).status, 0, "unmutated fixture should pass");
    run({ fixture, patch });
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
}

function assertGateRejects(fixture, expected) {
  const result = runInventory(fixture);
  assert.equal(result.status, 1, `gate accepted a weakened runtime: ${result.stdout}`);
  const errors = JSON.parse(result.stdout).classification_errors;
  assert.ok(
    errors.some((error) => error.includes(expected)),
    `expected an error mentioning ${JSON.stringify(expected)}, got ${JSON.stringify(errors)}`,
  );
}

export { runInventory, withFixture, assertGateRejects, ADMISSION_PATH, root, FIXTURE_PATHS };
