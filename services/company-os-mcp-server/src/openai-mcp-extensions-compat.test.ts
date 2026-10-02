import assert from "node:assert/strict";
import test from "node:test";

import { InMemoryTransport } from "@modelcontextprotocol/sdk/inMemory.js";
import type { JSONRPCMessage } from "@modelcontextprotocol/sdk/types.js";

import { COMPANY_OS_RESULT_SCHEMA } from "./mcp-presentation.js";
import { createCompanyOsMcpServer } from "./tool-definitions.js";

// Wire shapes a ChatGPT/Codex host sends under openai/mcp-extensions
// (https://github.com/openai/mcp-extensions/blob/main/docs/spec.md). The spec
// targets MCP 2025-11-25; hosts advertise their form-elicitation support under
// `capabilities.extensions` and inject `_meta["openai/resource"]` into tool calls.
const OPENAI_EXTENSIONS_PROTOCOL_VERSION = "2025-11-25";

async function connectRawClient() {
  const runtime = createCompanyOsMcpServer({ loadAuthFiles: false, reloadAuth: () => undefined });
  const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair();
  const pending = new Map<number, (message: JSONRPCMessage) => void>();
  clientTransport.onmessage = (message) => {
    if ("id" in message && typeof message.id === "number") pending.get(message.id)?.(message);
  };
  await runtime.server.connect(serverTransport);
  await clientTransport.start();

  let nextId = 1;
  const request = (method: string, params: Record<string, unknown>) => {
    const id = nextId++;
    const response = new Promise<any>((resolve) => pending.set(id, resolve));
    void clientTransport.send({ jsonrpc: "2.0", id, method, params });
    return response;
  };
  const close = () => runtime.server.close();
  return { request, notify: (method: string) => clientTransport.send({ jsonrpc: "2.0", method }), close };
}

test("an openai/mcp-extensions host handshake negotiates the spec's MCP baseline", async () => {
  const client = await connectRawClient();
  try {
    const response = await client.request("initialize", {
      protocolVersion: OPENAI_EXTENSIONS_PROTOCOL_VERSION,
      capabilities: { extensions: { "openai/elicitation": { form: {} } } },
      clientInfo: { name: "openai-extensions-host", version: "0.1.0" },
    });
    assert.equal(response.error, undefined, JSON.stringify(response.error));
    assert.equal(response.result.protocolVersion, OPENAI_EXTENSIONS_PROTOCOL_VERSION);
    assert.equal(response.result.serverInfo.name, "company-os");
    assert.ok(response.result.capabilities.tools, "tools capability is advertised");
  } finally {
    await client.close();
  }
});

test("host-injected openai/resource tool-call metadata does not change the Company OS result", async () => {
  const client = await connectRawClient();
  try {
    await client.request("initialize", {
      protocolVersion: OPENAI_EXTENSIONS_PROTOCOL_VERSION,
      capabilities: { extensions: { "openai/elicitation": { form: {} } } },
      clientInfo: { name: "openai-extensions-host", version: "0.1.0" },
    });
    await client.notify("notifications/initialized");

    const listed = await client.request("tools/list", {});
    for (const tool of listed.result.tools) {
      const visibility = tool._meta?.ui?.visibility;
      assert.ok(
        visibility === undefined || visibility.includes("model"),
        `${tool.name} must stay model-visible; Company OS ships no MCP App`,
      );
    }

    const response = await client.request("tools/call", {
      name: "company_os_quality_pack",
      arguments: { section: "evals", limit: 1 },
      _meta: { "openai/resource": { path: "/workspace/not-a-company-os-input.txt" } },
    });
    assert.equal(response.error, undefined, JSON.stringify(response.error));
    assert.notEqual(response.result.isError, true, JSON.stringify(response.result));
    assert.equal(response.result.structuredContent.schema, COMPANY_OS_RESULT_SCHEMA);
    assert.ok(
      !JSON.stringify(response.result).includes("not-a-company-os-input"),
      "host filesystem paths must not leak into the Company OS result",
    );
  } finally {
    await client.close();
  }
});
