import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createEvidenceStore } from '../core/evidence-store.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';

test('option Greeks retain a source-backed zero while missing values stay null', async t => {
  const home = mkdtempSync(join(tmpdir(), 'deribit-greeks-'));
  const evidenceStore = createEvidenceStore({ home });
  t.after(() => { evidenceStore.close(); rmSync(home, { recursive: true, force: true }); });
  const events = [];
  const tool = { name: 'get_deribit_option_ticker', description: 'Ticker', inputSchema: { type: 'object', properties: {} }, handler: () => ({ source: 'Deribit fixture', quote: { instrument_name: 'BTC-TEST', greeks: { delta: -1, gamma: 0, vega: 0, theta: null } } }) };
  let calls = 0;
  await runAgentTurn({ question: 'Show the option Greeks', tools: [tool], evidenceStore, emit: event => events.push(event), modelCall: async ({ messages }) => {
    if (calls++ === 0) return { tool_calls: [{ function: { name: tool.name, arguments: {} } }] };
    const result = JSON.parse(messages.at(-1).content);
    const gamma = result.numeric_references?.find(ref => ref.path === 'quote.greeks.gamma');
    assert.equal(gamma?.value, 0, 'the model receives the exact zero with a source reference');
    assert.equal(result.quote.greeks.theta, null, 'a missing Greek remains distinct from zero');
    assert.ok(!result.numeric_references.some(ref => ref.path === 'quote.greeks.theta'), 'missing data cannot receive a numeric reference');
    return { content: `Gamma is ${gamma.token}; theta is unavailable.` };
  } });
  assert.match(events.find(event => event.type === 'answer')?.text ?? '', /0 \(get_deribit_option_ticker: quote\.greeks\.gamma/);
});
