import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const script = "scripts/company-os-mutation-auth-inventory.mjs";
const guard = "src/company_os/decision_curation/store.rs";

function errors(cwd) {
  const result = spawnSync(process.execPath, [script, "--summary", "--check"], {
    cwd,
    encoding: "utf8",
    timeout: 60000,
  });
  assert.ok(result.status === 0 || result.status === 1, result.stderr);
  return JSON.parse(result.stdout).classification_errors.filter((error) =>
    /decision.curat|curation_tx/.test(error),
  );
}

test("curation mutations retain locked, revalidated tenant and human authority", () => {
  assert.deepEqual(errors(root), []);
});

test("removing curation locking, admission or human checks invalidates the proof", () => {
  const fixture = mkdtempSync(join(tmpdir(), "decision-curation-admission-"));
  try {
    for (const path of [
      script,
      "config/company-os-mutation-auth-classifications.json",
      "crates/company-os-api/src/http.rs",
      "migrations",
      "src/console/mod.rs",
      "src/company_os",
    ]) {
      const target = join(fixture, path);
      mkdirSync(dirname(target), { recursive: true });
      cpSync(join(root, path), target, { recursive: true });
    }
    assert.deepEqual(errors(fixture), [], "unmodified curation fixture must pass");
    const path = join(fixture, guard);
    const original = readFileSync(path, "utf8");
    for (const check of [
      "lock_mutation_authority_tx",
      "revalidate_mutation_admission_tx",
      "active_human_decider_authority_tx",
      "role_is_owner_or_admin",
    ]) {
      const mutated = original.replace(`${check}(`, `removed_${check}(`);
      assert.notEqual(mutated, original, `${check} mutation must apply`);
      writeFileSync(path, mutated);
      assert.ok(
        errors(fixture).some((error) => error.includes("curation_tx")),
        `removing ${check} must invalidate the admission proof`,
      );
      writeFileSync(path, original);
    }
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});
