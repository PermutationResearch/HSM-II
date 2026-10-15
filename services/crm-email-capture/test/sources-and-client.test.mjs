import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import test from "node:test";

import { assertLoopbackApi, companyMatches, createCompanyOsClient, credentialProblem, parseEnvFile, syncCaptures } from "../src/company-os-client.mjs";
import { readMailOpsMessages } from "../src/mailops-source.mjs";

test("MailOps rows map to capture messages with direction from the folder or sender", () => {
  const dir = mkdtempSync(join(tmpdir(), "crm-capture-"));
  try {
    const dbPath = join(dir, "mailops.db");
    const db = new DatabaseSync(dbPath);
    db.exec(`CREATE TABLE messages (id TEXT PRIMARY KEY, stable_identity TEXT, conversation_id TEXT, received_at TEXT, sender TEXT,
      sender_name TEXT, subject TEXT, body_preview TEXT, recipients_json TEXT, has_attachments INTEGER, source_folder TEXT, web_link TEXT)`);
    const insert = db.prepare("INSERT INTO messages VALUES (?,?,?,?,?,?,?,?,?,?,?,?)");
    insert.run("m1", "<m1@x>", "c1", "2026-08-01T00:00:00+00:00", "lead@a.test", "Lead", "Old", "", "[\"info@me.test\"]", 0, "inbox", "w1");
    insert.run("m2", "<m2@x>", "c1", "2026-09-01T00:00:00+00:00", "lead@a.test", "Lead", "Demande", "p", "[\"info@me.test\"]", 0, "inbox", "w2");
    insert.run("m3", "<m3@x>", "c1", "2026-09-02T00:00:00+00:00", "info@me.test", "Me", "Re: Demande", "p", "[\"lead@a.test\"]", 1, "sentitems", "w3");
    db.close();

    const messages = readMailOpsMessages({ dbPath, ownAddresses: ["info@me.test"], since: "2026-08-15" });
    assert.deepEqual(messages.map((m) => [m.id, m.direction]), [["m2", "inbound"], ["m3", "outbound"]]);
    assert.deepEqual(messages[1].toAddresses, ["lead@a.test"]);
    assert.equal(messages[1].hasAttachments, true);
    assert.equal(messages[0].internetMessageId, "<m2@x>");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

function fakeCompanyOs(existing) {
  const calls = [];
  const fetchImpl = async (url, init) => {
    calls.push({
      url,
      method: init.method,
      body: init.body ? JSON.parse(init.body) : null,
      auth: init.headers.Authorization,
      principal: init.headers["x-hsm-principal-token"],
      company: init.headers["x-hsm-principal-company-id"],
    });
    if (init.method === "GET") {
      const after = new URL(url).searchParams.get("after_id");
      const page = after ? existing.slice(1) : existing.slice(0, 1);
      const next = after ? null : existing.length > 1 ? "page-2" : null;
      return new Response(JSON.stringify({ records: page, next_after_id: next }), { status: 200 });
    }
    if (url.includes("conflict")) return new Response(JSON.stringify({ code: "external_record_version_conflict" }), { status: 409 });
    return new Response(JSON.stringify({ status: "created" }), { status: 201 });
  };
  return { calls, fetchImpl };
}

test("sync writes only captures newer than Company OS, ignores crm-owned records, and reports conflicts", async () => {
  const { calls, fetchImpl } = fakeCompanyOs([
    { external_ref: "party:same@a.test", source_system: "email-capture", source_version: 500 },
    { external_ref: "party:new@b.test", source_system: "crm", source_version: 9_999 },
  ]);
  const client = createCompanyOsClient({ apiUrl: "http://127.0.0.1:3847/", apiBearer: "api-b", principalToken: "p-t0k", companyId: "co-1", fetchImpl });
  const records = [
    { externalRef: "party:same@a.test", sourceSystem: "email-capture", sourceVersion: 500, payload: { title: "Same" } },
    { externalRef: "party:new@b.test", sourceSystem: "email-capture", sourceVersion: 100, payload: { title: "New" } },
    { externalRef: "party:conflict@c.test", sourceSystem: "email-capture", sourceVersion: 7, payload: { title: "C" } },
  ];
  const results = await syncCaptures(client, records);
  assert.deepEqual(results.map((r) => r.outcome), ["skipped", "created", "conflict"]);

  const puts = calls.filter((c) => c.method === "PUT");
  assert.equal(puts.length, 2, "an equal version is not re-sent");
  assert.equal(puts[0].url, "http://127.0.0.1:3847/api/company/companies/co-1/external-records/deal/party%3Anew%40b.test");
  assert.deepEqual(puts[0].body, { source_system: "email-capture", source_version: 100, payload: { title: "New" } });
  assert.ok(
    calls.every((c) => c.auth === "Bearer api-b" && c.principal === "p-t0k" && c.company === "co-1"),
    "API bearer and principal token travel in separate headers",
  );
  assert.equal(calls.filter((c) => c.method === "GET").length, 2, "every page of deal records is read");
});

test("writes stay on loopback unless explicitly allowed", () => {
  assert.doesNotThrow(() => assertLoopbackApi("http://127.0.0.1:3847"));
  assert.doesNotThrow(() => assertLoopbackApi("http://localhost:3847"));
  assert.throws(() => assertLoopbackApi("https://company.example.com"), /non-loopback/);
});

test("the target company must match the expected name before any write", async () => {
  const fetchImpl = async () => new Response(JSON.stringify({ company: { id: "co-1", slug: "gestion-velora", display_name: "Gestion Velora" } }), { status: 200 });
  const identity = await createCompanyOsClient({ apiUrl: "http://127.0.0.1:1", apiBearer: "b", principalToken: "t", companyId: "co-1", fetchImpl }).companyIdentity();
  assert.deepEqual(identity, { id: "co-1", slug: "gestion-velora", displayName: "Gestion Velora" });
  assert.equal(companyMatches(identity, "velora"), true);
  assert.equal(companyMatches(identity, "Enticy"), false);
  assert.equal(companyMatches(identity, "  "), false, "an empty expectation never matches");
});

test("tenant env files yield the company id and token without shell expansion", () => {
  assert.deepEqual(parseEnvFile('HSM_COMPANY_ID=abc\nexport HSM_PRINCIPAL_TOKEN="t$x"\n# comment\n'), { HSM_COMPANY_ID: "abc", HSM_PRINCIPAL_TOKEN: "t$x" });
});

test("credential checks explain the problem without echoing the value", () => {
  const secretish = "Compile the branch.\nThen run tests";
  const problem = credentialProblem(secretish);
  assert.equal(problem, "it has 2 lines");
  assert.ok(!problem.includes("Compile"), "the value never appears in the message");
  assert.equal(credentialProblem("a b"), "it contains spaces");
  assert.equal(credentialProblem("short"), "it is only 5 characters");
  assert.equal(credentialProblem(""), "it is empty");
  assert.equal(credentialProblem("hsm_pt_0123456789abcdefABCDEF.-_"), null);
});
