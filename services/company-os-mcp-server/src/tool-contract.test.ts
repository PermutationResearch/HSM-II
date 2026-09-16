import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StdioClientTransport } from "@modelcontextprotocol/sdk/client/stdio.js";
import { z } from "zod";
import { zodToJsonSchema } from "zod-to-json-schema";

import {
  COMPANY_OS_REMOTE_MCP_READ_ONLY_TOOLS,
  DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS,
} from "./remote-mcp-config.js";
import { createCompanyOsMcpSuccessResult } from "./mcp-presentation.js";
import {
  COMPANY_OS_MCP_READ_ONLY_TOOL_NAMES,
  createCompanyOsMcpServer,
} from "./tool-definitions.js";

type JsonSchema = Record<string, any>;

function normalizeSchema(value: unknown, root: JsonSchema, keepDescriptions = false): unknown {
  if (Array.isArray(value)) return value.map((item) => normalizeSchema(item, root, keepDescriptions));
  if (value === null || typeof value !== "object") {
    return typeof value === "string" ? value.replaceAll("\\/", "/") : value;
  }
  const source = value as JsonSchema;
  if (typeof source.$ref === "string" && source.$ref.startsWith("#/$defs/")) {
    const target = root.$defs?.[source.$ref.slice("#/$defs/".length)];
    assert.ok(target, `unresolved schema reference ${source.$ref}`);
    return normalizeSchema(target, root, keepDescriptions);
  }

  const normalized: JsonSchema = {};
  for (const [key, child] of Object.entries(source)) {
    if (["$schema", "$id", "$defs", "title"].includes(key) || (!keepDescriptions && key === "description")) continue;
    normalized[key] = normalizeSchema(child, root, keepDescriptions);
  }
  if (Array.isArray(normalized.required)) normalized.required.sort();
  if (Array.isArray(normalized.type)) normalized.type.sort();
  if (normalized.const !== undefined && normalized.type === undefined) {
    normalized.type = typeof normalized.const;
  }
  if (Array.isArray(normalized.enum) && normalized.type === undefined) {
    const types = [...new Set(normalized.enum.map((item: unknown) => typeof item))];
    if (types.length === 1) normalized.type = types[0];
  }
  if (Array.isArray(normalized.anyOf) && normalized.anyOf.length === 2) {
    const nullSchema = normalized.anyOf.find((item: JsonSchema) => item.type === "null");
    const valueSchema = normalized.anyOf.find((item: JsonSchema) => item.type !== "null");
    if (nullSchema && valueSchema && typeof valueSchema.type === "string") {
      delete normalized.anyOf;
      Object.assign(normalized, valueSchema, { type: [valueSchema.type, "null"].sort() });
    }
  }
  return Object.fromEntries(Object.entries(normalized).sort(([left], [right]) => left.localeCompare(right)));
}

async function advertisedTools() {
  const transport = new StdioClientTransport({
    command: process.execPath,
    args: [fileURLToPath(new URL("./entrypoint.js", import.meta.url))],
    stderr: "pipe",
  });
  const client = new Client({ name: "tool-contract-test", version: "1.0.0" });
  await client.connect(transport);
  try {
    return (await client.listTools()).tools;
  } finally {
    await client.close();
  }
}

test("every executable tool definition is advertised with matching identity and input shape", async () => {
  const runtime = createCompanyOsMcpServer({ loadAuthFiles: false, reloadAuth: () => undefined });
  const advertised = await advertisedTools();
  assert.equal(advertised.length, runtime.toolDefinitions.size);
  assert.deepEqual(
    advertised.map((tool) => tool.name).sort(),
    [...runtime.toolDefinitions.keys()].sort(),
  );

  for (const tool of advertised) {
    const definition = runtime.toolDefinitions.get(tool.name);
    assert.ok(definition, `${tool.name} has no executable definition`);
    assert.equal(tool.description, definition.description, `${tool.name} description drifted`);
    const executableInputSchema = Object.keys(definition.inputSchema).length === 0
      ? { type: "object", properties: {} }
      : zodToJsonSchema(z.object(definition.inputSchema), {
          strictUnions: true,
          pipeStrategy: "input",
        }) as JsonSchema;
    assert.deepEqual(
      normalizeSchema(tool.inputSchema, tool.inputSchema as JsonSchema, true),
      normalizeSchema(executableInputSchema, executableInputSchema, true),
      `${tool.name} input schema drifted`,
    );
  }
});

