import assert from "node:assert/strict";
import test from "node:test";

import {
  companyEmailConnectionReply,
  looksLikeCompanyEmailOperationalIntent,
  parseCompanyEmailManagement,
  renderCompanyEmailWorkerPolicy,
} from "../app/lib/company-email-turn-policy.mjs";

test("classifies operational email work without hijacking connector setup questions", () => {
  assert.equal(looksLikeCompanyEmailOperationalIntent("Find Francine Dery's Outlook thread and draft a reply"), true);
  assert.equal(looksLikeCompanyEmailOperationalIntent("Review the info inbox"), true);
  assert.equal(looksLikeCompanyEmailOperationalIntent("Send the approved email"), true);
  assert.equal(looksLikeCompanyEmailOperationalIntent("Connect Microsoft Outlook"), false);
  assert.equal(looksLikeCompanyEmailOperationalIntent("How does Company OS email work?"), false);
});

test("mail management projection trusts only connected managed connector records", () => {
  const snapshot = parseCompanyEmailManagement({
    connected_provider_is_managed_by_company_os: true,
    connectors: [
      { connector_key: "old-mail", provider_key: "outlook", connected: false, managed: false, account_label: "old@example.com" },
      { connector_key: "outlook-mail", provider_key: "microsoft_graph", connected: true, managed: true, account_label: "info@example.com", account_ref: "acct-1" },
    ],
  });

  assert.equal(snapshot.state, "connected");
  assert.deepEqual(snapshot.connectors, [{
    connectorKey: "outlook-mail",
    providerKey: "microsoft_graph",
    accountLabel: "info@example.com",
    accountRef: "acct-1",
  }]);
  assert.match(renderCompanyEmailWorkerPolicy("Draft an answer", snapshot), /company_tool_discover/);
  assert.match(renderCompanyEmailWorkerPolicy("Draft an answer", snapshot), /info@example\.com/);
  assert.doesNotMatch(renderCompanyEmailWorkerPolicy("Draft an answer", snapshot), /Computer Use/i);
});

test("missing or unverifiable connector state produces a concise fail-closed reply", () => {
  const disconnected = parseCompanyEmailManagement({ connectors: [] });
  assert.equal(disconnected.state, "disconnected");
  assert.equal(
    companyEmailConnectionReply(disconnected),
    "Outlook Mail is not connected for this company. Connect the Microsoft account to search the mailbox. Nothing was sent.",
  );

  const unavailable = parseCompanyEmailManagement(null);
  assert.equal(unavailable.state, "unavailable");
  assert.equal(
    companyEmailConnectionReply(unavailable),
    "I couldn’t verify the company email connection, so I stopped before reading or drafting anything. Nothing was sent.",
  );
});
