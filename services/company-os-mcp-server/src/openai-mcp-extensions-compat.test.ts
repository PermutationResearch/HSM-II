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

type JsonObject = Record<string, unknown>;

function isRecord(value: unknown): value is JsonObject {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function recordAt(value: JsonObject, key: string): JsonObject {
  const nested = value[key];
  if (!isRecord(nested)) throw new Error(`response field ${key} was not an object`);
  return nested;
}

function recordsAt(value: JsonObject, key: string): JsonObject[] {
  const nested = value[key];
  if (!Array.isArray(nested) || !nested.every(isRecord)) {
    throw new Error(`response field ${key} was not an object array`);
  }
  return nested;
}

function isStringArray(value: unknown): value is string[] {
  return Array.isArray(value) && value.every((item) => typeof item === "string");
}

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
    const response = new Promise<unknown>((resolve) => pending.set(id, (message) => resolve(message)));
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
    if (!isRecord(response)) throw new Error("initialize response was not an object");
    assert.equal(response["error"], undefined, JSON.stringify(response["error"]));
    const result = recordAt(response, "result");
    assert.equal(result["protocolVersion"], OPENAI_EXTENSIONS_PROTOCOL_VERSION);
    assert.equal(recordAt(result, "serverInfo")["name"], "company-os");
    assert.ok(recordAt(result, "capabilities")["tools"], "tools capability is advertised");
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
    if (!isRecord(listed)) throw new Error("tools/list response was not an object");
    const listedResult = recordAt(listed, "result");
    for (const tool of recordsAt(listedResult, "tools")) {
      const meta = tool["_meta"];
      const ui = isRecord(meta) ? meta["ui"] : undefined;
      const visibility = isRecord(ui) ? ui["visibility"] : undefined;
      const name = typeof tool["name"] === "string" ? tool["name"] : "unknown tool";
      assert.ok(
        visibility === undefined || (isStringArray(visibility) && visibility.includes("model")),
        `${name} must stay model-visible; Company OS ships no MCP App`,
      );
    }

    const response = await client.request("tools/call", {
      name: "company_os_quality_pack",
      arguments: { section: "evals", limit: 1 },
      _meta: { "openai/resource": { path: "/workspace/not-a-company-os-input.txt" } },
    });
    if (!isRecord(response)) throw new Error("tools/call response was not an object");
    assert.equal(response["error"], undefined, JSON.stringify(response["error"]));
    const result = recordAt(response, "result");
    assert.notEqual(result["isError"], true, JSON.stringify(result));
    assert.equal(recordAt(result, "structuredContent")["schema"], COMPANY_OS_RESULT_SCHEMA);
    assert.ok(
      !JSON.stringify(result).includes("not-a-company-os-input"),
      "host filesystem paths must not leak into the Company OS result",
    );
  } finally {
    await client.close();
  }
});
