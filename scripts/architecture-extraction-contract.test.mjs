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

test("A7 manifest keeps RooDB/MySQL default-off with representative public cfg gates", () => {
  const metadata = JSON.parse(
    execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
      cwd: repoRoot,
      encoding: "utf8",
    }),
  );
  const rootPackage = metadata.packages.find(
    (pkg) => pkg.name === "hyper-stigmergy" && pkg.manifest_path === join(repoRoot, "Cargo.toml"),
  );
  const lib = readFileSync(join(repoRoot, "src/lib.rs"), "utf8");
  const lcmStorage = readFileSync(join(repoRoot, "src/lcm/storage.rs"), "utf8");
  const ledger = readFileSync(join(repoRoot, "docs/company-os/ARCHITECTURE_EXTRACTION_LEDGER.md"), "utf8");

  assert.notEqual(rootPackage, undefined, "root hyper-stigmergy package missing from Cargo metadata");
  const mysqlDependencies = rootPackage.dependencies.filter(
    (dependency) =>
      dependency.name === "mysql_async" && dependency.rename === null && dependency.kind === null,
  );
  assert.ok(
    mysqlDependencies.length > 0,
    "root must declare an unrenamed normal mysql_async dependency",
  );
  assert.ok(
    mysqlDependencies.every((dependency) => dependency.optional),
    "every unrenamed normal mysql_async dependency declaration must be optional",
  );
  assert.ok(
    rootPackage.features["legacy-roodb"]?.includes("dep:mysql_async"),
    "legacy-roodb must explicitly enable dep:mysql_async",
  );
  assert.ok(Object.hasOwn(rootPackage.features, "default"), "root default feature set is missing");

  const reachableDefaultFeatures = new Set();
  const pendingFeatures = ["default"];
  while (pendingFeatures.length > 0) {
    const feature = pendingFeatures.pop();
    if (reachableDefaultFeatures.has(feature)) continue;
    reachableDefaultFeatures.add(feature);
    for (const edge of rootPackage.features[feature] ?? []) {
      const activatesMysqlAsync =
        edge === "dep:mysql_async" || edge === "mysql_async" || edge.startsWith("mysql_async/");
      assert.equal(
        activatesMysqlAsync,
        false,
        `default-reachable feature ${feature} must not activate mysql_async via ${edge}`,
      );
      if (!edge.startsWith("dep:") && !edge.includes("/")) pendingFeatures.push(edge);
    }
  }
  assert.equal(
    reachableDefaultFeatures.has("legacy-roodb"),
    false,
    "legacy-roodb must not be directly or transitively reachable from default",
  );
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

test("legacy binaries stay behind the explicit quarantine feature", () => {
  const cargoToml = readFileSync(join(repoRoot, "Cargo.toml"), "utf8");
  const catalog = JSON.parse(readFileSync(join(repoRoot, "docs/company-os/BINARY_CONSOLIDATION_CATALOG.json"), "utf8"));
  const legacyFiles = catalog.binaries
    .filter((entry) => entry.target === "legacy")
    .map((entry) => entry.file);

  assert.match(cargoToml, /legacy-binaries\s*=\s*\[/);
  for (const file of legacyFiles) {
    const escapedFile = file.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const section = cargoToml.match(
      new RegExp(`name = "[^\"]+"[\\s\\S]*?path = "(?:src/)?(?:bin/)?${escapedFile}"[\\s\\S]*?(?=\\n\\[\\[bin\\]\\]|$)`),
    )?.[0] ?? "";
    assert.match(section, /required-features = \["legacy-binaries"\]/, `${file} is not quarantined`);
  }
  assert.match(
    readFileSync(join(repoRoot, "docs/architecture/LEGACY_BINARY_REACHABILITY_MAP.md"), "utf8"),
    /explicit Cargo target/i,
  );
});
