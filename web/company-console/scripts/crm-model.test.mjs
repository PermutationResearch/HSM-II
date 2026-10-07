import assert from "node:assert/strict";
import test from "node:test";

import {
  EMPTY_CRM_FILTERS,
  buildCrmAcceptWrite,
  buildCrmAccounts,
  buildCrmCaptureAccountPayload,
  buildCrmDismissWrite,
  buildCrmNewAccountPayload,
  crmSuggestionDefaults,
  crmSuggestions,
  findCrmAccountForCapture,
  countCrmStatuses,
  crmAccountsToCsv,
  crmActivityTrend,
  filterCrmAccounts,
  findCrmDuplicates,
  formatCrmMoney,
  nextCrmDealPage,
  parseCrmCustomers,
  parseCrmDeals,
  parseCrmEntityActivity,
  parseCrmRequestActivity,
} from "../app/lib/crm-model.ts";

const NOW = Date.parse("2026-10-06T12:00:00Z");

const customersPayload = {
  customers: [
    { id: "c-acme", name: "Acme Corp", email: "ops@acme.test", organization: "Acme", segment: "enterprise", status: "active", external_ref: "crm-1", updated_at: "2026-10-01T00:00:00Z" },
    { id: "c-bolt", name: "Bolt Labs", email: null, organization: null, segment: "smb", status: "prospect", external_id: "crm-2" },
    { id: "c-cove", name: "Cove Café", email: "hi@cove.test", segment: "smb", status: "churned" },
    { id: "c-dune", name: "Dune Studio", status: "active" },
    { id: "", name: "missing id" },
    { id: "c-noname" },
  ],
};

const dealsPayload = {
  schema: "x",
  records: [
    { id: "d1", kind: "deal", title: "Acme renewal", status: "open", counterparty: "ACME corp", due_at: "2026-09-01T00:00:00Z", amount_cents: 1_200_000, currency: "usd", updated_at: "2026-09-20T00:00:00Z" },
    { id: "d2", kind: "deal", title: "Acme expansion", status: null, counterparty: "acme", amount_cents: 300_000, currency: "USD", updated_at: "2026-10-02T00:00:00Z" },
    { id: "d3", kind: "deal", title: "Acme pilot", status: "won", counterparty: "Acme Corp", amount_cents: 50_000, currency: "USD" },
    { id: "d4", kind: "deal", title: "Bolt intro", status: "lost", counterparty: "Bolt Labs" },
    { id: "d5", kind: "deal", title: "Gone", status: "open", counterparty: "Acme Corp", deleted_at: "2026-09-30T00:00:00Z" },
    { id: "d6", kind: "obligation", title: "Not a deal", counterparty: "Acme Corp" },
  ],
  next_after_id: "d6",
};

const invoices = { entity_kind: "invoices", rows: [
  { id: "i1", external_id: "INV-9", customer_external_id: "crm-1", status: "paid", updated_at: "2026-10-03T00:00:00Z" },
  { id: "i2", external_id: "INV-3", customer_external_id: "crm-1", status: "paid", updated_at: "2026-06-15T00:00:00Z" },
] };
const tickets = { entity_kind: "tickets", rows: [
  { id: "t1", customer_external_id: "crm-2", subject: "Login broken", status: "open", updated_at: "2026-05-01T00:00:00Z" },
] };
const requests = { customer_requests: [
  { request: { id: "r1", customer_id: "c-cove", title: "Refund", status: "new", created_at: "2026-02-01T00:00:00Z" }, customer: null },
] };

function accounts() {
  const activity = [
    ...parseCrmEntityActivity(invoices),
    ...parseCrmEntityActivity(tickets),
    ...parseCrmRequestActivity(requests),
  ];
  return buildCrmAccounts(parseCrmCustomers(customersPayload), parseCrmDeals(dealsPayload), activity, NOW);
}

function account(id) {
  const found = accounts().find((item) => item.customer.id === id);
  assert.ok(found, `account ${id} should exist`);
  return found;
}

