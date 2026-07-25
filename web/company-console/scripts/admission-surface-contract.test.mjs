import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("admission surface projects lease and coordination evidence read-only", () => {
  const page = read("app/workspace/mission-control/page.tsx");
  const queries = read("app/lib/hsm-queries.ts");
  const types = read("app/lib/hsm-api-types.ts");
  const rust = read("../../src/company_os/admission_control.rs");

  // The parallel-safety section exists with stable browser anchors.
  assert.match(page, /data-testid="admission-parallel-safety"/);
  assert.match(page, /data-testid="admission-lease-evidence"/);
  assert.match(page, /data-testid="admission-coordination-evidence"/);

  // Evidence is framed as advisory: it never grants authority.
  assert.match(page, /Chat and presence never grant authority/);

  // Queries consume exactly the two projection endpoints, and nothing on this
  // surface mutates them (plain useQuery fetches; no POST body).
  assert.match(queries, /admission-control\/lease-conflicts/);
  assert.match(queries, /admission-control\/coordination-evidence/);
  for (const hook of ["useAdmissionLeaseConflicts", "useAdmissionCoordinationEvidence"]) {
    const start = queries.indexOf(`export function ${hook}`);
    assert.ok(start >= 0, `${hook} must exist`);
    const body = queries.slice(start, queries.indexOf("export function", start + 1));
    assert.match(body, /useQuery/, `${hook} is a read-only query`);
    assert.doesNotMatch(body, /useMutation|method:\s*["']POST["']/, `${hook} must not mutate`);
  }

  // Console types and the Rust source agree on the schema identifiers.
  for (const schema of [
    "company_os.admission_lease_conflicts.v1",
    "company_os.admission_coordination.v1",
  ]) {
    assert.match(types, new RegExp(schema.replaceAll(".", "\\.")), `types missing ${schema}`);
    assert.match(rust, new RegExp(schema.replaceAll(".", "\\.")), `rust missing ${schema}`);
  }

  // The Rust coordination projection is metadata-only: it must not select
  // message bodies, and truncation stays explicit on both projections.
  const coordination = rust.slice(
    rust.indexOf("async fn coordination_channel_rows"),
    rust.indexOf("pub fn router"),
  );
  assert.ok(coordination.length > 0, "coordination projection must exist");
  assert.doesNotMatch(coordination, /m\.body|attachment_refs/, "projection must not read message content");
  assert.match(rust, /"truncated": active\.len\(\) as i64 == MAX_LEASE_ROWS/);
  assert.match(coordination, /"truncated": channels\.len\(\) as i64 == MAX_COORDINATION_ROWS/);

  // The selector-decision evidence section exists with stable browser anchors.
  assert.match(page, /data-testid="admission-selector-evidence"/);
  assert.match(page, /data-testid="admission-selection-evidence"/);
  assert.match(page, /data-testid="admission-claims-evidence"/);
  assert.match(page, /data-testid="admission-memory-evidence"/);

  // Queries consume the three selector projection endpoints read-only.
  assert.match(queries, /admission-control\/selection-decisions/);
  assert.match(queries, /admission-control\/claims/);
  assert.match(queries, /admission-control\/memory-evidence/);
  for (const hook of [
    "useAdmissionSelectionDecisions",
    "useAdmissionClaims",
    "useAdmissionMemoryEvidence",
  ]) {
    const start = queries.indexOf(`export function ${hook}`);
    assert.ok(start >= 0, `${hook} must exist`);
    const body = queries.slice(start, queries.indexOf("export function", start + 1));
    assert.match(body, /useQuery/, `${hook} is a read-only query`);
    assert.doesNotMatch(body, /useMutation|method:\s*["']POST["']/, `${hook} must not mutate`);
  }

  // Console types and the Rust source agree on the three new schema identifiers.
  for (const schema of [
    "company_os.admission_selection.v1",
    "company_os.admission_claims.v1",
    "company_os.admission_memory_evidence.v1",
  ]) {
    assert.match(types, new RegExp(schema.replaceAll(".", "\\.")), `types missing ${schema}`);
    assert.match(rust, new RegExp(schema.replaceAll(".", "\\.")), `rust missing ${schema}`);
  }
});
