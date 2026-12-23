// A failed tool call is visible (review, 2026-11-12): 223 traces held one recorded tool error, and a live failure
// (present_watch: "argument footnote must be at most 200 characters") was traced as error: false. The failed
// tool_progress event carried no tool name, so the trace never matched it. It now names the tool and says why,
// and the trace keeps that text.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { runAgentTurn } from '../core/local-research-agent.mjs';
import { createTurnTraces } from '../learning/turn-traces.mjs';

test('a failed call names its tool and its error on the progress event, and the trace records both', async () => {
  const home = mkdtempSync(join(tmpdir(), 'tool-error-')), traces = createTurnTraces({ home });
  try {
    const t = traces.begin({ threadId: 'th', question: 'Price the straddle' }), events = [];
    const tools = [{ name: 'options_payoff', description: 'Payoff.', inputSchema: { type: 'object', properties: { legs: { type: 'array' } }, required: ['legs'], additionalProperties: false }, handler: () => ({ kind: 'options_payoff' }) }];
    const script = [{ content: '', tool_calls: [{ function: { name: 'options_payoff', arguments: {} } }] }, { content: 'I could not price it.' }];
    await runAgentTurn({ question: 'Price a long ETH straddle', toolMap: false, tools, emit: e => { events.push(e); t.observe(e); }, modelCall: async () => script.shift() ?? { content: 'Done.' } });
    const failed = events.find(e => e.type === 'tool_progress' && e.status === 'failed');
    assert.equal(failed?.tool, 'options_payoff', 'the failed event names its tool');
    assert.match(failed?.error ?? '', /missing required argument "legs"/, 'and says why');
    t.end({ answer: 'I could not price it.' });
    assert.deepEqual(traces.get(t.id).tools.map(x => [x.name, x.error, x.error_text]), [['options_payoff', true, 'missing required argument "legs"']]);
  } finally { traces.close?.(); rmSync(home, { recursive: true, force: true }); }
});
