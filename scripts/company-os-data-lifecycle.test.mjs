import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

const root = new URL("..", import.meta.url).pathname;
const inventoryPath = join(root, "config", "company-os-data-lifecycle.v1.json");
const schemaPath = join(root, "schemas", "company_os_data_lifecycle.v1.json");
const documentationPath = join(root, "docs", "security", "company-os-data-lifecycle.md");
const inventory = JSON.parse(readFileSync(inventoryPath, "utf8"));
const schema = JSON.parse(readFileSync(schemaPath, "utf8"));

const requiredKinds = new Set(schema.$defs.store.properties.kind.enum);
const validStatuses = new Set(schema.$defs.status.enum);
const lifecycleDimensions = [
  "residency",
  "encryption_at_rest",
  "access",
  "retention",
  "export",
  "legal_hold",
  "deletion",
];

test("inventory covers every primary and derived store class", () => {
  assert.equal(inventory.schema, "hsm.company_os.data_lifecycle.v1");
  assert.equal(inventory.approval_status, "unapproved");
  assert.equal(inventory.release_authority, "none");

  const ids = new Set();
  const kinds = new Set();
  for (const store of inventory.stores) {
    assert.ok(!ids.has(store.id), `duplicate store id: ${store.id}`);
    ids.add(store.id);
    kinds.add(store.kind);

    assert.ok(store.data_classes.length > 0, `${store.id}: data classes are required`);
    assert.ok(store.purpose, `${store.id}: purpose is required`);
    assert.ok(store.authority, `${store.id}: authority is required`);
    assert.ok(store.tenancy_scope, `${store.id}: tenancy scope is required`);
    assert.ok(store.blockers.length > 0, `${store.id}: unresolved lifecycle blockers are required`);

    for (const dimension of lifecycleDimensions) {
      const value = store[dimension];
      assert.ok(value && value.status, `${store.id}: ${dimension}.status is required`);
      assert.ok(
        validStatuses.has(value.status),
        `${store.id}: ${dimension}.status is not recognized`,
      );
      assert.ok(value.evidence.length > 0, `${store.id}: ${dimension}.evidence is required`);
      for (const evidence of value.evidence) {
        assert.ok(existsSync(join(root, evidence)), `${store.id}: missing evidence file ${evidence}`);
      }
    }

    assert.ok(Array.isArray(store.access.readers), `${store.id}: readers must be listed`);
    assert.ok(Array.isArray(store.access.writers), `${store.id}: writers must be listed`);
    assert.ok("value" in store.retention, `${store.id}: retention.value is required`);
    assert.ok("basis" in store.retention, `${store.id}: retention.basis is required`);
    assert.ok("sla" in store.deletion, `${store.id}: deletion.sla is required`);
    assert.ok("propagation" in store.deletion, `${store.id}: deletion.propagation is required`);

    if (store.retention.status === "implemented") {
      assert.ok(store.retention.value, `${store.id}: implemented retention needs a value`);
      assert.ok(store.retention.basis, `${store.id}: implemented retention needs an approved basis`);
    }
    if (store.deletion.status === "implemented") {
      assert.ok(store.deletion.sla, `${store.id}: implemented deletion needs an SLA`);
      assert.ok(store.deletion.propagation, `${store.id}: implemented deletion needs propagation evidence`);
    }
  }

  assert.deepEqual([...kinds].sort(), [...requiredKinds].sort());
});

test("human review surface lists every machine-readable store", () => {
  const documentation = readFileSync(documentationPath, "utf8");
  for (const store of inventory.stores) {
    assert.ok(
      documentation.includes(`| \`${store.id}\` |`),
      `documentation is missing ${store.id}`,
    );
  }
  assert.match(documentation, /MUST NOT be used as shared-hosted GA release authority/);
});

test("the lifecycle contract is wired into dedicated CI", () => {
  const workflow = readFileSync(
    join(root, ".github", "workflows", "company-os-data-lifecycle.yml"),
    "utf8",
  );
  assert.match(workflow, /node --test scripts\/company-os-data-lifecycle\.test\.mjs/);
  assert.match(workflow, /config\/company-os-data-lifecycle\.v1\.json/);
  assert.match(workflow, /schemas\/company_os_data_lifecycle\.v1\.json/);
});
