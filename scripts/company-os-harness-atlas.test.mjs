import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

import {
  ADDITIONAL_CAPABILITIES,
  ADDITIONAL_GROUPS,
  CAPABILITY_STATUS,
  COMPANY_OS_EDGE,
  GAP_SEVERITY,
  GROUPS,
  KNOWN_GAPS,
  NOT_CLAIMED,
  OPERATING_LAYER_CAPABILITIES,
  ROWS,
  SNAPSHOT,
  STATUS,
  SYSTEMS,
} from "../web_interface/company-os-harness-atlas.js";

const HTML = readFileSync("web_interface/company-os-harness-atlas.html", "utf8");

function isTracked(path) {
  try {
    execFileSync("git", ["ls-files", "--error-unmatch", path], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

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

test("HSM-II summary matches the 2026-09-30 wiring audit and group totals match", () => {
  const counts = ROWS.reduce((result, row) => {
    const status = row.hsm.split(":")[0];
    result[status] = (result[status] ?? 0) + 1;
    return result;
  }, {});

  assert.deepEqual(counts, { builtin: 17, partial: 15 });
  assert.equal(GROUPS.reduce((total, group) => total + group.rows.length, 0), ROWS.length);
  // Each of these was marked native before the audit found it unwired, gated,
  // or lane-limited. Promoting one back needs new wiring evidence, not an edit.
  const auditedPartial = {
    "multi-provider": "partial",
    "ast-semantic": "partial",
    dap: "partial",
    python: "partial",
    javascript: "partial:gated",
    "code-mode": "partial:gated",
    "repo-map": "partial:gated",
    "child-output": "partial",
    resume: "partial",
    branching: "partial",
    "live-steering": "partial",
    "stream-rules": "partial",
    sdk: "partial",
    "non-terminal-oss": "partial",
  };
  for (const [id, mark] of Object.entries(auditedPartial)) {
    assert.equal(ROWS.find((row) => row.id === id)?.hsm, mark, `${id} must stay ${mark} until wired end to end`);
  }
  for (const row of ROWS.filter((candidate) => candidate.hsm.startsWith("partial"))) {
    assert.match(row.evidence.note, /(Partial|Gated):/, `${row.id} note must say what is missing`);
  }
  assert.equal(ROWS.find((row) => row.id === "model-edit-format")?.hsm, "builtin");
  // The 2026-09-30 re-verification found these native claims rest on code the
  // production AgentChat path does not reach.
  for (const id of ["resume", "branching", "live-steering", "permissions"]) {
    assert.equal(ROWS.find((row) => row.id === id)?.hsm, "partial", `${id} must stay partial until its gap closes`);
  }
  assert.match(HTML, /HSM-II gaps <span data-gap-count>15<\/span>/);
  assert.match(HTML, /<strong data-native-stat>17<\/strong>/);
  assert.match(HTML, /<b data-partial-stat>15<\/b>/);
});

test("Company OS edge list is derived from the strongest native coverage gaps", () => {
  assert.equal(COMPANY_OS_EDGE.length, 2);
  assert.deepEqual(COMPANY_OS_EDGE.map((item) => item.id), ["snapshot-anchor", "batch-child"]);
  for (const item of COMPANY_OS_EDGE) {
    assert.equal(item.companyOsStatus, "builtin");
    assert.equal(item.peerNativeCount, 1);
    assert.equal(item.peerNonNativeCount, 10);
    assert.equal(item.nativePeers.length, 1);
  }
  assert.match(HTML, /data-company-edge-list/);
  assert.match(HTML, /<strong data-company-edge-count>02<\/strong>/);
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
    assert.ok(CAPABILITY_STATUS[item.status], `${item.id} has an invalid status`);
    assert.ok(item.note.length >= 60, `${item.id} needs a substantive operating-layer note`);
    assert.ok(item.evidence.length >= 2, `${item.id} needs multiple evidence receipts`);
    for (const path of item.evidence) {
      assert.equal(existsSync(path), true, `${item.id} evidence path does not exist: ${path}`);
    }
  }
  assert.equal(OPERATING_LAYER_CAPABILITIES.find((item) => item.id === "tenant-truth")?.status, "partial");
  assert.equal(OPERATING_LAYER_CAPABILITIES.find((item) => item.id === "enterprise-context")?.status, "partial");
  assert.match(HTML, /data-operating-layer-list/);
});

test("additional capabilities carry a status and evidence, and never double-count", () => {
  const taken = new Set([...ROWS.map((row) => row.id), ...OPERATING_LAYER_CAPABILITIES.map((item) => item.id)]);
  const ids = new Set();
  for (const item of ADDITIONAL_CAPABILITIES) {
    assert.equal(taken.has(item.id), false, `${item.id} repeats a matrix or operating-layer capability`);
    assert.equal(ids.has(item.id), false, `duplicate additional id: ${item.id}`);
    ids.add(item.id);
    assert.ok(CAPABILITY_STATUS[item.status], `${item.id} has an invalid status`);
    assert.ok(item.note.length >= 40, `${item.id} needs a substantive note`);
    assert.ok(item.evidence.length > 0, `${item.id} needs evidence`);
  }
  assert.equal(ADDITIONAL_GROUPS.reduce((total, group) => total + group.items.length, 0), ADDITIONAL_CAPABILITIES.length);
});

test("only tracked repository evidence can back a native, partial, or lab mark", () => {
  for (const item of [...ADDITIONAL_CAPABILITIES, ...OPERATING_LAYER_CAPABILITIES]) {
    if (item.source) {
      assert.equal(item.status, "preview", `${item.id} lives outside the repository and must be marked preview`);
      continue;
    }
    for (const path of item.evidence) {
      assert.equal(existsSync(path), true, `${item.id} evidence path does not exist: ${path}`);
      assert.equal(isTracked(path), true, `${item.id} evidence path is not tracked in git: ${path}`);
    }
  }
});

test("static fallback counts match the rendered data", () => {
  const counts = { native: 0, partial: 0, lab: 0, preview: 0 };
  for (const item of ADDITIONAL_CAPABILITIES) counts[item.status] += 1;
  assert.match(HTML, new RegExp(`<strong data-additional-count>${ADDITIONAL_CAPABILITIES.length}</strong>`));
  for (const [status, count] of Object.entries(counts)) {
    assert.match(HTML, new RegExp(`data-additional-stat="${status}">${count}</b>`), `${status} fallback count is stale`);
  }
  assert.ok(NOT_CLAIMED.length >= 5, "the not-claimed list keeps the page honest");
  assert.match(HTML, /data-not-claimed/);
});

test("known gaps are evidence-backed and match the static fallback counts", () => {
  assert.ok(KNOWN_GAPS.length > 0, "the atlas must publish its known gaps");
  const ids = new Set();
  for (const gap of KNOWN_GAPS) {
    assert.equal(ids.has(gap.id), false, `duplicate gap id: ${gap.id}`);
    ids.add(gap.id);
    assert.ok(GAP_SEVERITY[gap.severity], `${gap.id} has an invalid severity`);
    assert.ok(gap.note.length >= 60, `${gap.id} needs a substantive note`);
    assert.ok(gap.fix.length >= 20, `${gap.id} needs a concrete fix`);
    assert.ok(gap.evidence.length >= 2, `${gap.id} needs multiple evidence receipts`);
    for (const path of gap.evidence) {
      assert.equal(existsSync(path), true, `${gap.id} evidence path does not exist: ${path}`);
    }
  }
  const html = readFileSync("web_interface/company-os-harness-atlas.html", "utf8");
  const p0 = KNOWN_GAPS.filter((gap) => gap.severity === "P0").length;
  assert.match(html, new RegExp(`data-known-gaps-count>${String(KNOWN_GAPS.length).padStart(2, "0")}<`));
  assert.match(html, new RegExp(`data-known-gaps-p0>${String(p0).padStart(2, "0")}<`));
  assert.match(html, /data-known-gaps-list/);
});
