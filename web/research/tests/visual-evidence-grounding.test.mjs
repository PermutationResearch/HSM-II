// visualize_data by evidence handle and the number check (2026-11-10). A live chart was refused because the check
// read the handle's name (ev_8d3d2998537e8a86) as text and treated its "86" as a figure. The handle, path, measure
// and columns are not figures; and a chart of an earlier turn's stored result may quote that result's numbers.
import test from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn } from '../core/local-research-agent.mjs';
import { createVisualTool } from '../core/json-runtime/visual-catalog.mjs';

const handle = 'ev_8d3d2998537e8a86';
const panel = { kind: 'thelma_panel', source: 'Fixture panel', as_of: '2026-11-10', targets: [{ rank: 1, symbol: 'AAPL', expected_return_pct: 17.75 }, { rank: 2, symbol: 'GOOG', expected_return_pct: 9.01 }, { rank: 3, symbol: 'META', expected_return_pct: 7.7 }] };
const evidence = { get: id => { if (id !== handle) throw new Error(`No evidence ${id}`); return { tool: 'get_thelma_panel', payload: panel }; } };
const call = args => ({ tool_calls: [{ id: 'c1', function: { name: 'visualize_data', arguments: args } }] });

// A later turn: no tool ran in it, so nothing is measured yet; the chart points at the earlier stored result.
async function chart(args) {
  const events = [];
  let i = 0;
  await runAgentTurn({ question: 'Chart that panel', tools: [createVisualTool({ evidence })], evidenceStore: evidence, emit: e => events.push(e),
    modelCall: async () => (i++ === 0 ? call(args) : { content: 'See the chart.', tool_calls: [] }) });
  return { drawn: events.some(e => e.type === 'ui_spec'), refusal: events.find(e => e.type === 'error')?.text ?? '' };
}

test('a handle with digits in its name is not read as a figure', async () => {
  const { drawn, refusal } = await chart({ evidence_id: handle, path: 'targets', measure: 'expected_return_pct', columns: ['rank', 'symbol', 'expected_return_pct'], title: 'THELMA top targets' });
  assert.ok(drawn, refusal);
});

test('a summary may quote the stored result being drawn, from an earlier turn', async () => {
  const { drawn, refusal } = await chart({ evidence_id: handle, title: 'THELMA targets', summary: 'AAPL leads at 17.75%.' });
  assert.ok(drawn, refusal);
});

test('a figure the stored result does not hold is still refused', async () => {
  const { drawn, refusal } = await chart({ evidence_id: handle, title: 'THELMA targets', summary: 'AAPL leads at 24.5%.' });
  assert.equal(drawn, false);
  assert.match(refusal, /24\.5/);
});
