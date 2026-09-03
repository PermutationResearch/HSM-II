#!/usr/bin/env node
// Product-spine contract.
//
// The supported product is one line:
//
//   one authored company/agent surface -> one turn runtime
//     -> Postgres Company OS ledger -> console
//
// Everything else (hypergraph world model, Paperclip experiments, federation,
// evals, legacy binaries) is an optional internal or a plugin. This script
// makes that sentence mechanical against docs/company-os/PRODUCT_SPINE.json:
//
//   1. Every spine stage names entrypoints that exist, with the symbol present.
//   2. Every optional subsystem's root modules are declared in src/lib.rs, and a
//      subsystem declared `cargo-feature` is actually behind that feature.
//   3. Spine sources reference each optional subsystem no more than a recorded
//      baseline (a ratchet: counts may fall, never rise). A feature-gated
//      subsystem may only be referenced from files that carry the cfg gate.
//   4. Canonical binaries carry no `required-features` and reference no
//      optional subsystem at all (strict, no baseline).
//   5. The number of ungated `[[bin]]` targets outside the canonical set may
//      not exceed its baseline (legacy binaries become plugins, never the
//      reverse).
//
// Exit 0 with {"passed": true} on success, exit 1 with failures otherwise.
// Run from anywhere; HSM_PRODUCT_SPINE_ROOT overrides the repository root so
// the self-test can drive the real rules against a fixture tree.
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

export const SCHEMA = "company_os.product_spine.v1";
export const LEDGER_PATH = "docs/company-os/PRODUCT_SPINE.json";

function walkRustFiles(dir, out = []) {
  if (!existsSync(dir)) return out;
  const st = statSync(dir);
  if (st.isFile()) {
    if (dir.endsWith(".rs")) out.push(dir);
    return out;
  }
  for (const name of readdirSync(dir)) {
    if (name === "target" || name === "node_modules") continue;
    walkRustFiles(join(dir, name), out);
  }
  return out;
}

function isCommentLine(line) {
  const t = line.trimStart();
  return t.startsWith("//");
}

/** Parse `[[bin]]` tables from Cargo.toml: name -> { requiredFeatures, path }. */
export function parseCargoBins(cargoToml) {
  const bins = new Map();
  const blocks = cargoToml.split(/^\[\[bin\]\]\s*$/m).slice(1);
  for (const block of blocks) {
    const body = block.split(/^\[/m)[0];
    const name = body.match(/^name\s*=\s*"([^"]+)"/m)?.[1];
    if (!name) continue;
    const path = body.match(/^path\s*=\s*"([^"]+)"/m)?.[1] ?? null;
    const rf = body.match(/^required-features\s*=\s*\[([^\]]*)\]/m);
    const requiredFeatures = rf
      ? rf[1].split(",").map((s) => s.trim().replace(/^"|"$/g, "")).filter(Boolean)
      : [];
    bins.set(name, { path, requiredFeatures });
  }
  return bins;
}

