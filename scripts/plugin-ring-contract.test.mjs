// Plugin-ring contract: the product families in config/company-os-plugin-ring.v1.json
// are the only thing that may sit between the core HTTP chain and a family
// module, and every gate in the tree names a family that exists.
//
// Why a static test and not a cargo test: axum routers do not expose their
// registered paths, and the core-only composition cannot be observed from
// inside a `full` test binary. What can be pinned is the composition text —
// which modules the unconditional chain merges, which the family functions
// merge, and which features the gates name. Run: node --test scripts/plugin-ring-contract.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

const repoRoot = new URL("..", import.meta.url).pathname;
const read = (relative) => readFileSync(join(repoRoot, relative), "utf8");

const ring = JSON.parse(read("config/company-os-plugin-ring.v1.json"));
const families = ring.families;
const featureNames = new Set(families.map((family) => family.feature));
const moduleToFamily = new Map();
for (const family of families) {
  for (const module of family.modules) {
    assert.equal(
      moduleToFamily.has(module),
      false,
      `module ${module} is listed under two families (${moduleToFamily.get(module)}, ${family.feature})`,
    );
    moduleToFamily.set(module, family.feature);
  }
}

// Features that legitimately gate code in the composition files without being
// product families: legacy, research and optional-integration toggles.
const nonFamilyFeatures = new Set([
  // Optional gRPC agent-substrate transport (prost/tonic); never part of `full`.
  "agent-substrate",
  "legacy-roodb",
  "legacy-binaries",
  "s3-object-storage",
  "otlp-telemetry",
  "wasm-tools",
  "wasi-plugins",
  "discord-gateway",
  "telegram-gateway",
  "email-imap",
  "tui-surfaces",
  "ollama-provider",
  "lbug",
  "python-ffi",
  "asupersync-runtime",
  "paperclip-experiments",
  "research-tools",
]);

