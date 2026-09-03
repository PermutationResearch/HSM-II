// Self-proof for the product-spine contract.
//
// A gate that only ever passes cannot be told from a gate wired wrong. Each
// rule below is proved by building a fixture tree that MUST fail it and
// asserting the specific failure text, then the real contract is driven
// against the real repository and must pass.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { LEDGER_PATH, fileCarriesGate, parseCargoBins, parseModuleGates, runContract } from "./product-spine-contract.mjs";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");

function write(root, rel, text) {
  mkdirSync(dirname(join(root, rel)), { recursive: true });
  writeFileSync(join(root, rel), text);
}

const CARGO = `[package]
name = "fixture"

[features]
default = []
demo-plugin = []

[[bin]]
name = "spine_server"
path = "src/bin/spine_server.rs"

[[bin]]
name = "legacy_tool"
path = "src/bin/legacy_tool.rs"

[[bin]]
name = "gated_tool"
path = "src/bin/gated_tool.rs"
required-features = ["demo-plugin"]
`;

const LIB = `pub mod ledger;
/// A demo.
#[cfg(feature = "demo-plugin")]
pub mod demo;
pub mod research;
`;

function ledger(overrides = {}) {
  return {
    schema: "company_os.product_spine.v1",
    stages: [
      { id: "authored_surface", entrypoints: [{ path: "src/ledger.rs", symbol: "pub fn author" }] },
      { id: "turn_runtime", entrypoints: [{ path: "src/ledger.rs", symbol: "pub fn turn" }] },
      { id: "ledger", entrypoints: [{ path: "src/ledger.rs" }] },
      { id: "console", entrypoints: [{ path: "src/bin/spine_server.rs", symbol: "fn main" }] },
    ],
    canonical_binaries: ["spine_server"],
    spine_sources: ["src/ledger.rs", "src/bin/spine_server.rs"],
    optional_subsystems: [
      { id: "demo", modules: ["demo"], gate: { kind: "cargo-feature", feature: "demo-plugin" }, spine_reference_baseline: 1 },
      { id: "research", modules: ["research"], gate: { kind: "unconditional" }, spine_reference_baseline: 1 },
    ],
    legacy_binaries: { ungated_baseline: 1 },
    ...overrides,
  };
}

function fixture({ cargo = CARGO, lib = LIB, ledgerDoc = ledger(), files = {} } = {}) {
  const root = mkdtempSync(join(tmpdir(), "product-spine-"));
  write(root, "Cargo.toml", cargo);
  write(root, "src/lib.rs", lib);
  write(
    root,
    "src/ledger.rs",
    `pub fn author() {}\npub fn turn() {}\n// crate::research::ignored_in_comment\n#[cfg(feature = "demo-plugin")]\nuse crate::demo::Layer;\nuse crate::research::Graph;\n`,
  );
  write(root, "src/bin/spine_server.rs", "fn main() {}\n");
  write(root, "src/bin/legacy_tool.rs", "fn main() {}\n");
  write(root, "src/bin/gated_tool.rs", "fn main() {}\n");
  write(root, LEDGER_PATH, JSON.stringify(ledgerDoc));
  for (const [rel, text] of Object.entries(files)) write(root, rel, text);
  return root;
}

