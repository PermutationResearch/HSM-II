import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { openHarnessStore } from '../harness-store.mjs';
import { readPublicResearch } from '../research-public.mjs';
import { matchesResearchRule } from '../research-rules.mjs';
import { buildAgentTools } from '../agent-tools.mjs';
import { handleMcpMessage } from '../agent-mcp.mjs';
import { poolObs, quoteObs } from './harness-fixtures.mjs';

const dir = mkdtempSync(join(tmpdir(), 'research-test-'));
try {
  const dbPath = join(dir, 'source.sqlite'), db = openHarnessStore(dbPath);
  const start = Date.parse('2026-09-01T12:00:00Z') / 1000;
  const obs = [];
  for (let i = 0; i < 70; i++) {
    const t = start + i * 7200, price = 100 + i * 0.1;
    obs.push({ ...poolObs({ at: t, mid: price }), source: 'robinhood-chain/eth_call' }, { ...poolObs({ at: t + 3600, mid: price * 1.01 }), source: 'robinhood-chain/eth_call' });
    obs.push({ ...quoteObs({ at: t, mid: price * 1.001 }), source: 'robinhood/rhj/prices' });
    if (i % 2 === 0) obs.push({ source: 'market-desk/stocks/flow', kind: 'stock_flow_15m', key: 'NVDA', observed_at: t, fetched_at: t, max_age_s: 120, value: { token: '0xd0601ce157db5bdc3162bbac2a2c8af5320d9eec', net_usd: 100 } });
    // This quote was observed at entry but arrives after it. It must never become the entry quote.
    obs.push({ ...quoteObs({ at: t + 1, fetchedAt: t + 1800, mid: price * 0.8 }), observed_at: t + 1, source: 'robinhood/rhj/prices' });
  }
  db.record(obs); db.close();
  const cli = spawnSync(process.execPath, ['research-cli.mjs', dbPath, 'NVDA', String(start), String(start + 70 * 7200)], { cwd: new URL('..', import.meta.url), encoding: 'utf8' });
  assert.equal(cli.status, 0, cli.stderr);
  const report = JSON.parse(cli.stdout);
  assert.equal(report.status, 'exploratory');
  assert.ok(matchesResearchRule(report.selection.rule, { pool_quote_gap_bps: -10, virtual_usd_reserve: 2000000, estimated_flow_15m_usd: 100 }), 'the selected rule matches entry-time features');
  assert.ok(report.selection.train.trades >= 10);
  assert.ok(report.feature_coverage.buy_sell_flow.available_samples > 0, 'recorded point-in-time flow enters research');
  assert.equal(report.method.candidates_tested, 98);
  assert.ok(report.selection.holdout.trades > 0);
  assert.ok(report.selection.holdout.mean_return_pct < 1, 'returns include both entry and exit costs');
  const reportPath = join(dir, 'public.json');
  report.private_journal = 'do not disclose'; report.method.private = 'do not disclose';
  writeFileSync(reportPath, JSON.stringify(report));
  const tools = buildAgentTools({ researchReport: () => readPublicResearch(reportPath) });
  const reply = await handleMcpMessage({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'get_research_report', arguments: {} } }, { tools, serverInfo: { name: 'test', version: '1' } });
  assert.equal(reply.result.isError, false);
  assert.equal(reply.result.structuredContent.status, 'exploratory');
  assert.equal(reply.result.structuredContent.interval.embargo_seconds, 0, 'export preserves the job embargo');
  assert.ok(!JSON.stringify(reply).includes('do not disclose'), 'only public aggregate fields cross MCP');
  assert.equal(readPublicResearch(join(dir, 'missing')).status, 'unavailable');
  console.log('research: point-in-time replay, modeled costs, holdout and MCP privacy passed');
} finally { rmSync(dir, { recursive: true, force: true }); }
