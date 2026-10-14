import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

const repoRoot = new URL("..", import.meta.url).pathname;

test("A3 hsm-core crate exists for dependency-light domain value objects", () => {
  const cargoToml = readFileSync(join(repoRoot, "Cargo.toml"), "utf8");
  const coreTomlPath = join(repoRoot, "crates/hsm-core/Cargo.toml");
  const coreLibPath = join(repoRoot, "crates/hsm-core/src/lib.rs");

  assert.match(cargoToml, /"crates\/hsm-core"/);
  assert.equal(existsSync(coreTomlPath), true);
  assert.equal(existsSync(coreLibPath), true);

  const coreToml = readFileSync(coreTomlPath, "utf8");
  const coreLib = readFileSync(coreLibPath, "utf8");

  assert.match(coreToml, /name = "hsm-core"/);
  assert.doesNotMatch(coreToml, /tokio|sqlx|mysql_async|rusqlite|reqwest|axum/);
  assert.match(coreLib, /pub struct CompanyId/);
  assert.match(coreLib, /pub enum TaskState/);
});

test("A2 research workspace member owns research-module migration metadata", () => {
  const cargoToml = readFileSync(join(repoRoot, "Cargo.toml"), "utf8");
  const researchTomlPath = join(repoRoot, "research/hsm-research/Cargo.toml");
  const researchLibPath = join(repoRoot, "research/hsm-research/src/lib.rs");

  assert.match(cargoToml, /"research\/hsm-research"/);
  assert.equal(existsSync(researchTomlPath), true);
  assert.equal(existsSync(researchLibPath), true);

  const researchLib = readFileSync(researchLibPath, "utf8");
  assert.match(researchLib, /ResearchModule/);
  for (const moduleName of ["cass", "dream", "dspy", "federation", "harness", "kuramoto", "prolog"]) {
    assert.match(researchLib, new RegExp(moduleName));
  }
});

test("A7 canonical root has no RooDB/MySQL dependency or retired persistence implementation", () => {
  const metadata = JSON.parse(execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], { cwd: repoRoot, encoding: "utf8" }));
  const rootPackage = metadata.packages.find((pkg) => pkg.name === "hyper-stigmergy" && pkg.manifest_path === join(repoRoot, "Cargo.toml"));
  assert.ok(rootPackage, "root package missing from Cargo metadata");
  assert.equal(rootPackage.dependencies.some((dependency) => dependency.name === "mysql_async"), false, "removed MySQL dependency must not return, including renamed declarations");
  assert.equal(Object.hasOwn(rootPackage.features, "legacy-roodb"), false, "retired RooDB feature must not return");
  assert.equal(existsSync(join(repoRoot, "src/database.rs")), false, "retired RooDB implementation must not return");
  assert.doesNotMatch(readFileSync(join(repoRoot, "src/lib.rs"), "utf8"), /(?:pub\s+)?mod database\s*;/);
  assert.doesNotMatch(readFileSync(join(repoRoot, "src/lcm/storage.rs"), "utf8"), /RooStorage|mysql_async/);
  assert.match(readFileSync(join(repoRoot, "docs/company-os/ARCHITECTURE_EXTRACTION_LEDGER.md"), "utf8"), /Postgres-only/);
});

test("A8 binary consolidation catalog classifies every current binary", () => {
  const catalogPath = join(repoRoot, "docs/company-os/BINARY_CONSOLIDATION_CATALOG.json");
  assert.equal(existsSync(catalogPath), true);

  const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
  const catalogNames = new Set(catalog.binaries.map((entry) => entry.file));
  const bins = [
    ...readdirSync(join(repoRoot, "src/bin")).filter((name) => name.endsWith(".rs")),
    ...readdirSync(join(repoRoot, "crates/hsm-agent-cli/src/bin")).filter((name) =>
      name.endsWith(".rs"),
    ),
    ...(existsSync(join(repoRoot, "src/main.rs")) ? ["main.rs"] : []),
  ];

  // The catalog covers every workspace bin target; the exact one-to-one match
  // against Cargo metadata is owned by scripts/runtime-inventory-contract.mjs
  // and scripts/hsm-agent-release-contract.test.mjs. This file-system scan
  // proves the root and agent CLI entrypoints are among the classified rows.
  for (const bin of bins) {
    assert.equal(catalogNames.has(bin), true, `${bin} missing from binary consolidation catalog`);
  }
  assert.equal(catalog.binary_count, catalog.binaries.length);
  assert.equal(catalog.target_count, 9);
  assert.ok(catalog.binaries.some((entry) => entry.target === "canonical"));
  assert.ok(catalog.binaries.some((entry) => entry.target === "consolidate"));
  for (const entry of catalog.binaries) {
    assert.ok(catalog.targets.includes(entry.target), `${entry.file} has unknown target`);
    assert.ok(
      ["canonical", "adapter", "migration-only", "research", "retire"].includes(
        catalog.decision_map[entry.target],
      ),
      `${entry.file} target has no runtime decision mapping`,
    );
  }
});

test("retired binary sources cannot silently reenter the active runtime", () => {
  const catalog = JSON.parse(readFileSync(join(repoRoot, "docs/company-os/BINARY_CONSOLIDATION_CATALOG.json"), "utf8"));
  const activeNames = new Set(catalog.binaries.map((entry) => entry.file));
  const retired = catalog.retired_binaries;
  assert.ok(Array.isArray(retired) && retired.length > 0, "retirement history must remain explicit");
  for (const entry of retired) {
    assert.equal(activeNames.has(entry.file), false, `${entry.file} is both active and retired`);
    assert.equal(entry.status, "source_removed");
    for (const directory of ["src/bin", "crates/hsm-agent-cli/src/bin"]) {
      assert.equal(existsSync(join(repoRoot, directory, entry.file)), false, `${entry.file} returned without reviewed active classification`);
    }
    if (entry.file === "main.rs") assert.equal(existsSync(join(repoRoot, "src/main.rs")), false);
  }
  assert.doesNotMatch(readFileSync(join(repoRoot, "Cargo.toml"), "utf8"), /legacy-binaries\s*=\s*\[/, "retired quarantine feature must not return");
});
