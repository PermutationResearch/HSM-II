import { appendFile } from 'node:fs/promises';

import type { ExecutorToolResultPayload } from './mcp-response.js';

export const VENDOR_MCP_EVIDENCE_SCHEMA = 'hsm.vendor_mcp_evidence.v1';

export interface VendorMcpCorrelation {
  evidenceFile: string;
  companyId: string;
  taskId: string;
  runId: string;
  attemptId: string;
}

function required(env: NodeJS.ProcessEnv, name: string): string {
  const value = env[name]?.trim();
  if (!value) throw new Error(`${name} is required when vendor MCP evidence is enabled`);
  return value;
}

export function vendorMcpCorrelationFromEnv(env: NodeJS.ProcessEnv = process.env): VendorMcpCorrelation | null {
  const evidenceFile = env['HSM_VENDOR_MCP_EVIDENCE_FILE']?.trim();
  if (!evidenceFile) return null;
  return {
    evidenceFile,
    companyId: required(env, 'HSM_VENDOR_MCP_COMPANY_ID'),
    taskId: required(env, 'HSM_VENDOR_MCP_TASK_ID'),
    runId: required(env, 'HSM_VENDOR_MCP_RUN_ID'),
    attemptId: required(env, 'HSM_VENDOR_MCP_ATTEMPT_ID'),
  };
}

export async function recordVendorMcpEvidence(
  correlation: VendorMcpCorrelation | null,
  mcpTool: 'execute' | 'resume',
  result: ExecutorToolResultPayload,
): Promise<void> {
  if (!correlation) return;
  const record = {
    schema: VENDOR_MCP_EVIDENCE_SCHEMA,
    company_id: correlation.companyId,
    task_id: correlation.taskId,
    run_id: correlation.runId,
    attempt_id: correlation.attemptId,
    mcp_tool: mcpTool,
    status: result.status,
    execution_id: result.executionId,
    tool_results: Array.isArray(result.toolResults) ? result.toolResults.slice(0, 256) : [],
    sandbox: result.sandbox ?? null,
    terminal: result.terminal ?? null,
  };
  await appendFile(correlation.evidenceFile, `${JSON.stringify(record)}\n`, {
    encoding: 'utf8',
    mode: 0o600,
  });
}
