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

const EXECUTOR_URL = (process.env['HSM_EXECUTOR_URL'] ?? 'http://127.0.0.1:3849').replace(
  /\/$/,
  '',
);

async function responseJsonLimited(res: Response, maxBytes = 1_048_576): Promise<unknown> {
  if (!res.body) return {};
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let text = '';
  let bytes = 0;
  while (bytes < maxBytes) {
    const { done, value } = await reader.read();
    if (done) break;
    const take = value.subarray(0, Math.max(0, maxBytes - bytes));
    bytes += take.byteLength;
    text += decoder.decode(take, { stream: bytes < maxBytes });
    if (take.byteLength < value.byteLength) {
      await reader.cancel().catch(() => {});
      return { status: 'error', error: `executor response exceeds ${maxBytes} bytes` };
    }
  }
  text += decoder.decode();
  return text.trim() ? JSON.parse(text) : {};
}

async function callExecutor(path: string, body: unknown): Promise<unknown> {
  const res = await fetch(`${EXECUTOR_URL}${path}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(120_000), // 2 min max per tool call
  });
  return responseJsonLimited(res);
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
    const result = await callExecutor('/execute', { code, cwd, timeout }) as {
      status: string;
      output?: string;
      error?: string;
      executionId: string;
      interaction?: unknown;
    };

    let text: string;
    if (result.status === 'success') {
      text = result.output ?? '(no output)';
    } else if (result.status === 'waiting_for_interaction') {
      text = JSON.stringify({
        status: 'waiting_for_interaction',
        executionId: result.executionId,
        interaction: result.interaction,
      });
    } else {
      text = `Error: ${result.error ?? 'unknown'}`;
    }

    return {
      content: [{ type: 'text' as const, text }],
      isError: result.status === 'error',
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
    }) as { status: string; output?: string; error?: string };

    const text =
      result.status === 'success'
        ? (result.output ?? '(no output)')
        : `Error: ${result.error ?? 'unknown'}`;

    return {
      content: [{ type: 'text' as const, text }],
      isError: result.status === 'error',
    };
  },
);

// ─── start ───────────────────────────────────────────────────────────────────

const transport = new StdioServerTransport();
await server.connect(transport);
