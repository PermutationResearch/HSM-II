/**
 * Executor MCP server (stdio transport).
 *
 * Exposes two tools to the Claude Code agent:
 *   execute(code)              — run TypeScript in the executor sandbox
 *   resume(executionId, action, content?)  — continue a paused execution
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
const EXECUTOR_CONTROL_TOKEN = process.env['HSM_EXECUTOR_CONTROL_TOKEN']?.trim() ?? '';
const VENDOR_MCP_CORRELATION = vendorMcpCorrelationFromEnv();

async function callExecutor(
  path: string,
  body: unknown,
  mcpTool: 'execute' | 'resume',
): Promise<ExecutorToolResultPayload> {
  if (!EXECUTOR_CONTROL_TOKEN) {
    throw new Error('HSM_EXECUTOR_CONTROL_TOKEN is not configured');
  }
  const res = await fetch(`${EXECUTOR_URL}${path}`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Authorization: `Bearer ${EXECUTOR_CONTROL_TOKEN}`,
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
  - tools.elicit({message, mode})  — request user confirmation or input

If the code calls tools.elicit(), this returns:
  { status: "waiting_for_interaction", executionId, interaction }
You MUST stop and surface this to the operator. Do NOT call resume until you
have received explicit user approval (it will be injected into the conversation).

On success returns: { status: "success", output }
On error returns:   { status: "error", error }`,
  {
    code: z.string().describe('TypeScript or JavaScript source code to execute'),
    cwd: z.string().optional().describe('Working directory (defaults to task workspace)'),
    timeout: z.number().optional().describe('Timeout in milliseconds (default 30000)'),
  },
  async ({ code, cwd, timeout }) => {
    const result = await callExecutor('/execute', { code, cwd, timeout }, 'execute');
    const formatted = formatExecutorToolResult(result);

    return {
      content: [{ type: 'text' as const, text: formatted.text }],
      isError: formatted.isError,
      structuredContent: formatted.structuredContent,
    };
  },
);

// ─── resume ──────────────────────────────────────────────────────────────────

server.tool(
  'resume',
  `Resume a paused executor execution after receiving user approval.

Call this ONLY after the operator has explicitly approved or declined an
elicitation — never autonomously. Pass the exact executionId from the
waiting_for_interaction result.`,
  {
    executionId: z.string().describe('The executionId from the waiting_for_interaction result'),
    action: z.enum(['accept', 'decline', 'cancel']).describe('User decision'),
    content: z
      .string()
      .optional()
      .describe('JSON-encoded form response (for form-mode elicitations)'),
  },
  async ({ executionId, action, content }) => {
    const result = await callExecutor('/resume', {
      executionId,
      action,
      content: content ? JSON.parse(content) : undefined,
    }, 'resume');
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
