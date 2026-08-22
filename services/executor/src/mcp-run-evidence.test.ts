import assert from 'node:assert/strict';
import { mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import { recordVendorMcpEvidence, vendorMcpCorrelationFromEnv } from './mcp-run-evidence.js';

test('vendor MCP evidence is run-correlated and contains only bounded host evidence', async () => {
  const root = await mkdtemp(join(tmpdir(), 'hsm-mcp-evidence-'));
  const evidenceFile = join(root, 'evidence.jsonl');
  await writeFile(evidenceFile, '', { mode: 0o600 });
  const correlation = vendorMcpCorrelationFromEnv({
    HSM_VENDOR_MCP_EVIDENCE_FILE: evidenceFile,
    HSM_VENDOR_MCP_COMPANY_ID: 'company-1',
    HSM_VENDOR_MCP_TASK_ID: 'task-1',
    HSM_VENDOR_MCP_RUN_ID: 'run-1',
    HSM_VENDOR_MCP_ATTEMPT_ID: 'attempt-1',
  });
  await recordVendorMcpEvidence(correlation, 'execute', {
    status: 'success',
    executionId: 'exec-1',
    output: 'worker-authored output must not enter the evidence journal',
    toolResults: [{ tool: 'read', source: 'native', success: true }],
    terminal: { summary: 'done' },
  });
  const record = JSON.parse((await readFile(evidenceFile, 'utf8')).trim());
  assert.equal(record.run_id, 'run-1');
  assert.equal(record.mcp_tool, 'execute');
  assert.deepEqual(record.tool_results, [{ tool: 'read', source: 'native', success: true }]);
  assert.equal(record.output, undefined);
});

test('partial vendor MCP correlation fails closed', () => {
  assert.throws(() => vendorMcpCorrelationFromEnv({
    HSM_VENDOR_MCP_EVIDENCE_FILE: '/tmp/evidence.jsonl',
  }), /HSM_VENDOR_MCP_COMPANY_ID is required/);
  assert.equal(vendorMcpCorrelationFromEnv({}), null);
});
