import assert from "node:assert/strict";
import test from "node:test";

const { companyRows, selectCompany, stateForGrantResponse, stateForRow } = await import("../app/lib/cli-authorization-model.ts");

const projection = {
  companies: [
    { id: "AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA", slug: "member-co", display_name: "Member Co", role: "member" },
    { id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", slug: "owner-co", display_name: "Owner Co", role: "owner" },
  ],
  pending: [{ companyId: "cccccccc-cccc-4ccc-8ccc-cccccccccccc", displayName: "Pending Co", state: "pending" }],
};

test("rows carry eligibility from the membership projection", () => {
  const rows = companyRows(projection);
  assert.deepEqual(rows.map((row) => [row.slug || row.displayName, row.status]), [
    ["member-co", "role"],
    ["owner-co", "eligible"],
    ["Pending Co", "pending"],
  ]);
});

test("selection prefers an eligible requested company, then the first eligible row", () => {
  const rows = companyRows(projection);
  assert.equal(selectCompany(rows, "owner-co").selected?.slug, "owner-co");
  assert.equal(selectCompany(rows, "member-co").selected?.slug, "owner-co", "an ineligible request falls back to an eligible row");
  assert.equal(selectCompany(rows, null).selected?.slug, "owner-co");
});

test("an unlisted requested company is named as not authorized", () => {
  const rows = companyRows(projection);
  const choice = selectCompany(rows, "someone-else");
  assert.equal(choice.missing, "someone-else");
  assert.equal(stateForRow(choice.selected, rows, choice.missing), "S-DEVICE-NOT-AUTHORIZED");
});

test("members and viewers never reach the grant state", () => {
  const rows = companyRows({ companies: [{ id: "dddddddd-dddd-4ddd-8ddd-dddddddddddd", slug: "v", display_name: "V", role: "viewer" }] });
  const choice = selectCompany(rows, null);
  assert.equal(stateForRow(choice.selected, rows, choice.missing), "S-ROLE");
  assert.equal(stateForRow(null, [], null), "S-NO-COMPANIES");
});

test("only a host authorization with a receipt is success", () => {
  assert.equal(stateForGrantResponse(200, { state: "authorized", receipt_id: "r" }), "S-AUTHORIZED");
  assert.equal(stateForGrantResponse(200, { state: "authorized" }), "S-UNKNOWN");
  assert.equal(stateForGrantResponse(403, { state: "S-DENIED-ROLE", code: "not_owner_admin" }), "S-DENIED-ROLE");
  assert.equal(stateForGrantResponse(403, { state: "whatever" }), "S-DENIED");
  assert.equal(stateForGrantResponse(502, null), "S-FAILED");
});
