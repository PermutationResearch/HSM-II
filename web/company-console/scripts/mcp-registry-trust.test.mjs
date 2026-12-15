import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";

import { fetchRegistryConnectors, launchLine, trustRegistryConnector } from "../app/lib/mcp-registry-trust.ts";
import { McpConnectorTrustCard } from "../app/components/workspace/McpRegistryTrustPanel.tsx";

const companyId = "083b7e62-ff0b-47aa-9c89-bf9e09ffd883";
const digest = `sha256:${"7f".repeat(32)}`;

const markitdownRow = {
  key: "markitdown",
  label: "MarkItDown document converter",
  builtin: false,
  transport: "stdio",
  command: "/Users/me/.local/bin/markitdown-mcp",
  args: [],
  endpoint_url: null,
  env_refs: [],
  created_by: "owner",
  trust_state: "untrusted",
  trusted_by: null,
  trusted_at: null,
  source_digest: digest,
};

function jsonResponse(status, body) {
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
}

function recordingFetch(response) {
  const calls = [];
  const fetchImpl = async (url, init) => {
    calls.push({ url, init });
    return response;
  };
  return { calls, fetchImpl };
}

test("trust posts exactly the reviewed digest to that connector's trust route", async () => {
  const trustedRow = {
    ...markitdownRow,
    trust_state: "trusted",
    trusted_by: "alice",
    trusted_at: "2026-10-15T15:20:00Z",
  };
  const { calls, fetchImpl } = recordingFetch(jsonResponse(200, { connector: trustedRow }));

  const result = await trustRegistryConnector(fetchImpl, "", companyId, { key: "markitdown", sourceDigest: digest });

  assert.equal(calls.length, 1, "one request");
  assert.equal(calls[0].url, `/api/company/companies/${companyId}/connectors/registry/markitdown/trust`);
  assert.equal(calls[0].init.method, "POST");
  assert.deepEqual(JSON.parse(calls[0].init.body), { source_digest: digest });
  assert.equal(result.ok, true);
  assert.equal(result.connector.trustedBy, "alice");
});

test("a refused trust reports the server's own reason", async () => {
  const refusals = [
    [
      403,
      "the principal that registered this connector cannot also trust it; another principal with connector authority must review and trust it",
    ],
    [403, "an agent cannot trust an MCP connector; a person must review and trust it"],
    [409, "connector source changed; refresh and trust the current source_digest"],
  ];
  for (const [status, error] of refusals) {
    const { fetchImpl } = recordingFetch(jsonResponse(status, { error, reason_code: "x" }));
    const result = await trustRegistryConnector(fetchImpl, "", companyId, { key: "markitdown", sourceDigest: digest });
    assert.deepEqual(result, { ok: false, status, message: error }, `HTTP ${status}`);
  }
});

test("the registry list offers only company-registered servers for trust", async () => {
  const builtin = { ...markitdownRow, key: "browser", builtin: true };
  const http = {
    ...markitdownRow,
    key: "crm",
    transport: "http",
    command: null,
    endpoint_url: "https://crm.example/mcp",
  };
  const { fetchImpl } = recordingFetch(jsonResponse(200, { connectors: [builtin, markitdownRow, http] }));

  const rows = await fetchRegistryConnectors(fetchImpl, "", companyId);

  assert.deepEqual(
    rows.map((row) => row.key),
    ["markitdown", "crm"],
  );
  assert.equal(launchLine(rows[0]), "/Users/me/.local/bin/markitdown-mcp");
  assert.equal(launchLine(rows[1]), "https://crm.example/mcp");
});

test("a registry read failure surfaces the server error", async () => {
  const { fetchImpl } = recordingFetch(jsonResponse(403, { error: "connector authority required" }));
  await assert.rejects(fetchRegistryConnectors(fetchImpl, "", companyId), /connector authority required/);
});

const renderCard = (row, extra = {}) =>
  renderToStaticMarkup(
    React.createElement(McpConnectorTrustCard, {
      connector: {
        key: row.key,
        label: row.label,
        transport: row.transport,
        command: row.command,
        args: row.args,
        endpointUrl: row.endpoint_url,
        envRefs: row.env_refs,
        createdBy: row.created_by,
        trustState: row.trust_state,
        trustedBy: row.trusted_by,
        trustedAt: row.trusted_at,
        sourceDigest: row.source_digest,
      },
      pending: false,
      error: null,
      onTrust() {},
      ...extra,
    }),
  );

test("an untrusted server shows what it runs and keeps Trust disabled until reviewed", () => {
  const html = renderCard(markitdownRow);
  assert.match(html, /Untrusted/);
  assert.match(html, /\/Users\/me\/\.local\/bin\/markitdown-mcp/);
  assert.ok(html.includes(digest), "full digest is shown");
  assert.match(html, /Registered by<\/dt><dd>owner/);
  assert.match(html, /type="checkbox"/);
  assert.match(html, /<button[^>]*disabled=""[^>]*>Trust<\/button>/, "Trust starts disabled");
});

test("a trusted server shows who trusted it and offers no Trust action", () => {
  const html = renderCard({
    ...markitdownRow,
    trust_state: "trusted",
    trusted_by: "alice",
    trusted_at: "2026-10-15T15:20:00Z",
  });
  assert.match(html, /Trusted by alice at 2026-10-15T15:20:00Z/);
  assert.doesNotMatch(html, /type="checkbox"/);
  assert.doesNotMatch(html, />Trust<\/button>/);
});

test("a refusal is shown on the card as an alert", () => {
  const html = renderCard(markitdownRow, {
    error: "connector source changed; refresh and trust the current source_digest",
  });
  assert.match(html, /role="alert"[^>]*>connector source changed; refresh and trust the current source_digest</);
});

test("the Connectors page offers the MCP servers tab", () => {
  const source = readFileSync(new URL("../app/workspace/credentials/page.tsx", import.meta.url), "utf8");
  assert.match(source, /<TabsTrigger value="mcp">MCP servers<\/TabsTrigger>/);
  assert.match(source, /<McpRegistryTrustPanel apiBase=\{apiBase\} companyId=\{companyId\} \/>/);
});
