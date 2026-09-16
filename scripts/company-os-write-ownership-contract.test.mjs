import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(new URL("..", import.meta.url).pathname);
const CONFIG_PATH = resolve(ROOT, "config/company-os-canonical-write-ownership.v1.json");

function readConfig() {
  return JSON.parse(readFileSync(CONFIG_PATH, "utf8"));
}

function allMigrationText() {
  const migrationNames = readdirSync(resolve(ROOT, "migrations"))
    .filter((name) => name.endsWith(".sql"))
    .sort()
    .map((name) => resolve("migrations", name));
  return migrationNames.map((name) => readFileSync(resolve(ROOT, name), "utf8")).join("\n");
}

test("canonical write ownership map is explicit and source-grounded", () => {
  const config = readConfig();
  assert.equal(config.schema, "hsm.company_os.canonical_write_ownership.v1");
  assert.equal(config.scope, "canonical-turn-v1");
  assert.equal(config.unmapped_policy, "fail");
  assert.ok(config.objects.length >= 10);

  const migrationText = allMigrationText();
  const tables = new Set();
  for (const object of config.objects) {
    assert.match(object.table, /^[a-z][a-z0-9_]+$/);
    assert.ok(config.ownership_classes.includes(object.ownership));
    assert.ok(Array.isArray(object.rust_authority) && object.rust_authority.length > 0);
    assert.ok(Array.isArray(object.sql_authority) && object.sql_authority.length > 0);
    assert.equal(object.derived, false);
    assert.ok(!tables.has(object.table), `duplicate ownership row for ${object.table}`);
    tables.add(object.table);
    for (const path of [...object.rust_authority, ...object.sql_authority]) {
      assert.ok(existsSync(resolve(ROOT, path)), `${object.table} source exists: ${path}`);
    }
    assert.match(migrationText, new RegExp(`\\b${object.table}\\b`, "i"), `${object.table} appears in migrations`);
  }
});

test("split ownership is always described with a non-empty SQL mechanism boundary", () => {
  const config = readConfig();
  for (const object of config.objects.filter((entry) => entry.ownership === "split_with_explicit_boundary")) {
    assert.ok(object.sql_mechanisms.length > 0, `${object.table} needs SQL boundary mechanisms`);
    assert.ok(object.rust_authority.length > 0, `${object.table} needs Rust authority`);
  }
});
