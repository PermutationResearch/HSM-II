// Review-time byte accounting for the standalone research MCP tools/list response.
// The chat workspace also adds desk, learning, card, and per-turn tools, and the
// agent loads subsets progressively. This is not a per-turn token measurement.
import {createHash} from 'node:crypto';
import {readFileSync, writeFileSync} from 'node:fs';
import {pathToFileURL} from 'node:url';
import {researchTools} from '../research-mcp.mjs';
import {handleMcpMessage} from '../agent-mcp.mjs';

const BASELINE = new URL('./schema-budget-baseline.json', import.meta.url);
const hash = text => createHash('sha256').update(text).digest('hex');

export function measureSchemas(tools) {
  if (!Array.isArray(tools)) throw Error('Expected a tools/list array');
  const names = new Set();
  const entries = tools.map(tool => {
    if (!tool || typeof tool.name !== 'string' || !tool.name || names.has(tool.name)) throw Error('Missing or duplicate tool name');
    names.add(tool.name);
    const encoded = JSON.stringify(tool);
    return {name: tool.name, bytes: Buffer.byteLength(encoded, 'utf8'), sha256: hash(encoded)};
  });
  const encoded = JSON.stringify(tools);
  return {version: 1, scope: 'standalone research MCP tools/list; excludes workspace-only and per-turn tools', encoding: 'UTF-8 JSON', tool_count: entries.length, bytes: Buffer.byteLength(encoded, 'utf8'), sha256: hash(encoded), tools: entries};
}

export function compareSchemas(baseline, current) {
  const old = new Map(baseline.tools.map(tool => [tool.name, tool]));
  const now = new Map(current.tools.map(tool => [tool.name, tool]));
  const changes = [...new Set([...old.keys(), ...now.keys()])].sort().flatMap(name => {
    const a = old.get(name), b = now.get(name);
    if (a && b && a.sha256 === b.sha256) return [];
    return [{name, kind: !a ? 'added' : !b ? 'removed' : 'changed', before_bytes: a?.bytes ?? 0, after_bytes: b?.bytes ?? 0, delta_bytes: (b?.bytes ?? 0) - (a?.bytes ?? 0)}];
  });
  return {before_bytes: baseline.bytes, after_bytes: current.bytes, delta_bytes: current.bytes - baseline.bytes, before_count: baseline.tool_count, after_count: current.tool_count, changed: baseline.sha256 !== current.sha256, changes};
}

export async function currentSchemas() {
  // Use the same MCP serialization path as the actual standalone research server.
  const reply = await handleMcpMessage({jsonrpc: '2.0', id: 1, method: 'tools/list', params: {}}, {tools: researchTools({}, {}), resources: [], serverInfo: {name: 'local-research-workspace', version: '2'}});
  if (!reply?.result?.tools) throw Error('Research MCP did not return tools/list');
  return measureSchemas(reply.result.tools);
}

async function main() {
  const mode = process.argv[2] ?? '--report';
  if (!['--report', '--check', '--update'].includes(mode) || process.argv.length > 3) throw Error('Usage: node web/market-desk/research/schema-budget.mjs [--report|--check|--update]');
  const current = await currentSchemas();
  if (mode === '--update') { writeFileSync(BASELINE, JSON.stringify(current, null, 2) + '\n'); console.log(`Updated reviewed MCP schema baseline: ${current.tool_count} tools, ${current.bytes} UTF-8 bytes.`); return; }
  const baseline = JSON.parse(readFileSync(BASELINE, 'utf8'));
  const report = compareSchemas(baseline, current);
  console.log(JSON.stringify({scope: current.scope, unit: 'UTF-8 bytes, not tokens', ...report}, null, 2));
  if (mode === '--check' && report.changed) process.exitCode = 1;
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main().catch(error => { console.error(error.message); process.exitCode = 1; });
