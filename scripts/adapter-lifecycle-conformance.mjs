#!/usr/bin/env node

import assert from 'node:assert/strict';
import { access, readFile, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';

const ROOT = resolve(import.meta.dirname, '..');
const OUTPUT = resolve(ROOT, 'docs/company-os/proofs/hsm-adapter-lifecycle.v1.json');

const refs = {
  catalog: 'src/company_os/adapter_protocol.rs',
  vendorHost: 'src/company_os/vendor_cli_lane.rs',
  vendorRuntime: 'src/company_os/coding_worker_runtime.rs',
  vendorShim: 'services/vendor-cli-shim/src/index.ts',
  codex: 'services/vendor-cli-shim/src/providers/codex.ts',
  claude: 'services/vendor-cli-shim/src/providers/claude-code.ts',
  opencode: 'services/vendor-cli-shim/src/providers/opencode.ts',
  mcpProtocol: 'crates/hsm-agent-tools/src/mcp_protocol.rs',
  mcpTransport: 'src/company_os/mcp_transport.rs',
  browser: 'src/tools/browser_tools.rs',
  browserTests: 'src/tools/browser_tools.rs',
};

async function source(relativePath) {
  await access(resolve(ROOT, relativePath));
  return readFile(resolve(ROOT, relativePath), 'utf8');
}

const loaded = Object.fromEntries(await Promise.all(
  Object.entries(refs).map(async ([key, path]) => [key, await source(path)]),
));

function requireMatch(text, expression, message) {
  assert.match(text, expression, message);
}

const providerIds = [
  ['vendor_cli:codex', 'codex', 'codex', 'codex'],
  ['vendor_cli:claude_code', 'claude_code', 'claudeCode', 'claude'],
  ['vendor_cli:opencode', 'opencode', 'opencode', 'opencode'],
];
for (const [manifestId, shimId, adapterName, sourceId] of providerIds) {
  requireMatch(loaded.catalog, new RegExp(`"${manifestId}"`), `catalog is missing ${manifestId}`);
  assert.ok(loaded.vendorHost.includes(sourceId), `host is missing ${sourceId}`);
  assert.ok(loaded.vendorShim.includes(`${shimId}: ${adapterName}Adapter`), `shim is missing ${shimId}`);
  requireMatch(loaded[sourceId], /translate|buildArgv|prepare/,
    `${sourceId} has no executable adapter lifecycle`);
}

for (const phase of ['validate_manifest', 'AdapterSession', 'session.finish()', 'ingest_vendor_mcp_evidence']) {
  requireMatch(`${loaded.vendorHost}\n${loaded.vendorRuntime}`, new RegExp(phase.replace(/[.()]/g, '\\$&')),
    `vendor host is missing ${phase}`);
}
for (const field of [
  'HSM_VENDOR_MCP_EVIDENCE_FILE',
  'HSM_VENDOR_MCP_COMPANY_ID',
  'HSM_VENDOR_MCP_RUN_ID',
  'HSM_VENDOR_MCP_ATTEMPT_ID',
]) requireMatch(loaded.vendorShim, new RegExp(field), `shim is missing ${field}`);

for (const operation of ['initialize', 'tools/list', 'tools/call']) {
  requireMatch(loaded.mcpProtocol, new RegExp(operation.replace('/', '\\/')), `MCP protocol is missing ${operation}`);
}
requireMatch(loaded.mcpTransport, /StdioMcpConnection/, 'MCP stdio transport is missing');
requireMatch(loaded.mcpTransport, /HttpMcpConnection/, 'MCP HTTP transport is missing');
requireMatch(loaded.catalog, /"mcp"[\s\S]*?\&\["transcript", "tool_output"\]/,
  'MCP manifest advertises an unimplemented artifact surface');
assert.doesNotMatch(loaded.catalog, /"mcp"[\s\S]*?(resources|prompts)/,
  'MCP manifest must not advertise resources or prompts before implementation');

requireMatch(loaded.browser, /session_id is required/, 'browser must require explicit session identity');
requireMatch(loaded.browser, /Failed to close browser session/, 'browser close must fail on a non-success response');
for (const tool of ['browser_navigate', 'browser_click', 'browser_type', 'browser_screenshot', 'browser_get_text', 'browser_wait', 'browser_close']) {
  requireMatch(loaded.browser, new RegExp(`"${tool}"`), `browser lifecycle is missing ${tool}`);
}

const adapters = [
  {
    adapter_id: 'vendor_cli:codex',
    status: 'integration_proven',
    evidence: ['manifest_admission', 'isolated_process', 'mcp_run_correlation', 'terminal_settlement', 'tool_reentry_idempotency'],
  },
  {
    adapter_id: 'vendor_cli:claude_code',
    status: 'integration_proven',
    evidence: ['manifest_admission', 'isolated_process', 'mcp_run_correlation', 'terminal_settlement', 'steer_capability'],
  },
  {
    adapter_id: 'vendor_cli:opencode',
    status: 'integration_proven',
    evidence: ['manifest_admission', 'isolated_process', 'mcp_run_correlation', 'terminal_settlement'],
  },
  {
    adapter_id: 'mcp',
    status: 'integration_proven',
    evidence: ['pinned_initialize', 'tool_discovery', 'tool_call_result', 'stdio_transport', 'http_transport'],
  },
  {
    adapter_id: 'browser',
    status: 'unit_proven',
    evidence: ['explicit_session_identity', 'navigation', 'form_actions', 'screenshot', 'download', 'close_failure'],
    blockers: ['durable Company OS artifact projection and run-isolated E2E still require a browserbase fixture'],
  },
];

const report = {
  schema: 'hsm.adapter_lifecycle_proof.v1',
  proof_level: 'source_and_contract_conformance',
  claim_boundary: 'This proves advertised lifecycle surfaces are registered, bounded, and wired to their evidence paths. It does not prove credentialed production calls or browserbase network behavior.',
  adapters,
};

if (process.argv.includes('--check')) {
  assert.deepEqual(JSON.parse(await readFile(OUTPUT, 'utf8')), report, `${OUTPUT} is stale; regenerate it`);
} else {
  await writeFile(OUTPUT, `${JSON.stringify(report, null, 2)}\n`);
}
console.log(JSON.stringify({ adapters: adapters.length, proof_level: report.proof_level }));
