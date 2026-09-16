#!/usr/bin/env node

import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { resolve, sep } from "node:path";
import test from "node:test";

const root = process.cwd();
const inventoryPath = resolve(root, "config/company-os-approval-projection-inventory.v1.json");
const maturityPath = resolve(root, "config/company-os-maturity-gates.v1.json");
const inventory = JSON.parse(readFileSync(inventoryPath, "utf8"));
const maturity = JSON.parse(readFileSync(maturityPath, "utf8"));
const baseline = JSON.parse(readFileSync(resolve(root, inventory.baselinePath), "utf8"));

const allowedKeys = [
  "id",
  "status",
  "authority",
  "projections",
  "nativeDestinations",
  "tests",
  "blockers",
];
const referenceFields = ["authority", "projections", "nativeDestinations", "tests"];

function assertRepositoryPath(path, label) {
  assert.equal(typeof path, "string", `${label} must be a string`);
  assert.ok(path.length > 0, `${label} must not be empty`);
  assert.ok(!path.startsWith("/"), `${label} must be repository-relative`);
  const absolute = resolve(root, path);
  assert.ok(
    absolute === root || absolute.startsWith(`${root}${sep}`),
    `${label} must remain inside the repository`,
  );
  assert.ok(existsSync(absolute), `${label} does not exist: ${path}`);
}

test("approval/projection inventory is an exact, honest release-baseline ledger", () => {
  assert.equal(inventory.schema, "hsm.company_os.approval_projection_inventory.v1");
  assert.equal(inventory.version, 1);
  assert.ok(Number.isFinite(Date.parse(`${inventory.asOf}T00:00:00Z`)), "asOf must be an ISO date");
  assertRepositoryPath(inventory.baselinePath, "baselinePath");

  const requiredIds = maturity.release_baseline.required_ids;
  const inventoryIds = inventory.capabilities.map((item) => item.id);
  assert.deepEqual(inventoryIds, requiredIds, "inventory must cover the canonical baseline in order");
  assert.equal(new Set(inventoryIds).size, inventoryIds.length, "capability ids must be unique");

  const baselineById = new Map(baseline.capabilities.map((item) => [item.id, item]));
  for (const item of inventory.capabilities) {
    assert.deepEqual(Object.keys(item), allowedKeys, `${item.id} fields must be canonical and ordered`);
    assert.ok(["missing", "partial", "complete"].includes(item.status), `${item.id} status is invalid`);
    assert.ok(baselineById.has(item.id), `${item.id} is absent from the release baseline`);
    for (const field of referenceFields) {
      assert.ok(Array.isArray(item[field]), `${item.id}.${field} must be an array`);
      assert.equal(new Set(item[field]).size, item[field].length, `${item.id}.${field} must be unique`);
      item[field].forEach((path, index) => assertRepositoryPath(path, `${item.id}.${field}[${index}]`));
    }
    assert.ok(Array.isArray(item.blockers), `${item.id}.blockers must be an array`);
    assert.equal(new Set(item.blockers).size, item.blockers.length, `${item.id}.blockers must be unique`);
    assert.ok(
      item.blockers.every((blocker) => typeof blocker === "string" && blocker.trim().length > 0),
      `${item.id}.blockers must be nonempty strings`,
    );

    if (item.status === "complete") {
      for (const field of referenceFields) {
        assert.ok(item[field].length > 0, `${item.id} cannot be complete without ${field}`);
      }
      assert.deepEqual(item.blockers, [], `${item.id} cannot be complete with blockers`);
      assert.equal(
        baselineById.get(item.id).status,
        "release-supported",
        `${item.id} cannot be complete while the release baseline still says must-prove`,
      );
    } else {
      assert.ok(item.blockers.length > 0, `${item.id} must explain why it is not complete`);
    }
  }
});

test("approval/projection gate cites the inventory as binding source material", () => {
  const gate = maturity.gates.find((candidate) => candidate.id === "approval_projection_coverage");
  assert.ok(gate, "approval_projection_coverage gate is missing");
  assert.ok(
    gate.source_paths.includes("config/company-os-approval-projection-inventory.v1.json"),
    "approval/projection gate must cite the capability ledger",
  );
});
