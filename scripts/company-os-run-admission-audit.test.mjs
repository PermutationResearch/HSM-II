import assert from "node:assert/strict";
import test from "node:test";
import { auditRunAdmissions, validateRunAdmissionAudit } from "./company-os-run-admission-audit.mjs";

test("every agent_runs creation seam is classified and production admissions carry composition evidence", () => {
  const rows = auditRunAdmissions();
  const report = validateRunAdmissionAudit(rows);
  assert.ok(report.production_admissions.length >= 5);
  assert.ok(report.fixtures.length > 0);
  assert.ok(report.backfills.length > 0);
  assert.ok(report.probes.length > 0);
});
