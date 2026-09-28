import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

import {
  COMPANY_OS_EDGE,
  GROUPS,
  OPERATING_LAYER_CAPABILITIES,
  ROWS,
  SNAPSHOT,
  STATUS,
  SYSTEMS,
} from "../web_interface/company-os-harness-atlas.js";

test("atlas keeps the supplied 11-harness baseline plus Company OS", () => {
  assert.equal(SYSTEMS.length, 12);
  assert.equal(SYSTEMS[0].id, "hsm");
  assert.equal(SYSTEMS[0].featured, true);
  assert.equal(ROWS.length, 32);
  assert.equal(SNAPSHOT.external, "2026-09-19");
});

test("every capability has a complete baseline and inspectable HSM-II evidence", () => {
  const ids = new Set();
  for (const row of ROWS) {
    assert.equal(ids.has(row.id), false, `duplicate row id: ${row.id}`);
    ids.add(row.id);
    assert.equal(row.other.length, 11, `${row.id} must cover every external harness`);
    assert.ok(row.evidence.note.length >= 40, `${row.id} needs a substantive evidence note`);
    assert.ok(row.evidence.paths.length > 0, `${row.id} needs at least one evidence path`);
    for (const path of row.evidence.paths) {
      assert.equal(existsSync(path), true, `${row.id} evidence path does not exist: ${path}`);
    }
    assert.ok(STATUS[row.hsm.split(":")[0]], `${row.id} has an invalid HSM-II status`);
    for (const rating of row.other) {
      assert.ok(STATUS[rating.split(":")[0]], `${row.id} has an invalid external status`);
    }
  }
});

test("HSM-II summary remains honest and group totals match", () => {
  const counts = ROWS.reduce((result, row) => {
    const status = row.hsm.split(":")[0];
    result[status] = (result[status] ?? 0) + 1;
    return result;
  }, {});

  assert.deepEqual(counts, { builtin: 32 });
  assert.equal(GROUPS.reduce((total, group) => total + group.rows.length, 0), ROWS.length);
  assert.equal(ROWS.find((row) => row.id === "stream-rules")?.hsm, "builtin");
  assert.equal(ROWS.find((row) => row.id === "python")?.hsm, "builtin");
  assert.equal(ROWS.find((row) => row.id === "repo-map")?.hsm, "builtin");
  assert.equal(ROWS.find((row) => row.id === "non-terminal-oss")?.hsm, "builtin");
  assert.equal(ROWS.find((row) => row.id === "model-edit-format")?.hsm, "builtin");
  assert.match(
    readFileSync("web_interface/company-os-harness-atlas.html", "utf8"),
    /HSM-II gaps <span>00<\/span>/,
  );
});

test("Company OS edge list is derived from the strongest native coverage gaps", () => {
  assert.equal(COMPANY_OS_EDGE.length, 7);
  assert.deepEqual(
    COMPANY_OS_EDGE.map((item) => item.id),
    ["snapshot-anchor", "dap", "python", "repo-map", "batch-child", "child-output", "stream-rules"],
  );
  for (const item of COMPANY_OS_EDGE) {
    assert.equal(item.companyOsStatus, "builtin");
    assert.equal(item.peerNativeCount, 1);
    assert.equal(item.peerNonNativeCount, 10);
    assert.equal(item.nativePeers.length, 1);
  }
  assert.match(
    readFileSync("web_interface/company-os-harness-atlas.html", "utf8"),
    /data-company-edge-list/,
  );
});

test("operating-layer list adds evidence-backed capabilities outside the harness matrix", () => {
  assert.deepEqual(
    OPERATING_LAYER_CAPABILITIES.map((item) => item.id),
    [
      "tenant-truth",
      "task-ledger",
      "dri-circuit-breakers",
      "budget-control",
      "cross-ledger-provenance",
      "institutional-memory",
      "enterprise-context",
      "workflow-economics",
    ],
  );
  assert.equal(
    OPERATING_LAYER_CAPABILITIES.some((item) => COMPANY_OS_EDGE.some((edge) => edge.id === item.id)),
    false,
  );
  for (const item of OPERATING_LAYER_CAPABILITIES) {
    assert.ok(item.note.length >= 60, `${item.id} needs a substantive operating-layer note`);
    assert.ok(item.evidence.length >= 2, `${item.id} needs multiple evidence receipts`);
    for (const path of item.evidence) {
      assert.equal(existsSync(path), true, `${item.id} evidence path does not exist: ${path}`);
    }
  }
  assert.match(
    readFileSync("web_interface/company-os-harness-atlas.html", "utf8"),
    /data-operating-layer-list/,
  );
});