function withFixture(opts, fn) {
  const root = fixture(opts);
  try {
    return fn(root, runContract(root));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const hasFailure = (result, fragment) =>
  result.failures.some((f) => f.includes(fragment)) ||
  assert.fail(`expected a failure containing ${JSON.stringify(fragment)}, got:\n${result.failures.join("\n")}`);

test("parsers: bins with required-features and gated modules", () => {
  const bins = parseCargoBins(CARGO);
  assert.deepEqual(bins.get("gated_tool"), { path: "src/bin/gated_tool.rs", requiredFeatures: ["demo-plugin"] });
  assert.deepEqual(bins.get("spine_server").requiredFeatures, []);
  const mods = parseModuleGates(LIB);
  assert.equal(mods.get("demo").cfg, '#[cfg(feature = "demo-plugin")]');
  assert.equal(mods.get("ledger").cfg, null);
});

test("well-formed fixture passes with no warnings", () => {
  withFixture({}, (_root, result) => {
    assert.deepEqual(result.failures, []);
    assert.equal(result.passed, true);
    assert.equal(result.legacy_binaries.ungated, 1);
    assert.equal(result.subsystems.find((s) => s.id === "research").spine_references, 1, "comment lines are not references");
  });
});

test("missing entrypoint and missing symbol fail by stage", () => {
  const doc = ledger();
  doc.stages[0].entrypoints.push({ path: "src/nowhere.rs" });
  doc.stages[1].entrypoints[0].symbol = "pub fn absent";
  withFixture({ ledgerDoc: doc }, (_root, result) => {
    hasFailure(result, "stage authored_surface: entrypoint missing: src/nowhere.rs");
    hasFailure(result, "stage turn_runtime: symbol not found in src/ledger.rs: pub fn absent");
  });
});

test("a feature-declared plugin whose module is not cfg-gated fails", () => {
  withFixture({ lib: LIB.replace('#[cfg(feature = "demo-plugin")]\n', "") }, (_root, result) => {
    hasFailure(result, "module demo is declared as a demo-plugin plugin but src/lib.rs does not gate it");
  });
});

test("a plugin feature absent from Cargo [features] fails", () => {
  withFixture({ cargo: CARGO.replace("demo-plugin = []\n", "") }, (_root, result) => {
    hasFailure(result, "feature demo-plugin is not declared in Cargo.toml [features]");
  });
});

test("spine references above baseline fail; below baseline only warn", () => {
  const doc = ledger();
  doc.optional_subsystems[1].spine_reference_baseline = 0;
  withFixture({ ledgerDoc: doc }, (_root, result) => {
    hasFailure(result, "subsystem research: spine references rose to 1 (baseline 0)");
  });
  const relaxed = ledger();
  relaxed.optional_subsystems[1].spine_reference_baseline = 5;
  withFixture({ ledgerDoc: relaxed }, (_root, result) => {
    assert.equal(result.passed, true);
    assert.ok(result.warnings.some((w) => w.includes("subsystem research: spine references fell to 1")));
  });
});

test("a spine file referencing a plugin without its cfg gate fails", () => {
  const doc = ledger();
  doc.optional_subsystems[0].spine_reference_baseline = 2;
  withFixture(
    { ledgerDoc: doc, files: { "src/ledger.rs": "pub fn author() {}\npub fn turn() {}\nuse crate::demo::Layer;\n" } },
    (_root, result) => {
      hasFailure(result, "src/ledger.rs references the demo-plugin plugin without carrying #[cfg(feature = \"demo-plugin\")]");
    },
  );
});

test("a file gated only by its parent module declaration carries the gate", () => {
  const doc = ledger();
  doc.optional_subsystems[0].spine_reference_baseline = 2;
  doc.spine_sources.push("src/sync.rs");
  withFixture(
    {
      ledgerDoc: doc,
      lib: LIB + '#[cfg(feature = "demo-plugin")]\npub mod sync;\n',
      files: { "src/sync.rs": "use crate::demo::Layer;\npub fn sync(_l: Layer) {}\n" },
    },
    (root, result) => {
      assert.equal(fileCarriesGate(root, "src/sync.rs", 'feature = "demo-plugin"'), true);
      assert.deepEqual(result.failures, []);
    },
  );
});

test("a canonical binary that composes a plugin or carries required-features fails", () => {
  withFixture({ files: { "src/bin/spine_server.rs": "use fixture::demo::Layer;\nfn main() { let _ = crate::demo::Layer; }\n" } }, (_root, result) => {
    hasFailure(result, "canonical binary spine_server references an optional subsystem");
  });
  withFixture(
    { cargo: CARGO.replace('path = "src/bin/spine_server.rs"\n', 'path = "src/bin/spine_server.rs"\nrequired-features = ["demo-plugin"]\n') },
    (_root, result) => {
      hasFailure(result, "canonical binary spine_server must not carry required-features");
    },
  );
});

test("ungated legacy binaries above baseline fail", () => {
  withFixture({ cargo: CARGO.replace('required-features = ["demo-plugin"]\n', "") }, (_root, result) => {
    hasFailure(result, "ungated non-canonical binaries rose to 2 (baseline 1): gated_tool, legacy_tool");
  });
});

test("the real repository passes the contract", () => {
  const result = runContract(repoRoot);
  assert.deepEqual(result.failures, []);
  assert.equal(result.passed, true);
  const paperclip = result.subsystems.find((s) => s.id === "paperclip");
  assert.equal(paperclip.gate.feature, "paperclip-experiments");
  assert.deepEqual(result.canonical_binaries, ["hsm_console"]);
});
