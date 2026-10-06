#!/usr/bin/env node

import { pathToFileURL } from "node:url";
import { resolve } from "node:path";

import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";

import { CompanyOsDesktopClient, CompanyOsDesktopApiError } from "./client.js";
import { resolveDesktopMcpConfig } from "./config.js";
import { discoverDesktopMcpConfig } from "./host-bootstrap.js";
import { recordDesktopCall } from "./call-audit.js";
import {
  ComputerAdvertisedInputSchema,
  ComputerInputSchema,
  ObserveInputSchema,
} from "./contracts.js";
import { COMPANY_OS_DESKTOP_MCP_OPERATING_CONTRACT } from "./operating-contract.js";

export function desktopResult(value: unknown) {
  const copy = structuredClone(value);
  const content: Array<{ type: "text"; text: string } | { type: "image"; data: string; mimeType: string }> = [];
  const display = isRecord(copy) ? copy["display"] : undefined;
  const displayContent = isRecord(display) ? display["content"] : undefined;
  const screenshot = isRecord(displayContent) ? displayContent["screenshot"] : undefined;
  if (isRecord(displayContent) && isRecord(screenshot)) {
    const mimeType = screenshot["mime_type"];
    const base64 = screenshot["base64"];
    if ((mimeType === "image/jpeg" || mimeType === "image/png")
        && typeof base64 === "string" && base64.length <= 560_000
        && /^[A-Za-z0-9+/]*={0,2}$/.test(base64)) {
      content.push({ type: "image", data: base64, mimeType });
      displayContent["screenshot"] = { mime_type: mimeType, delivered_as: "image" };
    }
  }
  content.unshift({ type: "text", text: JSON.stringify(copy, null, 2) });
  return { content };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function errorResult(error: unknown) {
  const payload = error instanceof CompanyOsDesktopApiError
    ? { error: "company_os_desktop_api_error", status: error.status, body: error.body }
    : { error: "company_os_desktop_mcp_error", message: error instanceof Error ? error.message : String(error) };
  return {
    content: [{ type: "text" as const, text: JSON.stringify(payload, null, 2) }],
    isError: true,
  };
}

export function createDesktopMcpServer(client: CompanyOsDesktopClient): McpServer {
  const server = new McpServer(
    { name: "company-os-desktop", version: "0.1.0" },
    { instructions: COMPANY_OS_DESKTOP_MCP_OPERATING_CONTRACT },
  );

  server.registerTool(
    "company_os_desktop_observe",
    {
      title: "Observe governed desktop state",
      description: "Observe an allowed Mac app using its target_bundle_id. Returns a screenshot, accessibility nodes, and immutable frame_id/snapshot_id evidence; performs no OS input.",
      inputSchema: ObserveInputSchema,
      annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: true, openWorldHint: true },
    },
    async (input) => {
      try {
        recordDesktopCall("company_os_desktop_observe");
        return desktopResult(await client.observe(ObserveInputSchema.parse(input)));
      } catch (error) {
        return errorResult(error);
      }
    },
  );

  server.registerTool(
    "company_os_desktop_computer",
    {
      title: "Execute one governed desktop action",
      description: "Request one bounded desktop action through Company OS. Coordinate actions require immutable frame_id; semantic actions require immutable snapshot_id and node_ref.",
      // The SDK only advertises object schemas; runtime parsing below applies
      // the operation-specific immutable-observation refinements.
      inputSchema: ComputerAdvertisedInputSchema,
      annotations: { readOnlyHint: false, destructiveHint: true, idempotentHint: true, openWorldHint: true },
    },
    async (input) => {
      try {
        recordDesktopCall("company_os_desktop_computer");
        return desktopResult(await client.computer(ComputerInputSchema.parse(input)));
      } catch (error) {
        return errorResult(error);
      }
    },
  );

  return server;
}

export async function runDesktopMcpServer(): Promise<void> {
  const config = process.env.HSM_COMPANY_DESKTOP_DISCOVER_ADAPTER === "1"
    ? await discoverDesktopMcpConfig()
    : resolveDesktopMcpConfig();
  const server = createDesktopMcpServer(new CompanyOsDesktopClient(config));
  await server.connect(new StdioServerTransport());
}

const invokedPath = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : "";
if (import.meta.url === invokedPath) {
  runDesktopMcpServer().catch((error) => {
    const message = error instanceof Error ? error.message : String(error);
    process.stderr.write(`company-os-desktop-mcp-server: ${message}\n`);
    process.exitCode = 1;
  });
}
