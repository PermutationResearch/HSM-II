import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(new URL("..", import.meta.url).pathname);
const slo = JSON.parse(readFileSync(resolve(root, "config/company-os-service-objectives.v1.json"), "utf8"));
const owners = readFileSync(resolve(root, "docs/company-os/OPERATIONAL_OWNERS.md"), "utf8");

test("every service objective is numeric, sourced, and carries no release authority", () => {
  assert.equal(slo.schema, "hsm.company_os.service_objectives.v1");
  assert.equal(slo.release_authority, "none");
  assert.ok(existsSync(resolve(root, slo.decision_record)), "decision record must exist");
  assert.ok(slo.objectives.length >= 8);
  const ids = new Set();
  for (const o of slo.objectives) {
    assert.ok(!ids.has(o.id), `duplicate objective ${o.id}`); ids.add(o.id);
    assert.ok(Number.isFinite(o.target), `${o.id} target must be a number`);
    assert.ok(o.sli && o.unit && o.source, `${o.id} needs sli, unit, and source`);
    assert.ok(o.id in slo.instrumentation_status || ["api_read_latency_p95", "api_read_latency_p99", "mutation_latency_p95", "mutation_error_rate", "database_rpo", "database_rto_read_only", "database_rto_write"].includes(o.id), `${o.id} needs an instrumentation status`);
  }
  for (const [id, target] of [["api_availability", 99.5], ["database_rpo", 5], ["database_rto_read_only", 60], ["database_rto_write", 90]]) {
    assert.equal(slo.objectives.find((o) => o.id === id)?.target, target, `${id} must match the PITR plan and adopted availability`);
  }
  assert.ok(slo.burn_policy.length >= 3 && slo.burn_policy.every((b) => Number.isFinite(b.burn_rate) && b.action));
});

test("operational owners are named humans and every unassigned backup is declared a Beta blocker", () => {
  const rows = owners.split("\n").filter((line) => /^\| (Release|Independent|On-call|Database|Security|Support|Documentation)/.test(line));
  assert.ok(rows.length >= 7, "owner table must list the seven roles");
  for (const row of rows) {
    const cells = row.split("|").map((c) => c.trim());
    const [, role, primary, backup, , blocker] = cells;
    assert.ok(primary && !/^(team|tbd|eng|product|sre)$/i.test(primary), `${role}: primary must be a named human or explicitly unassigned`);
    if (backup === "unassigned" || primary === "unassigned") {
      assert.match(blocker, /^yes/, `${role}: an unassigned owner must be declared a Beta blocker`);
    }
  }
});
