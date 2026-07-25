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

test("admission overrides are a confirmed, receipt-backed mutating surface", () => {
  const page = read("app/workspace/mission-control/page.tsx");
  const queries = read("app/lib/hsm-queries.ts");
  const types = read("app/lib/hsm-api-types.ts");
  const rust = read("../../src/company_os/admission_control.rs");
  const countOf = (haystack, needle) => haystack.split(needle).length - 1;

  // Stable browser anchors: the controls, the confirm gate, the receipt, and
  // the ledger of overrides in force.
  assert.match(page, /data-testid="admission-override-controls"/);
  assert.match(page, /data-testid="admission-override-confirm"/);
  assert.match(page, /data-testid="admission-override-receipt"/);
  assert.match(page, /data-testid="admission-override-ledger"/);

  // A held candidate must have a home in the decision queue. Grouping uses
  // `grouped.get(state)?.push(...)`, so without a "held" bucket in STATE_ORDER
  // a candidate the operator withheld is SILENTLY DROPPED from the page.
  assert.match(page, /STATE_ORDER[\s\S]*?"held"/, "STATE_ORDER must include the held state");
  assert.match(page, /\bheld:\s*\{\s*title:/, "STATE_COPY must describe the held state");

  // Nothing is sent until the operator confirms the restated consequence: each
  // mutation fires from exactly one path, the confirm handler.
  assert.match(page, /const confirmPendingOverride/);
  assert.equal(countOf(page, "applyOverride.mutate"), 1, "hold/release fires from one confirmed path");
  assert.equal(countOf(page, "rollbackOverride.mutate"), 1, "rollback fires from one confirmed path");

  // The override read model stays a plain query.
  {
    const start = queries.indexOf("export function useAdmissionOverrides");
    assert.ok(start >= 0, "useAdmissionOverrides must exist");
    const body = queries.slice(start, queries.indexOf("export function", start + 1));
    assert.match(body, /useQuery/, "useAdmissionOverrides is read-only");
    assert.doesNotMatch(body, /useMutation|method:\s*["']POST["']/);
  }

  // Exactly two admission mutations, each POSTing to its own endpoint and
  // refreshing the read model a hold changes.
  for (const [hook, endpoint] of [
    ["useApplyAdmissionOverride", "admission-control/overrides"],
    ["useRollbackAdmissionOverride", "admission-control/overrides/rollback"],
  ]) {
    const start = queries.indexOf(`export function ${hook}`);
    assert.ok(start >= 0, `${hook} must exist`);
    const body = queries.slice(start, queries.indexOf("export function", start + 1));
    assert.match(body, /useMutation/, `${hook} mutates`);
    assert.match(body, /method:\s*"POST"/, `${hook} POSTs`);
    assert.match(body, new RegExp(endpoint.replaceAll("/", "\\/")), `${hook} targets ${endpoint}`);
    assert.match(body, /invalidateAdmission/, `${hook} must refresh the admission read model`);
    // The principal token belongs to the Console proxy, which attaches it from
    // the HttpOnly session cookie. Browser JavaScript must never hold or send
    // it, so no mutation may set that header itself.
    assert.doesNotMatch(body, /x-hsm-principal-token/i, `${hook} must not send a principal token`);
  }
  {
    const start = queries.indexOf("export function useApplyAdmissionOverride");
    const body = queries.slice(start, queries.indexOf("export function", start + 1));
    assert.doesNotMatch(body, /overrides\/rollback/, "the apply hook must not target the rollback route");
  }

  // Console types and the Rust source agree on the mutating surface's schemas.
  for (const schema of [
    "company_os.admission_overrides.v1",
    "company_os.admission_override_receipt.v1",
  ]) {
    assert.match(types, new RegExp(schema.replaceAll(".", "\\.")), `types missing ${schema}`);
    assert.match(rust, new RegExp(schema.replaceAll(".", "\\.")), `rust missing ${schema}`);
  }

  // The Rust side gates both mutations on owner/admin authority and mints a
  // receipt in the reserved authored_* namespace the public lane refuses.
  assert.match(rust, /async fn require_company_admin/);
  assert.match(rust, /authored_admission_override_applied/);
  assert.match(rust, /authored_admission_override_rolled_back/);
  for (const handler of ["async fn apply_override", "async fn rollback_override"]) {
    const start = rust.indexOf(handler);
    assert.ok(start >= 0, `${handler} must exist`);
    const body = rust.slice(start, rust.indexOf("\nasync fn ", start + 1));
    assert.match(body, /require_company_admin/, `${handler} must authenticate an owner/admin`);
    assert.match(body, /governance_events/, `${handler} must write a receipt`);
  }
});
