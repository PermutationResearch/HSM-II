import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const inventoryScript = "scripts/company-os-mutation-auth-inventory.mjs";
const compilerModule = "src/company_os/governed_analytics/compiled.rs";

function inventory(cwd) {
  const result = spawnSync(process.execPath, [inventoryScript, "--summary", "--check"], {
    cwd,
    encoding: "utf8",
    timeout: 60000,
  });
  assert.ok(result.status === 0 || result.status === 1, result.stderr);
  return JSON.parse(result.stdout);
}

function compilerErrors(report) {
  return report.classification_errors.filter((error) =>
    /governed-analytics|compiled_mutation_tx/.test(error),
  );
}

// This is deliberately a scoped contract: the global inventory separately
// reports pre-existing failures outside analytics. It must not call them passed.
test("compiler HTTP mutations retain their own locked, revalidated transaction", () => {
  assert.deepEqual(compilerErrors(inventory(root)), []);
});

test("the inventory rejects removing compiler authority or human review checks", () => {
  const fixture = mkdtempSync(join(tmpdir(), "analytics-admission-contract-"));
  try {
    for (const path of [
      inventoryScript,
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
    assert.deepEqual(
      compilerErrors(inventory(fixture)),
      [],
      "unmodified analytics fixture must pass",
    );
    const path = join(fixture, compilerModule);
    const original = readFileSync(path, "utf8");
    for (const check of [
      "lock_mutation_authority_tx",
      "revalidate_mutation_admission_envelope_tx",
      "active_human_decider_authority_tx",
      "role_is_owner_or_admin",
    ]) {
      const mutated = original.replace(`${check}(`, `missing_${check}(`);
      assert.notEqual(mutated, original, `${check} mutation must apply`);
      writeFileSync(path, mutated);
      const errors = compilerErrors(inventory(fixture));
      assert.ok(
        errors.some((error) => error.includes("compiled_mutation_tx")),
        `removing ${check} must break the compiler admission proof: ${JSON.stringify(errors)}`,
      );
      writeFileSync(path, original);
    }
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});