test("customer rows without an id or name are dropped and external ids are collected", () => {
  const parsed = parseCrmCustomers(customersPayload);
  assert.deepEqual(parsed.map((c) => c.id), ["c-acme", "c-bolt", "c-cove", "c-dune"]);
  assert.deepEqual(parsed[0].externalIds, ["crm-1"]);
  assert.deepEqual(parsed[1].externalIds, ["crm-2"]);
  assert.equal(parseCrmCustomers(null).length, 0);
});

test("deal parsing skips tombstoned and non-deal records and exposes the next page cursor", () => {
  assert.deepEqual(parseCrmDeals(dealsPayload).map((d) => d.id), ["d1", "d2", "d3", "d4"]);
  assert.equal(nextCrmDealPage(dealsPayload), "d6");
  assert.equal(nextCrmDealPage({ records: [], next_after_id: null }), null);
});

test("deals join by normalized counterparty against name or organization", () => {
  const acme = account("c-acme");
  assert.deepEqual(acme.deals.map((d) => d.id).sort(), ["d1", "d2", "d3"]);
  assert.deepEqual(acme.pipeline, { open: 2, overdue: 1, won: 1, lost: 0, openValueCents: { USD: 1_500_000 } });
});

test("orders, invoices, and tickets join by customer external id; requests by customer id", () => {
  assert.deepEqual(account("c-acme").activity.map((a) => a.id), ["invoice:i1", "invoice:i2"]);
  assert.deepEqual(account("c-bolt").activity.map((a) => a.id), ["ticket:t1"]);
  assert.deepEqual(account("c-cove").activity.map((a) => a.id), ["request:r1"]);
  assert.equal(account("c-dune").activity.length, 0);
});

test("health is rule-based and always explains itself", () => {
  const acme = account("c-acme");
  assert.equal(acme.health.level, "at_risk");
  assert.deepEqual(acme.health.reasons, ["1 open deal past due"]);

  const cove = account("c-cove");
  assert.equal(cove.health.level, "at_risk");
  assert.deepEqual(cove.health.reasons, ["Marked churned"]);

  const bolt = account("c-bolt");
  assert.equal(bolt.health.level, "quiet");
  assert.match(bolt.health.reasons[0], /^No activity for \d+ days$/);

  const dune = account("c-dune");
  assert.equal(dune.health.level, "new");

  const engaged = buildCrmAccounts(
    parseCrmCustomers({ customers: [{ id: "e", name: "Echo", status: "active", external_ref: "x" }] }),
    [],
    parseCrmEntityActivity({ entity_kind: "orders", rows: [{ id: "o", customer_external_id: "x", updated_at: "2026-10-05T00:00:00Z" }] }),
    NOW,
  )[0];
  assert.deepEqual(engaged.health, { level: "engaged", reasons: ["Activity 1d ago"] });
});

test("activity trend buckets by UTC calendar month, oldest first, ignoring the future", () => {
  const items = [
    { id: "a", at: "2026-10-01T00:00:00Z" },
    { id: "b", at: "2026-10-05T23:00:00Z" },
    { id: "c", at: "2026-06-30T23:59:59Z" },
    { id: "d", at: "2026-04-30T23:59:59Z" },
    { id: "e", at: "2026-11-01T00:00:00Z" },
    { id: "f", at: "not a date" },
  ];
  assert.deepEqual(crmActivityTrend(items, NOW), [0, 1, 0, 0, 0, 2]);
  assert.deepEqual(account("c-acme").trend, [0, 1, 0, 0, 0, 1]);
});