test("remote exposure classifications come from the executable definitions", () => {
  const runtime = createCompanyOsMcpServer({ loadAuthFiles: false, reloadAuth: () => undefined });
  const classifiedReadOnly = [...runtime.toolDefinitions.values()]
    .filter((definition) => definition.authority === "read_only")
    .map((definition) => definition.name)
    .sort();
  assert.deepEqual(classifiedReadOnly, [...COMPANY_OS_MCP_READ_ONLY_TOOL_NAMES].sort());
  assert.notEqual(COMPANY_OS_REMOTE_MCP_READ_ONLY_TOOLS, COMPANY_OS_MCP_READ_ONLY_TOOL_NAMES);
  for (const name of DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS) {
    assert.equal(runtime.toolDefinitions.get(name)?.authority, "read_only", `${name} is a remote default`);
  }
  assert.equal(runtime.toolDefinitions.get("company_os_call_tool")?.authority, "contextual");
  assert.equal(runtime.toolDefinitions.get("company_os_create_task")?.authority, "governed");
  for (const definition of runtime.toolDefinitions.values()) {
    const result = createCompanyOsMcpSuccessResult(definition.name, {}, {}, {
      toolAuthority: definition.authority,
    });
    assert.equal(
      result.structuredContent.governance.disposition,
      definition.authority === "read_only" ? "read_only" : "governed",
      `${definition.name} presentation authority drifted`,
    );
  }
});

test("cross-language capability ceilings reference executable tool definitions", () => {
  const runtime = createCompanyOsMcpServer({ loadAuthFiles: false, reloadAuth: () => undefined });
  const repositoryRoot = resolve(process.cwd(), "../..");
  const rustSource = readFileSync(
    resolve(repositoryRoot, "crates/company-os-run-capability/src/lib.rs"),
    "utf8",
  );
  const rustCeiling = rustSource
    .match(/const READ_ONLY_SUBAGENT_MCP_TOOLS:[\s\S]*?= &\[([\s\S]*?)\];/)?.[1]
    ?.match(/"(company_os_[a-z0-9_]+)"/g)
    ?.map((name) => name.slice(1, -1));
  assert.ok(rustCeiling?.length, "Rust read-only MCP ceiling was not parseable");
  for (const name of rustCeiling) {
    assert.equal(runtime.toolDefinitions.get(name)?.authority, "read_only", `${name} is a Rust read-only grant`);
  }

  const brokerSource = readFileSync(resolve(repositoryRoot, "scripts/provider-broker-implementation"), "utf8");
  const brokerCeiling = brokerSource
    .match(/readonly DEFAULT_COMPANY_OS_MCP_TOOLS="([^"]+)"/)?.[1]
    ?.split(",");
  assert.ok(brokerCeiling?.length, "provider-broker MCP ceiling was not parseable");
  for (const name of brokerCeiling) {
    assert.ok(runtime.toolDefinitions.has(name), `${name} is granted by the broker but has no definition`);
  }
});

test("every advertised tool exposes the complete canonical result envelope schema", async () => {
  const schemaPath = resolve(process.cwd(), "../../schemas/company_os_result.v1.json");
  const canonical = JSON.parse(readFileSync(schemaPath, "utf8")) as JsonSchema;
  const expected = normalizeSchema(canonical, canonical);
  const advertised = await advertisedTools();
  for (const tool of advertised) {
    assert.deepEqual(
      normalizeSchema(tool.outputSchema, tool.outputSchema as JsonSchema),
      expected,
      `${tool.name} result schema drifted from ${schemaPath}`,
    );
  }
});
