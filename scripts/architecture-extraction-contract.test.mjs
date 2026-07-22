import assert from "node:assert/strict";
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

test("A7 RooDB/MySQL is optional and root lib can compile without it", () => {
  const cargoToml = readFileSync(join(repoRoot, "Cargo.toml"), "utf8");
  const lib = readFileSync(join(repoRoot, "src/lib.rs"), "utf8");
  const lcmStorage = readFileSync(join(repoRoot, "src/lcm/storage.rs"), "utf8");
  const ledger = readFileSync(join(repoRoot, "docs/company-os/ARCHITECTURE_EXTRACTION_LEDGER.md"), "utf8");

  assert.match(cargoToml, /legacy-roodb\s*=\s*\[/);
  assert.match(cargoToml, /mysql_async = \{[^}]*optional = true/);
  assert.match(cargoToml, /default = \[[^\]]*"legacy-roodb"/);
  assert.match(lib, /#\[cfg\(feature = "legacy-roodb"\)\]\s*pub mod database;/);
  assert.match(lcmStorage, /#\[cfg\(feature = "legacy-roodb"\)\]\s*pub struct RooStorage/);
  assert.match(ledger, /check --lib --no-default-features/);
  assert.doesNotMatch(ledger, /remaining A7 compile blockers are unconditional RooDB\/MySQL references/);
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
    "main.rs",
  ];

  assert.equal(catalog.binaries.length, bins.length);
  for (const bin of bins) {
    assert.equal(catalogNames.has(bin), true, `${bin} missing from binary consolidation catalog`);
  }
  assert.equal(catalog.binary_count, bins.length);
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