test("filters combine status, segment, health, and accent-insensitive search", () => {
  const all = accounts();
  const names = (filters) => filterCrmAccounts(all, { ...EMPTY_CRM_FILTERS, ...filters }).map((a) => a.customer.name);
  assert.deepEqual(names({ status: "active" }), ["Acme Corp", "Dune Studio"]);
  assert.deepEqual(names({ segment: "smb" }), ["Bolt Labs", "Cove Café"]);
  assert.deepEqual(names({ health: "at_risk" }), ["Acme Corp", "Cove Café"]);
  assert.deepEqual(names({ query: "cafe" }), ["Cove Café"]);
  assert.deepEqual(names({ query: "ops@acme" }), ["Acme Corp"]);
  assert.deepEqual(countCrmStatuses(all), { all: 4, active: 2, prospect: 1, churned: 1, archived: 0 });
});

test("CSV export quotes per RFC 4180 and neutralizes formula injection", () => {
  const rows = buildCrmAccounts(
    parseCrmCustomers({ customers: [{ id: "x1", name: "=HYPERLINK(\"evil\")", organization: "A, \"B\"", status: "active" }] }),
    [],
    [],
    NOW,
  );
  const csv = crmAccountsToCsv(rows);
  const [header, line] = csv.trimEnd().split("\r\n");
  assert.equal(header.split(",")[0], "name");
  assert.ok(line.startsWith(`"'=HYPERLINK(""evil"")","A, ""B"""`), line);
  assert.ok(csv.endsWith("\r\n"));
});

test("money never sums across currencies", () => {
  assert.equal(formatCrmMoney({}), "—");
  assert.equal(formatCrmMoney({ USD: 150_000 }), "$1,500");
  assert.equal(formatCrmMoney({ USD: 100_00, EUR: 200_00 }), "$100 + €200");
});

test("new account payload validates before reaching the governed route", () => {
  const base = { name: "  Fern Ltd ", email: "", organization: "", segment: " smb ", status: "prospect" };
  assert.deepEqual(buildCrmNewAccountPayload(base), {
    ok: true,
    payload: { name: "Fern Ltd", status: "prospect", segment: "smb", properties: { created_from: "company-os-crm" } },
  });
  assert.match(buildCrmNewAccountPayload({ ...base, name: " " }).message, /required/);
  assert.match(buildCrmNewAccountPayload({ ...base, email: "nope" }).message, /Email/);
  assert.match(buildCrmNewAccountPayload({ ...base, status: "lead" }).message, /Status must be one of/);
});

test("duplicate detection matches on normalized name or exact email", () => {
  const all = accounts();
  const form = { name: "acme  CORP", email: "", organization: "", segment: "", status: "active" };
  assert.deepEqual(findCrmDuplicates(all, form).map((c) => c.id), ["c-acme"]);
  assert.deepEqual(findCrmDuplicates(all, { ...form, name: "New", email: "HI@cove.test" }).map((c) => c.id), ["c-cove"]);
  assert.deepEqual(findCrmDuplicates(all, { ...form, name: "", email: "" }), []);
});

// ── Email capture review ────────────────────────────────────────────────────

function captureRow(ref, stage, version, extra = {}) {
  return {
    id: `cap-${ref}`,
    kind: "deal",
    external_ref: ref,
    source_system: "email-capture",
    source_version: version,
    title: extra.title ?? "Le Rodier 9",
    status: "captured",
    counterparty: extra.title ?? "Le Rodier 9",
    amount_cents: extra.amount_cents ?? null,
    currency: "CAD",
    payload: {
      stage,
      stage_reason: "Management proposal sent",
      next_action: "Follow up on the proposal if there is no reply",
      units: 4,
      capture: {
        party_address: extra.address ?? "board@rodier.test",
        contact_name: "Pat Example",
        last_at: extra.last_at ?? "2026-09-28T03:53:52+00:00",
        last_direction: extra.last_direction ?? "outbound",
        events: [
          { message_id: "m1", at: "2026-09-13T19:44:55+00:00", direction: "inbound", event: "quote_request", reason: "Inbound request", subject: "Demande de soumission" },
          { message_id: "m2", at: "2026-09-14T20:45:19+00:00", direction: "outbound", event: "proposal_sent", reason: "Proposal", subject: "RE: Demande" },
        ],
      },
      evidence: [{ message_id: "m2", web_link: "https://mail.test/m2" }],
    },
  };
}

