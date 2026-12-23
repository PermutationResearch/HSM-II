import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const catalog = JSON.parse(
  readFileSync(resolve(root, "config/dsh-company-os-adaptations.v1.json"), "utf8"),
);

test("DSH adaptation catalog is exhaustive, unique, pinned, and activation-safe", () => {
  assert.equal(catalog.schema, "hsm.company_os.dsh_adaptation_catalog.v1");
  assert.equal(catalog.source.commit, "b6d0400b93f967b7d9f41f0ad4f836eff6d1b4e9");
  assert.equal(catalog.source.parsed_count, 95);
  assert.equal(catalog.entries.length, 95);
  assert.equal(new Set(catalog.entries.map((entry) => entry.id)).size, 95);
  assert.equal(new Set(catalog.entries.map((entry) => entry.upstream_url)).size, 95);
  assert.equal(catalog.policy.catalog_import_is_not_activation, true);
  assert.equal(catalog.policy.canonical_execution_authority, "Company OS");
  assert.equal(catalog.policy.source_reuse_requires_license_clearance, true);
});

test("native, partial, candidate, and blocked rows retain truthful evidence", () => {
  assert.deepEqual(catalog.summary.by_status, {
    blocked: 7,
    native_equivalent: 48,
    partial_equivalent: 40,
  });
  for (const entry of catalog.entries) {
    assert.match(entry.id, /^dsh\/[a-z0-9-]+$/);
    assert.match(entry.upstream_url, /^https:\/\/github\.com\//);
    assert.ok(entry.description.length > 0);
    if (entry.status === "native_equivalent") assert.ok(entry.native_refs.length > 0, entry.name);
    if (entry.status === "blocked") assert.ok(entry.blocker?.length > 0, entry.name);
  }
  const calculator = catalog.entries.find((entry) => entry.name === "dsh-tool-calculator");
  assert.equal(calculator.status, "native_equivalent");
  assert.deepEqual(calculator.native_refs, ["calculator"]);
  const customTool = catalog.entries.find((entry) => entry.name === "dsh-custom-tool");
  assert.equal(customTool.status, "blocked");
  assert.match(customTool.blocker, /sandboxed extension runtime/);
});

test("all twenty former candidates resolve through a checked-in native port contract", () => {
  const ports = JSON.parse(
    readFileSync(resolve(root, "config/dsh-native-capability-ports.v1.json"), "utf8"),
  );
  assert.equal(ports.schema, "hsm.company_os.dsh_native_capability_ports.v1");
  assert.equal(ports.ports.length, 20);
  assert.equal(new Set(ports.ports.map((port) => port.adaptation_id)).size, 20);
  assert.equal(catalog.entries.filter((entry) => entry.status === "candidate").length, 0);
  for (const port of ports.ports) {
    const entry = catalog.entries.find((candidate) => candidate.id === port.adaptation_id);
    assert.ok(entry, port.adaptation_id);
    assert.ok(
      ["native_equivalent", "partial_equivalent"].includes(entry.status),
      port.adaptation_id,
    );
    assert.ok(entry.native_refs.includes(port.target_ref), port.adaptation_id);
    assert.equal(port.validation.contract_test, true, port.adaptation_id);
    assert.ok(port.implementation.length > 0, port.adaptation_id);
  }
});

test("Marketplace renders the canonical adaptation API with honest status language", () => {
  const component = readFileSync(
    resolve(root, "web/company-console/app/components/workspace/DshAdaptationCatalog.tsx"),
    "utf8",
  );
  const page = readFileSync(
    resolve(root, "web/company-console/app/workspace/marketplace/page.tsx"),
    "utf8",
  );
  assert.match(component, /\/api\/company\/dsh-adaptations/);
  assert.match(component, /\/api\/company\/dsh-native-ports/);
  assert.match(component, /DshNativePortSurface/);
  assert.match(component, /Catalog mapping is advisory/i);
  assert.match(component, /Native equivalent/);
  assert.match(component, /Port candidate/);
  assert.match(component, /Governance blocked/);
  assert.match(page, /<DshAdaptationCatalog apiBase=\{apiBase\} companyId=\{companyId\} \/>/);
});

test("live Company OS route owns the same checked-in contract", () => {
  const module = readFileSync(resolve(root, "src/company_os/dsh_adaptation_catalog.rs"), "utf8");
  const router = readFileSync(resolve(root, "src/company_os/http_api.rs"), "utf8");
  assert.match(
    module,
    /include_str!\("\.\.\/\.\.\/config\/dsh-company-os-adaptations\.v1\.json"\)/,
  );
  assert.match(module, /catalog_import_is_not_activation/);
  assert.match(module, /source_reuse_requires_license_clearance/);
  assert.match(module, /\/api\/company\/dsh-adaptations/);
  assert.match(module, /\/api\/company\/dsh-native-ports/);
  assert.match(router, /\.merge\(families::self_improvement_routes\(\)\)/);
  const families = readFileSync(resolve(root, "src/company_os/http_api/families.rs"), "utf8");
  const enabled = families.match(
    /#\[cfg\(feature = "self-improvement"\)\]\s+pub\(super\) fn self_improvement_routes\(\)[^{]*\{[^}]*\}/,
  );
  assert.ok(enabled, "missing feature-enabled self-improvement router");
  assert.match(enabled[0], /\.merge\(os::dsh_adaptation_catalog::router\(\)\)/);
});

test("company adoption stays unavailable until governed validation and promotion", () => {
  const module = readFileSync(resolve(root, "src/company_os/dsh_adaptation_catalog.rs"), "utf8");
  const migration = readFileSync(
    resolve(root, "migrations/20260813020000__governed_dsh_capability_adaptations.sql"),
    "utf8",
  );
  assert.match(module, /expected_version/);
  assert.match(module, /target_resolved/);
  assert.match(module, /validation_result\.0\["verdict"\] != "pass"/);
  assert.match(module, /verify_human_approval_tx/);
  assert.match(module, /record_governed_receipt_returning_id_tx/);
  assert.match(migration, /lifecycle <> 'available'/);
  assert.match(migration, /validation_result->>'verdict' = 'pass'/);
  assert.match(migration, /ENABLE ROW LEVEL SECURITY/);
  assert.match(migration, /append-only/);
});