function cargoFeatures() {
  const cargo = read("Cargo.toml");
  const block = cargo.match(/\n\[features\]\n([\s\S]*?)\n\[/);
  assert.ok(block, "Cargo.toml has no [features] block");
  const features = new Map();
  const declaration = /^([A-Za-z0-9_-]+)\s*=\s*\[([\s\S]*?)\]/gm;
  for (const match of block[1].matchAll(declaration)) {
    const edges = match[2]
      .split(/[\s,]+/)
      .map((edge) => edge.replace(/"/g, "").trim())
      .filter(Boolean);
    features.set(match[1], edges);
  }
  return features;
}

function routerBody(source, name) {
  const match = source.match(new RegExp(`fn ${name}\\(\\)[^{]*\\{([\\s\\S]*?)\\n\\}`));
  assert.ok(match, `fn ${name}() not found`);
  return match[1];
}

function mergedModules(body) {
  return [...body.matchAll(/\.merge\((?:super::|crate::company_os::|os::)?([A-Za-z0-9_]+)::[A-Za-z0-9_]+\(\)\)/g)].map(
    (match) => match[1],
  );
}

test("Cargo.toml: `full` is the default and lists exactly the ring families", () => {
  const features = cargoFeatures();
  assert.deepEqual(features.get("default"), [ring.aggregate_feature], "default must be exactly the aggregate feature");
  const full = features.get(ring.aggregate_feature);
  assert.ok(full, `aggregate feature ${ring.aggregate_feature} is not declared`);
  assert.deepEqual([...full].sort(), [...featureNames].sort(), "`full` and the ring map disagree");
  for (const feature of featureNames) {
    assert.ok(features.has(feature), `family feature ${feature} is not declared in Cargo.toml`);
    for (const edge of features.get(feature)) {
      assert.ok(
        !featureNames.has(edge),
        `family ${feature} depends on family ${edge}; families stay flat — cut the seam instead`,
      );
    }
  }
  for (const feature of nonFamilyFeatures) {
    assert.ok(!full.includes(feature), `${feature} is not a product family and must not be in full`);
  }
});

test("families.rs: one on/off pair per family, off bodies empty, on bodies inside the family", () => {
  const source = read("src/company_os/http_api/families.rs");
  for (const family of families) {
    const on = source.match(
      new RegExp(
        `#\\[cfg\\(feature = "${family.feature}"\\)\\]\\npub\\(super\\) fn ${family.router_fn}\\(\\)[^{]*\\{([\\s\\S]*?)\\n\\}`,
      ),
    );
    assert.ok(on, `${family.feature}: no #[cfg(feature)] ${family.router_fn}()`);
    const off = source.match(
      new RegExp(
        `#\\[cfg\\(not\\(feature = "${family.feature}"\\)\\)\\]\\npub\\(super\\) fn ${family.router_fn}\\(\\)[^{]*\\{([\\s\\S]*?)\\n\\}`,
      ),
    );
    assert.ok(off, `${family.feature}: no #[cfg(not(feature))] ${family.router_fn}()`);
    assert.equal(off[1].trim(), "Router::new()", `${family.feature}: the feature-off body must be an empty router`);
    const merged = mergedModules(on[1]);
    assert.ok(merged.length > 0, `${family.feature}: the feature-on body merges nothing`);
    for (const module of merged) {
      assert.equal(
        moduleToFamily.get(module),
        family.feature,
        `${family.feature} merges ${module}, which belongs to ${moduleToFamily.get(module) ?? "no family"}`,
      );
    }
  }
  const cfgFeatures = [...source.matchAll(/feature = "([A-Za-z0-9_-]+)"/g)].map((match) => match[1]);
  for (const feature of cfgFeatures) {
    assert.ok(featureNames.has(feature), `families.rs gates on unknown feature ${feature}`);
  }
});

test("http_api.rs: the core chain merges no family module and mounts every family", () => {
  const source = read("src/company_os/http_api.rs");
  const body = routerBody(source, "router");
  for (const module of mergedModules(body)) {
    assert.ok(
      !moduleToFamily.has(module),
      `core chain merges ${module} directly; it belongs to family ${moduleToFamily.get(module)}`,
    );
  }
  for (const family of families) {
    assert.match(
      body,
      new RegExp(`\\.merge\\(families::${family.router_fn}\\(\\)\\)`),
      `core chain does not mount families::${family.router_fn}()`,
    );
  }
});

test("company_os/mod.rs declares every family module", () => {
  const source = read("src/company_os/mod.rs");
  for (const module of moduleToFamily.keys()) {
    assert.match(
      source,
      new RegExp(`^\\s*(?:pub(?:\\(crate\\)|\\(super\\))? )?mod ${module};`, "m"),
      `family module ${module} is not declared in src/company_os/mod.rs`,
    );
  }
});

test("company_os/mod.rs feature-gates every module listed in module_gates", () => {
  const source = read("src/company_os/mod.rs");
  const gatedModules = new Set();
  for (const gate of ring.module_gates ?? []) {
    assert.equal(gatedModules.has(gate.module), false, `${gate.module} has duplicate module gates`);
    gatedModules.add(gate.module);
    assert.equal(
      moduleToFamily.get(gate.module),
      gate.feature,
      `${gate.module} must be listed under family ${gate.feature}`,
    );
    const declaration = new RegExp(
      `^#\\[cfg\\(feature = "${gate.feature}"\\)\\]\\n(?:pub\\(crate\\) )?mod ${gate.module};`,
      "m",
    );
    assert.match(source, declaration, `${gate.module} is not compile-gated by ${gate.feature}`);
  }
});

// Index one past the `}` that closes the `{` at `open`.
function closingBrace(source, open) {
  let depth = 0;
  for (let index = open; index < source.length; index += 1) {
    if (source[index] === "{") depth += 1;
    if (source[index] === "}" && (depth -= 1) === 0) return index + 1;
  }
  assert.fail(`unbalanced brace at offset ${open}`);
}

// Bodies of every `fn register_all_tools*`: the public entry point is a wrapper
// that delegates to the function that performs the `registry.register` calls.
function registrationBodies(source) {
  const bodies = [];
  for (const match of source.matchAll(/\bfn (register_all_tools\w*)\s*\(/g)) {
    const open = source.indexOf("{", match.index);
    bodies.push({ name: match[1], body: source.slice(open, closingBrace(source, open)) });
  }
  return bodies;
}

// Features whose `#[cfg(feature = ...)]` covers `offset`: a gated `{ ... }`
// block that contains it, or a gated statement that runs through it.
function gatesCovering(body, offset) {
  const gates = new Set();
  for (const match of body.matchAll(/#\[cfg\(feature = "([A-Za-z0-9_-]+)"\)\]\s*/g)) {
    const start = match.index + match[0].length;
    const end = body[start] === "{" ? closingBrace(body, start) : body.indexOf(";", start) + 1;
    if (start <= offset && offset < end) gates.add(match[1]);
  }
  return gates;
}

test("tool registrations and boot hooks gate on declared families", () => {
  const tools = read("src/tools/mod.rs");
  const bodies = registrationBodies(tools);
  assert.ok(
    bodies.some(({ body }) => body.includes("registry.register(")),
    "no register_all_tools* function performs registry.register calls",
  );
  for (const { name, body } of bodies) {
    for (const match of body.matchAll(/#\[cfg\(feature = "([A-Za-z0-9_-]+)"\)\]/g)) {
      assert.ok(
        featureNames.has(match[1]) || nonFamilyFeatures.has(match[1]),
        `${name} gates on unknown feature ${match[1]}`,
      );
    }
  }
  for (const family of families) {
    for (const tool of family.tools) {
      const registrations = bodies.flatMap(({ name, body }) =>
        [...body.matchAll(new RegExp(`\\b${tool}::new\\(\\)`, "g"))].map((match) => ({
          name,
          gates: gatesCovering(body, match.index),
        })),
      );
      assert.ok(
        registrations.length > 0,
        `${family.feature}: tool ${tool} is listed in the ring map but not registered`,
      );
      for (const { name, gates } of registrations) {
        assert.ok(
          gates.has(family.feature),
          `${family.feature}: ${name} registers ${tool} outside #[cfg(feature = "${family.feature}")]`,
        );
      }
    }
  }
  const console = read("src/bin/hsm_console.rs");
  for (const match of console.matchAll(/feature = "([A-Za-z0-9_-]+)"/g)) {
    assert.ok(
      featureNames.has(match[1]) || nonFamilyFeatures.has(match[1]),
      `hsm_console.rs gates on unknown feature ${match[1]}`,
    );
  }
});

test("the shipped image and the launcher build the full composition", () => {
  const dockerfile = read("infrastructure/docker/Dockerfile");
  assert.match(
    dockerfile,
    /cargo build --locked --release --bin hsm_console --features full,otlp-telemetry/,
    "the runtime image must name `full` explicitly",
  );
  const launcherBuilds = read("scripts/company-os-up.sh")
    .split("\n")
    .filter((line) => /\bcargo build\b/.test(line) && line.includes("--no-default-features"));
  assert.ok(launcherBuilds.length > 0, "the launcher's opt-out build lines were not found");
  for (const line of launcherBuilds) {
    assert.match(
      line,
      /--no-default-features --features full\b/,
      `the launcher must never hand an operator a core-only console: ${line.trim()}`,
    );
  }
});