function reviewRow(ref, status, stage, version, ack) {
  return {
    id: `crm-${ref}`,
    kind: "deal",
    external_ref: ref,
    source_system: "crm",
    source_version: version,
    title: "Le Rodier 9",
    status,
    counterparty: "Le Rodier 9",
    payload: { stage, status, owner_note: "kept", acknowledged_capture_version: ack },
  };
}

const parse = (...rows) => parseCrmDeals({ records: rows });

test("an unreviewed capture is a new-deal suggestion with days waiting on our last email", () => {
  const [suggestion] = crmSuggestions(parse(captureRow("party:a", "proposal_sent", 10)), NOW);
  assert.equal(suggestion.kind, "new");
  assert.equal(suggestion.existing, null);
  assert.equal(suggestion.daysWaiting, 8);
  assert.equal(suggestion.capture.capture.latestEmailLink, "https://mail.test/m2");
});

test("new mail without a stage change does not re-suggest a reviewed deal; a stage advance does", () => {
  assert.equal(crmSuggestions(parse(captureRow("party:a", "proposal_sent", 20), reviewRow("party:a", "open", "proposal_sent", 1, 10)), NOW).length, 0);
  const [advance] = crmSuggestions(parse(captureRow("party:a", "contract_sent", 30), reviewRow("party:a", "open", "proposal_sent", 1, 10)), NOW);
  assert.equal(advance.kind, "stage_change");
  assert.equal(advance.existing?.stage, "proposal_sent");
});

test("dismissals stick until the prospect moves past the dismissed stage; won and lost never reopen", () => {
  assert.equal(crmSuggestions(parse(captureRow("party:a", "proposal_sent", 20), reviewRow("party:a", "dismissed", "proposal_sent", 1, 10)), NOW).length, 0);
  const [back] = crmSuggestions(parse(captureRow("party:a", "contract_returned", 40), reviewRow("party:a", "dismissed", "proposal_sent", 1, 10)), NOW);
  assert.equal(back.kind, "new");
  for (const closed of ["won", "lost"]) {
    assert.equal(crmSuggestions(parse(captureRow("party:a", "contract_returned", 40), reviewRow("party:a", closed, "contract_sent", 1, 10)), NOW).length, 0);
  }
});

test("every closed deal status stays closed; capture never re-suggests it", () => {
  for (const closed of ["done", "closed", "completed", "complete", "paid", "cancelled", "canceled", "resolved", "fulfilled", "void", "archived"]) {
    const deals = parse(captureRow("party:a", "contract_returned", 40), reviewRow("party:a", closed, "contract_sent", 1, 10));
    assert.equal(crmSuggestions(deals, NOW).length, 0, `a ${closed} deal must not be re-suggested`);
  }
});

test("dismissing a stage change keeps the accepted deal in the pipeline and is not suggested again", () => {
  const customers = parseCrmCustomers({ customers: [{ id: "c1", name: "Le Rodier 9", email: "board@rodier.test", status: "prospect" }] });
  const reviewed = reviewRow("party:a", "open", "lead", 2, 10);
  const [suggestion] = crmSuggestions(parse(captureRow("party:a", "proposal_sent", 20), reviewed), NOW);
  assert.equal(suggestion.kind, "stage_change");

  const write = buildCrmDismissWrite(suggestion);
  assert.equal(write.body.source_version, 3);
  assert.equal(write.body.payload.status, "open", "dismissing a stage change must not dismiss the deal");
  assert.equal(write.body.payload.stage, "lead");
  assert.equal(write.body.payload.owner_note, "kept");

  const saved = { ...reviewed, source_version: write.body.source_version, status: write.body.payload.status, payload: write.body.payload };
  const afterDismiss = parse(captureRow("party:a", "proposal_sent", 20), saved);
  assert.equal(buildCrmAccounts(customers, afterDismiss, [], NOW)[0].pipeline.open, 1, "the confirmed deal stays in the pipeline");
  assert.equal(crmSuggestions(afterDismiss, NOW).length, 0, "the declined stage is not suggested again");
  assert.equal(crmSuggestions(parse(captureRow("party:a", "proposal_sent", 25), saved), NOW).length, 0, "new mail at the declined stage stays quiet");

  const [later] = crmSuggestions(parse(captureRow("party:a", "contract_sent", 30), saved), NOW);
  assert.equal(later.kind, "stage_change", "a later, different stage is still suggested");
});