/** Parse `[features]` names from Cargo.toml. */
export function parseCargoFeatures(cargoToml) {
  const section = cargoToml.split(/^\[features\]\s*$/m)[1];
  if (!section) return new Set();
  const body = section.split(/^\[/m)[0];
  const names = new Set();
  for (const line of body.split("\n")) {
    const m = line.match(/^([A-Za-z0-9_-]+)\s*=/);
    if (m) names.add(m[1]);
  }
  return names;
}

/**
 * Module declarations in a lib.rs: name -> { cfg: string|null }.
 * `cfg` is the text of the `#[cfg(...)]` attribute(s) directly above the
 * declaration (doc comments and blank lines are skipped), or null.
 */
export function parseModuleGates(libRs) {
  const lines = libRs.split("\n");
  const mods = new Map();
  for (let i = 0; i < lines.length; i += 1) {
    const m = lines[i].match(/^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*;/);
    if (!m) continue;
    const cfgs = [];
    for (let j = i - 1; j >= 0; j -= 1) {
      const t = lines[j].trim();
      if (t === "" || t.startsWith("//") || t.startsWith("#![")) {
        if (t.startsWith("#![")) break;
        continue;
      }
      if (t.startsWith("#[cfg(")) {
        cfgs.push(t);
        continue;
      }
      if (t.startsWith("#[")) continue;
      break;
    }
    mods.set(m[1], { cfg: cfgs.length ? cfgs.join(" ") : null });
  }
  return mods;
}

/**
 * A file "carries" a feature gate when the cfg marker appears in the file
 * itself, or when the module that owns the file is declared behind that cfg
 * by its parent (`dir/mod.rs`, `dir.rs`, or `src/lib.rs` for a top-level
 * module). Whole-module gating is the normal shape for a plugin seam.
 */
export function fileCarriesGate(root, relFile, marker) {
  const full = join(root, relFile);
  if (readFileSync(full, "utf8").includes(marker)) return true;
  let dir = dirname(relFile);
  let moduleName = relFile.slice(dir.length + 1).replace(/\.rs$/, "");
  if (moduleName === "mod") {
    moduleName = dir.slice(dirname(dir).length + 1);
    dir = dirname(dir);
  }
  const parents = [join(dir, "mod.rs"), `${dir}.rs`];
  if (dir === "src") parents.push("src/lib.rs");
  for (const parent of parents) {
    const parentFull = join(root, parent);
    if (!existsSync(parentFull) || parentFull === full) continue;
    const decl = parseModuleGates(readFileSync(parentFull, "utf8")).get(moduleName);
    if (decl?.cfg?.includes(marker)) return true;
  }
  return false;
}

function referencePattern(modules) {
  const alt = modules.map((m) => m.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|");
  return new RegExp(`\\b(?:crate|hyper_stigmergy)::(?:${alt})\\b`);
}

/** Count non-comment lines in `files` that reference any of `modules`. */
export function countReferences(root, files, modules) {
  const pattern = referencePattern(modules);
  const perFile = new Map();
  for (const file of files) {
    const text = readFileSync(file, "utf8");
    let n = 0;
    for (const line of text.split("\n")) {
      if (isCommentLine(line)) continue;
      if (pattern.test(line)) n += 1;
    }
    if (n > 0) perFile.set(relative(root, file), n);
  }
  return perFile;
}

export function runContract(root) {
  const failures = [];
  const warnings = [];
  const ledgerFile = join(root, LEDGER_PATH);
  if (!existsSync(ledgerFile)) {
    return { schema: SCHEMA, passed: false, failures: [`ledger missing: ${LEDGER_PATH}`], warnings };
  }
  const ledger = JSON.parse(readFileSync(ledgerFile, "utf8"));
  if (ledger.schema !== SCHEMA) failures.push(`unexpected ledger schema: ${ledger.schema}`);

  // 1. Stage entrypoints.
  const stages = Array.isArray(ledger.stages) ? ledger.stages : [];
  if (stages.length < 4) failures.push(`spine must name at least four stages, found ${stages.length}`);
  for (const stage of stages) {
    const entrypoints = Array.isArray(stage.entrypoints) ? stage.entrypoints : [];
    if (entrypoints.length === 0) failures.push(`stage ${stage.id} has no entrypoints`);
    for (const ep of entrypoints) {
      const full = join(root, ep.path);
      if (!existsSync(full)) {
        failures.push(`stage ${stage.id}: entrypoint missing: ${ep.path}`);
        continue;
      }
      if (ep.symbol) {
        if (statSync(full).isDirectory()) {
          failures.push(`stage ${stage.id}: ${ep.path} is a directory but declares symbol ${ep.symbol}`);
        } else if (!readFileSync(full, "utf8").includes(ep.symbol)) {
          failures.push(`stage ${stage.id}: symbol not found in ${ep.path}: ${ep.symbol}`);
        }
      }
    }
  }

  const cargoPath = join(root, "Cargo.toml");
  const libPath = join(root, "src/lib.rs");
  const cargoToml = existsSync(cargoPath) ? readFileSync(cargoPath, "utf8") : "";
  const libRs = existsSync(libPath) ? readFileSync(libPath, "utf8") : "";
  if (!cargoToml) failures.push("Cargo.toml missing");
  if (!libRs) failures.push("src/lib.rs missing");
  const features = parseCargoFeatures(cargoToml);
  const moduleGates = parseModuleGates(libRs);
  const bins = parseCargoBins(cargoToml);

  const spineSources = Array.isArray(ledger.spine_sources) ? ledger.spine_sources : [];
  if (spineSources.length === 0) failures.push("spine_sources is empty; reference ratchet is vacuous");
  const spineFiles = spineSources.flatMap((rel) => walkRustFiles(join(root, rel)));

  const canonicalBinaries = Array.isArray(ledger.canonical_binaries) ? ledger.canonical_binaries : [];
  if (canonicalBinaries.length === 0) failures.push("canonical_binaries is empty");

  // 2 + 3. Optional subsystems.
  const subsystems = Array.isArray(ledger.optional_subsystems) ? ledger.optional_subsystems : [];
  if (subsystems.length === 0) failures.push("optional_subsystems is empty; the contract is vacuous");
  const allOptionalModules = [];
  const report = [];
  for (const sub of subsystems) {
    const modules = Array.isArray(sub.modules) ? sub.modules : [];
    if (modules.length === 0) failures.push(`subsystem ${sub.id} lists no modules`);
    allOptionalModules.push(...modules);
    const gate = sub.gate ?? {};
    for (const mod of modules) {
      const decl = moduleGates.get(mod);
      if (!decl) {
        failures.push(`subsystem ${sub.id}: module ${mod} is not declared in src/lib.rs`);
        continue;
      }
      if (gate.kind === "cargo-feature") {
        if (!gate.feature) failures.push(`subsystem ${sub.id}: cargo-feature gate names no feature`);
        else if (!features.has(gate.feature)) {
          failures.push(`subsystem ${sub.id}: feature ${gate.feature} is not declared in Cargo.toml [features]`);
        } else if (!decl.cfg || !decl.cfg.includes(`feature = "${gate.feature}"`)) {
          failures.push(
            `subsystem ${sub.id}: module ${mod} is declared as a ${gate.feature} plugin but src/lib.rs does not gate it with #[cfg(feature = "${gate.feature}")]`,
          );
        }
      } else if (gate.kind !== "unconditional") {
        failures.push(`subsystem ${sub.id}: unknown gate kind ${gate.kind}`);
      }
    }
    const perFile = countReferences(root, spineFiles, modules);
    const total = [...perFile.values()].reduce((a, b) => a + b, 0);
    const baseline = Number.isInteger(sub.spine_reference_baseline) ? sub.spine_reference_baseline : null;
    if (baseline === null) {
      failures.push(`subsystem ${sub.id}: spine_reference_baseline must be an integer`);
    } else if (total > baseline) {
      failures.push(
        `subsystem ${sub.id}: spine references rose to ${total} (baseline ${baseline}); files: ${[...perFile.entries()].map(([f, n]) => `${f}=${n}`).join(", ")}`,
      );
    } else if (total < baseline) {
      warnings.push(`subsystem ${sub.id}: spine references fell to ${total}; lower spine_reference_baseline from ${baseline}`);
    }
    if (gate.kind === "cargo-feature" && gate.feature) {
      const marker = `feature = "${gate.feature}"`;
      for (const file of perFile.keys()) {
        if (!fileCarriesGate(root, file, marker)) {
          failures.push(
            `subsystem ${sub.id}: ${file} references the ${gate.feature} plugin without carrying #[cfg(feature = "${gate.feature}")]`,
          );
        }
      }
    }
    report.push({
      id: sub.id,
      gate,
      spine_references: total,
      spine_reference_baseline: baseline,
      files: Object.fromEntries(perFile),
    });
  }

  // 4. Canonical binaries.
  for (const name of canonicalBinaries) {
    const bin = bins.get(name);
    if (!bin) {
      failures.push(`canonical binary ${name} is not a [[bin]] target in Cargo.toml`);
      continue;
    }
    if (bin.requiredFeatures.length) {
      failures.push(`canonical binary ${name} must not carry required-features (${bin.requiredFeatures.join(", ")})`);
    }
    const file = bin.path ? join(root, bin.path) : join(root, "src/bin", `${name}.rs`);
    if (!existsSync(file)) {
      failures.push(`canonical binary ${name}: source missing: ${relative(root, file)}`);
      continue;
    }
    if (allOptionalModules.length) {
      const refs = countReferences(root, [file], allOptionalModules);
      for (const [f, n] of refs) {
        failures.push(`canonical binary ${name} references an optional subsystem (${n} line(s) in ${f}); the canonical path must not compose plugins`);
      }
    }
  }

  // 5. Legacy binary ratchet.
  const canonicalSet = new Set(canonicalBinaries);
  const ungated = [...bins.entries()]
    .filter(([name, bin]) => !canonicalSet.has(name) && bin.requiredFeatures.length === 0)
    .map(([name]) => name)
    .sort();
  const binBaseline = Number.isInteger(ledger.legacy_binaries?.ungated_baseline)
    ? ledger.legacy_binaries.ungated_baseline
    : null;
  if (binBaseline === null) {
    failures.push("legacy_binaries.ungated_baseline must be an integer");
  } else if (ungated.length > binBaseline) {
    failures.push(`ungated non-canonical binaries rose to ${ungated.length} (baseline ${binBaseline}): ${ungated.join(", ")}`);
  } else if (ungated.length < binBaseline) {
    warnings.push(`ungated non-canonical binaries fell to ${ungated.length}; lower legacy_binaries.ungated_baseline from ${binBaseline}`);
  }

  return {
    schema: SCHEMA,
    passed: failures.length === 0,
    statement: ledger.statement ?? null,
    stages: stages.map((s) => ({ id: s.id, entrypoints: (s.entrypoints ?? []).length })),
    subsystems: report,
    canonical_binaries: canonicalBinaries,
    legacy_binaries: { ungated: ungated.length, ungated_baseline: binBaseline, names: ungated },
    warnings,
    failures,
  };
}

const invokedDirectly =
  process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1];
if (invokedDirectly) {
  const root =
    process.env.HSM_PRODUCT_SPINE_ROOT ?? join(dirname(fileURLToPath(import.meta.url)), "..");
  const result = runContract(root);
  console.log(JSON.stringify(result, null, 2));
  process.exit(result.passed ? 0 : 1);
}
