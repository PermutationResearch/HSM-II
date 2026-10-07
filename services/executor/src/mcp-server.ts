/**
 * Executor MCP server (stdio transport).
 *
 * Exposes one tool to the Claude Code agent:
 *   execute(code)              — run TypeScript in the executor sandbox
 *
 * Spawned as a subprocess by the claude-harness runner via --mcp-config.
 * Communicates with the executor HTTP service at HSM_EXECUTOR_URL.
 */

import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js';
import { z } from 'zod';
import {
  formatExecutorToolResult,
  parseExecutorHttpResponse,
  type ExecutorToolResultPayload,
} from './mcp-response.js';
import { recordVendorMcpEvidence, vendorMcpCorrelationFromEnv } from './mcp-run-evidence.js';

const EXECUTOR_URL = (process.env['HSM_EXECUTOR_URL'] ?? 'http://127.0.0.1:3849').replace(
  /\/$/,
  '',
);
const EXECUTOR_RUN_TOKEN = process.env['HSM_EXECUTOR_RUN_TOKEN']?.trim() || '';
const EXECUTOR_TOKEN = EXECUTOR_RUN_TOKEN
  || process.env['HSM_EXECUTOR_CONTROL_TOKEN']?.trim() || '';
const VENDOR_MCP_CORRELATION = vendorMcpCorrelationFromEnv();

async function callExecutor(
  path: string,
  body: unknown,
  mcpTool: 'execute',
): Promise<ExecutorToolResultPayload> {
  if (!EXECUTOR_TOKEN) {
    throw new Error('executor run or control token is not configured');
  }
  const res = await fetch(`${EXECUTOR_URL}${path}`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Authorization: `Bearer ${EXECUTOR_TOKEN}`,
    },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(120_000), // 2 min max per tool call
  });
  const result = await parseExecutorHttpResponse(res) as ExecutorToolResultPayload;
  await recordVendorMcpEvidence(VENDOR_MCP_CORRELATION, mcpTool, result);
  return result;
}

const server = new McpServer({
  name: 'hsm-executor',
  version: '1.0.0',
});

// ─── execute ─────────────────────────────────────────────────────────────────

server.tool(
  'execute',
  `Execute TypeScript code in HSM-II's sandboxed Executor runtime.

The sandbox provides a \`tools\` global with:
  - tools.search("query")          — search configured API tools by keyword
  - tools.describe.tool("name")    — get schema for a specific tool
  - tools.call("tool", params)     — invoke any configured tool
  - tools.executor.sources.list()  — list all configured API sources

Interactive approval is unavailable on this model-facing tool. The host owns
continuation after any separately admitted interaction.

On success returns: { status: "success", output }
On error returns:   { status: "error", error }`,
  {
    code: z.string().describe('TypeScript or JavaScript source code to execute'),
  },
  async ({ code }) => {
    const result = await callExecutor(
      '/execute',
      EXECUTOR_RUN_TOKEN ? { code } : { code, allowInteraction: false },
      'execute',
    );
    const formatted = formatExecutorToolResult(result);

    return {
      content: [{ type: 'text' as const, text: formatted.text }],
      isError: formatted.isError,
      structuredContent: formatted.structuredContent,
    };
  },
);

// ─── start ───────────────────────────────────────────────────────────────────

const transport = new StdioServerTransport();
await server.connect(transport);
