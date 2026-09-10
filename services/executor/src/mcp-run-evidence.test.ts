import assert from 'node:assert/strict';
import { mkdtemp, readFile, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import { recordVendorMcpEvidence, vendorMcpCorrelationFromEnv } from './mcp-run-evidence.js';

test('vendor MCP evidence is run-correlated and legacy evidence cannot authorize success', async t => {
  const root = await mkdtemp(join(tmpdir(), 'hsm-mcp-evidence-'));
  t.after(() => rm(root, { recursive: true, force: true }));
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
  assert.deepEqual(record.tool_results, [{ tool: 'read', source: 'native', success: true, outcome: { status: 'legacy_unverified', reported_success: true }, cleanup: 'unspecified' }]);
  assert.equal(record.status, 'error');
  assert.equal(record.terminal, null);
  assert.equal(record.output, undefined);
});

test('partial vendor MCP correlation fails closed', () => {
  assert.throws(() => vendorMcpCorrelationFromEnv({
    HSM_VENDOR_MCP_EVIDENCE_FILE: '/tmp/evidence.jsonl',
  }), /HSM_VENDOR_MCP_COMPANY_ID is required/);
  assert.equal(vendorMcpCorrelationFromEnv({}), null);
});

test('vendor wire retains run-level uncertainty with zero tools and cannot publish success or terminal', async t => {
  const root = await mkdtemp(join(tmpdir(), 'hsm-mcp-unknown-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const evidenceFile = join(root, 'evidence.jsonl');
  await recordVendorMcpEvidence({ evidenceFile, companyId: 'c', taskId: 't', runId: 'r', attemptId: 'a' }, 'execute', {
    executionId: 'exec-unknown', status: 'success', terminal: { summary: 'unsafe completion' },
    executionEvidence: { schema: 'hsm.executor_execution_evidence.v2', outcome: { status: 'unknown' }, cleanup: 'unconfirmed', phase: 'finished' },
  });
  const record = JSON.parse((await readFile(evidenceFile, 'utf8')).trim());
  assert.equal(record.schema, 'hsm.vendor_mcp_evidence.v2');
  assert.equal(record.status, 'error');
  assert.equal(record.execution_evidence.outcome.status, 'unknown');
  assert.equal(record.execution_evidence.cleanup, 'unconfirmed');
  assert.equal(record.terminal, null);
});
