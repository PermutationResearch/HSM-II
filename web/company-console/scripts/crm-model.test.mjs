import assert from "node:assert/strict";
import test from "node:test";

import {
  EMPTY_CRM_FILTERS,
  buildCrmAcceptWrite,
  buildCrmAccounts,
  buildCrmCaptureAccountPayload,
  buildCrmDismissWrite,
  buildCrmNewAccountPayload,
  crmCaptureLookupQueries,
  crmDealLoadNotice,
  crmSuggestionDefaults,
  crmSuggestions,
  crmUnverifiedCaptureCount,
  findCrmAccountForCapture,
  loadAllCrmDeals,
  resolveCrmCaptureAccount,
  countCrmStatuses,
  crmAccountsToCsv,
  crmActivityTrend,
  crmAccountOwner,
  crmAccountStage,
  crmActivityBreakdown,
  crmDealRows,
  crmLastInteraction,
  crmOpenStageCounts,
  crmOwners,
  crmPipelineTotals,
  crmStageProgress,
  crmWeeklyActivity,
  filterCrmAccounts,
  sortCrmAccounts,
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

test("accepting below the captured stage is not re-suggested for the same capture", () => {
  const reviewed = reviewRow("party:a", "open", "lead", 2, 10);
  const [suggestion] = crmSuggestions(parse(captureRow("party:a", "proposal_sent", 20), reviewed), NOW);
  assert.equal(suggestion.kind, "stage_change");

  const edits = { ...crmSuggestionDefaults(suggestion), stage: "in_discussion" };
  const write = buildCrmAcceptWrite(suggestion, edits, "Le Rodier 9");
  assert.equal(write.body.payload.acknowledged_capture_version, 20);
  const saved = { ...reviewed, source_version: write.body.source_version, status: write.body.payload.status, payload: write.body.payload };

  assert.equal(
    crmSuggestions(parse(captureRow("party:a", "proposal_sent", 20), saved), NOW).length,
    0,
    "the capture the reviewer already answered must not come back",
  );
  const [later] = crmSuggestions(parse(captureRow("party:a", "contract_sent", 30), saved), NOW);
  assert.equal(later?.kind, "stage_change", "a newer capture that advances the stage is still suggested");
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

// ── Complete review state, and no duplicate accounts under caps ─────────────

function pagedServer(rows, pageSize) {
  const calls = [];
  const fetchPage = async (after) => {
    calls.push(after);
    const start = after ? rows.findIndex((row) => row.id === after) + 1 : 0;
    const page = rows.slice(start, start + pageSize);
    const more = start + pageSize < rows.length;
    return { records: page, next_after_id: more ? page[page.length - 1].id : null };
  };
  return { fetchPage, calls };
}

test("deal loading pages until the server is exhausted, far past five pages, so every review record is seen", async () => {
  const rows = Array.from({ length: 25 }, (_, index) => ({ id: `r${String(index).padStart(3, "0")}`, kind: "deal", external_ref: `ref-${index}`, source_system: "crm", status: "dismissed" }));
  const server = pagedServer(rows, 2);
  const load = await loadAllCrmDeals(server.fetchPage);
  assert.equal(load.truncated, false);
  assert.equal(load.deals.length, 25);
  assert.equal(server.calls.length, 13, "13 pages of 2 exceed the old 5-page cap");
});

test("deal loading says so when the page bound or a repeated cursor stops it early", async () => {
  const rows = Array.from({ length: 10 }, (_, index) => ({ id: `r${index}`, kind: "deal", external_ref: `ref-${index}`, source_system: "crm" }));
  const bounded = await loadAllCrmDeals(pagedServer(rows, 2).fetchPage, 3);
  assert.deepEqual({ truncated: bounded.truncated, count: bounded.deals.length }, { truncated: true, count: 6 });
  const stuck = await loadAllCrmDeals(async () => ({ records: [rows[0]], next_after_id: "same" }), 50);
  assert.equal(stuck.truncated, true, "a cursor that never advances must not loop or claim completeness");
  assert.equal(stuck.deals.length, 2);
});

test("a truncated load withholds captures it could not check instead of calling them new", () => {
  const deals = parse(captureRow("party:a", "proposal_sent", 10), captureRow("party:b", "lead", 5), reviewRow("party:b", "dismissed", "lead", 1, 5));
  assert.equal(crmSuggestions(deals, NOW).length, 1, "a complete load suggests the unreviewed capture");
  assert.equal(crmSuggestions(deals, NOW, { reviewComplete: false }).length, 0, "a truncated load cannot say party:a is new");
  assert.equal(crmUnverifiedCaptureCount(deals, true), 0);
  assert.equal(crmUnverifiedCaptureCount(deals, false), 1, "only party:a lacks a visible review record");
  const advance = parse(captureRow("party:b", "contract_sent", 30), reviewRow("party:b", "open", "proposal_sent", 1, 10));
  assert.equal(crmSuggestions(advance, NOW, { reviewComplete: false })[0]?.kind, "stage_change", "a seen review record is still trusted");
});

test("the notice appears only for a truncated load and names the withheld prospects", () => {
  assert.equal(crmDealLoadNotice({ deals: [], truncated: false }, 0), null);
  const notice = crmDealLoadNotice({ deals: new Array(3000).fill(null), truncated: true }, 2);
  assert.match(notice, /first 3000 deal records/);
  assert.match(notice, /2 captured prospects are not shown/);
  assert.match(crmDealLoadNotice({ deals: [], truncated: true }, 0), /may already have been accepted or dismissed/);
});

test("capture lookup searches by address, name, and longest name word, deduplicated", () => {
  const capture = parse(captureRow("party:a", "lead", 7))[0];
  assert.deepEqual(crmCaptureLookupQueries(capture), ["board@rodier.test", "le rodier 9", "rodier"]);
  const punctuated = parse({ ...captureRow("party:z", "lead", 1), counterparty: "Acme, Corp.", payload: { stage: "lead" } })[0];
  assert.deepEqual(crmCaptureLookupQueries(punctuated), ["acme, corp.", "acme"]);
});

test("accepting under an edited account name finds that existing account instead of creating a duplicate", () => {
  const capture = parse(captureRow("party:m", "lead", 3, { title: "Marie Tremblay" }))[0];
  const existing = { id: "jardins", name: "SDC Les Jardins", status: "active" };
  const queries = crmCaptureLookupQueries(capture, "SDC Les Jardins");
  assert.ok(queries.includes("sdc les jardins"), `the edited name must be searched: ${queries.join(", ")}`);
  const results = queries.map((q) => parseCrmCustomers({ customers: q === "sdc les jardins" ? [existing] : [] }));
  const lookup = resolveCrmCaptureAccount(capture, results, 5, "SDC Les Jardins");
  assert.equal(lookup.status, "found");
  assert.equal(lookup.account?.id, "jardins");
});

test("capture account lookup finds a match from any search and refuses to call a saturated search 'none'", () => {
  const capture = parse(captureRow("party:a", "lead", 7))[0];
  const other = (id) => ({ id, name: `Other ${id}`, status: "active" });
  const match = { id: "byname", name: "Le Rodier 9", status: "active" };
  const rows = (...list) => parseCrmCustomers({ customers: list });
  const filler = rows(...Array.from({ length: 5 }, (_, i) => other(`f${i}`)));

  assert.equal(resolveCrmCaptureAccount(capture, [rows(match)], 5).account?.id, "byname");
  assert.deepEqual(resolveCrmCaptureAccount(capture, [rows(other("x"))], 5), { status: "none" });
  const saturated = resolveCrmCaptureAccount(capture, [filler], 5);
  assert.equal(saturated.status, "unverified", "5 rows at limit 5 may be hiding the match; creating would duplicate it");
  assert.match(saturated.message, /Nothing was created/);
  assert.equal(resolveCrmCaptureAccount(capture, [filler, rows(match)], 5).status, "found", "a match in any search still wins");
});

// ── Table view ───────────────────────────────────────────────────────────────

const tableDeals = {
  records: [
    { id: "t1", kind: "deal", title: "Acme renewal", counterparty: "Acme Corp", owner: "Rosa", amount_cents: 900_000, currency: "CAD", updated_at: "2026-09-01T00:00:00Z", payload: { stage: "proposal_sent" } },
    { id: "t2", kind: "deal", title: "Acme add-on", counterparty: "Acme Corp", owner: "Marc", amount_cents: 100_000, currency: "CAD", updated_at: "2026-10-01T00:00:00Z", payload: { stage: "lead" } },
    { id: "t3", kind: "deal", title: "Acme old", status: "won", counterparty: "Acme Corp", owner: "Old Owner", updated_at: "2026-10-05T00:00:00Z", payload: { stage: "contract_returned" } },
    { id: "t4", kind: "deal", title: "Bolt pilot", counterparty: "Bolt Labs", amount_cents: 2_000_000, currency: "CAD", updated_at: "2026-08-01T00:00:00Z" },
    { id: "t5", kind: "deal", title: "Stray", counterparty: "Nobody Inc", owner: "Rosa", updated_at: "2026-10-04T00:00:00Z", payload: { stage: "contract_sent" } },
  ],
};

function tableAccounts() {
  return buildCrmAccounts(parseCrmCustomers(customersPayload), parseCrmDeals(tableDeals), parseCrmEntityActivity(invoices), NOW);
}

function tableAccount(id) {
  const found = tableAccounts().find((item) => item.customer.id === id);
  assert.ok(found, `account ${id} should exist`);
  return found;
}

test("account owner comes from the newest open deal; stage is the furthest open stage", () => {
  const acme = tableAccount("c-acme");
  assert.equal(crmAccountOwner(acme), "Marc", "newest open deal wins over the newer won deal");
  assert.equal(crmAccountStage(acme), "proposal_sent", "won deals do not count toward stage");
  assert.deepEqual(crmStageProgress("proposal_sent"), { step: 3, of: 5 });
  assert.equal(crmAccountStage(tableAccount("c-bolt")), null, "a deal without a stage gives no stage");
  assert.equal(crmStageProgress(null), null);
  assert.equal(crmAccountOwner(tableAccount("c-dune")), null);
  assert.deepEqual(crmOwners(tableAccounts()), ["Marc"]);
});

test("weekly sparkline buckets 7-day windows ending now, oldest first, ignoring the future", () => {
  const items = [
    { at: "2026-10-06T11:00:00Z" },
    { at: "2026-09-30T13:00:00Z" },
    { at: "2026-09-29T11:00:00Z" },
    { at: "2026-10-07T00:00:00Z" },
    { at: null },
  ];
  assert.deepEqual(crmWeeklyActivity(items, NOW, 3), [0, 1, 2]);
});

test("last interaction is the newest linked record or deal update, labelled by kind", () => {
  assert.deepEqual(crmLastInteraction(tableAccount("c-acme")), { at: "2026-10-05T00:00:00Z", label: "Deal update" });
  assert.deepEqual(crmLastInteraction(account("c-cove")), { at: "2026-02-01T00:00:00Z", label: "Request" });
  assert.equal(crmLastInteraction(tableAccount("c-dune")), null);
});

test("sorting orders numbers descending and names ascending, with name as the tie-break", () => {
  const all = tableAccounts();
  const order = (sort) => sortCrmAccounts(all, sort).map((a) => a.customer.name);
  assert.deepEqual(order("pipeline"), ["Bolt Labs", "Acme Corp", "Cove Café", "Dune Studio"]);
  assert.deepEqual(order("stage"), ["Acme Corp", "Bolt Labs", "Cove Café", "Dune Studio"]);
  assert.deepEqual(order("name"), ["Acme Corp", "Bolt Labs", "Cove Café", "Dune Studio"]);
  assert.deepEqual(order("last_activity").slice(0, 2), ["Acme Corp", "Bolt Labs"]);
});

test("owner, stage, and activity-window filters narrow the table", () => {
  const all = tableAccounts();
  const names = (filters) => filterCrmAccounts(all, { ...EMPTY_CRM_FILTERS, ...filters }, NOW).map((a) => a.customer.name);
  assert.deepEqual(names({ owner: "Marc" }), ["Acme Corp"]);
  assert.deepEqual(names({ stage: "lead" }), ["Acme Corp"]);
  assert.deepEqual(names({ stage: "contract_returned" }), [], "closed deals never match a stage filter");
  assert.deepEqual(names({ activityDays: 7 }), ["Acme Corp"]);
  assert.deepEqual(names({ activityDays: 90 }), ["Acme Corp", "Bolt Labs"]);
});

test("activity breakdown counts linked records by kind inside the window", () => {
  const acme = tableAccount("c-acme");
  assert.deepEqual(crmActivityBreakdown(acme.activity, NOW, 30), { total: 1, byKind: { order: 0, invoice: 1, ticket: 0, request: 0, email: 0 } });
  assert.equal(crmActivityBreakdown(acme.activity, NOW, 365).total, 2);
});

test("stage counts and pipeline totals cover open deals only, per currency", () => {
  const acme = tableAccount("c-acme");
  const counts = crmOpenStageCounts(acme.deals);
  assert.equal(counts.byStage.lead, 1);
  assert.equal(counts.byStage.proposal_sent, 1);
  assert.equal(counts.byStage.contract_returned, 0);
  assert.equal(counts.unstaged, 0);
  assert.deepEqual(crmPipelineTotals(tableAccounts()), { open: 3, openValueCents: { CAD: 3_000_000 } });
});

test("deal rows list confirmed deals with their account, open and furthest stage first", () => {
  const rows = crmDealRows(parseCrmDeals(tableDeals), tableAccounts());
  assert.deepEqual(rows.map((row) => row.deal.id), ["t5", "t1", "t2", "t4", "t3"]);
  assert.equal(rows.find((row) => row.deal.id === "t5").accountName, null, "unmatched deals still list, without an account");
  assert.equal(rows.find((row) => row.deal.id === "t1").accountId, "c-acme");
});