test("unreviewed captures and dismissals stay out of the pipeline; captured emails still show as activity", () => {
  const customers = parseCrmCustomers({ customers: [{ id: "c1", name: "Le Rodier 9", email: "board@rodier.test", status: "prospect" }] });
  const unreviewed = buildCrmAccounts(customers, parse(captureRow("party:a", "proposal_sent", 10, { amount_cents: 158_400 })), [], NOW)[0];
  assert.equal(unreviewed.pipeline.open, 0);
  assert.deepEqual(unreviewed.activity.map((a) => a.id), ["email:m2", "email:m1"]);

  const dismissed = buildCrmAccounts(customers, parse(reviewRow("party:a", "dismissed", "lead", 1, 10)), [], NOW)[0];
  assert.equal(dismissed.pipeline.open, 0);

  const accepted = buildCrmAccounts(customers, parse(reviewRow("party:a", "open", "proposal_sent", 1, 10)), [], NOW)[0];
  assert.equal(accepted.pipeline.open, 1);
});

test("accept writes a person-owned record that acknowledges the capture and keeps earlier fields", () => {
  const deals = parse(captureRow("party:a", "contract_sent", 30, { amount_cents: 158_400 }), reviewRow("party:a", "open", "proposal_sent", 4, 10));
  const [suggestion] = crmSuggestions(deals, NOW);
  const edits = { ...crmSuggestionDefaults(suggestion), nextAction: "Get the signature" };
  const write = buildCrmAcceptWrite(suggestion, edits, "Le Rodier 9");
  assert.equal(write.externalRef, "party:a");
  assert.equal(write.body.source_system, "crm");
  assert.equal(write.body.source_version, 5);
  assert.equal(write.body.payload.status, "open");
  assert.equal(write.body.payload.stage, "contract_sent");
  assert.equal(write.body.payload.acknowledged_capture_version, 30);
  assert.equal(write.body.payload.amount_cents, 158_400);
  assert.equal(write.body.payload.next_action, "Get the signature");
  assert.equal(write.body.payload.owner_note, "kept");

  const dismiss = buildCrmDismissWrite(crmSuggestions(parse(captureRow("party:b", "lead", 7)), NOW)[0]);
  assert.deepEqual(
    { v: dismiss.body.source_version, status: dismiss.body.payload.status, ack: dismiss.body.payload.acknowledged_capture_version },
    { v: 1, status: "dismissed", ack: 7 },
  );
});

test("accepting links to an existing account by email or name, otherwise proposes a prospect account", () => {
  const capture = parse(captureRow("party:a", "lead", 7))[0];
  const customers = parseCrmCustomers({
    customers: [
      { id: "byname", name: "LE RODIER 9", status: "active" },
      { id: "byemail", name: "Other", email: "Board@Rodier.test", status: "active" },
    ],
  });
  assert.equal(findCrmAccountForCapture(customers, capture)?.id, "byemail");
  assert.equal(findCrmAccountForCapture(customers.slice(0, 1), capture)?.id, "byname");
  assert.equal(findCrmAccountForCapture([], capture), null);
  assert.deepEqual(buildCrmCaptureAccountPayload(capture, "Le Rodier 9"), {
    ok: true,
    payload: {
      name: "Le Rodier 9",
      email: "board@rodier.test",
      status: "prospect",
      properties: { created_from: "email-capture", capture_ref: "party:a" },
    },
  });
});
