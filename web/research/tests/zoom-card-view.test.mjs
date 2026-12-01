// zoom_evidence reads what the model was shown (2026-11-11). A funding result reaches the model as its card view, with
// derived fields (points, first, min, max) the stored result does not hold. A Claude follow-up zoomed `min` and got
// "nothing at min", a failed tool and a turn the chat reported as failed. A path missing from the stored result is now
// read from the card view the model saw; a path in neither still fails and names the fields.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createEvidenceStore } from '../core/evidence-store.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';

const FUNDING = { kind: 'perp_funding', venue: 'Hyperliquid', source: 'fixture', symbol: 'INIT', observed_at: 1794434224,
  current: { rate: -0.0029 }, mean_hourly: -0.002, mean_annualized: -17.5, mean_annualized_pct: -1752,
  history: [{ time: 1794200000, rate: 0.0000125 }, { time: 1794300000, rate: -0.005 }, { time: 1794400000, rate: -0.0029 }], predicted: [], note: 'Fixture.' };

test('a path from the card view the model saw zooms in a later turn; a path in neither fails and names the fields', async t => {
  const home = mkdtempSync(join(tmpdir(), 'zoom-view-')), store = createEvidenceStore({ home });
  t.after(() => { store.close(); rmSync(home, { recursive: true, force: true }); });
  const tools = [{ name: 'get_funding', description: 'Fixture.', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => FUNDING }, ...store.tools()];
  const turn = async calls => { let seen; const script = [{ content: '', tool_calls: calls }];
    await runAgentTurn({ question: 'Why is INIT funding so negative?', toolMap: false, tools, evidenceStore: store, emit: () => {},
      modelCall: async ({ messages }) => { seen = messages; return script.shift() ?? { content: 'Done.' }; } });
    return seen.filter(m => m.role === 'tool').map(m => JSON.parse(m.content)); };
  const [funding] = await turn([{ function: { name: 'get_funding', arguments: {} } }]);
  assert.equal(funding.min.rate_pct, -0.5, 'fixture: the model is shown min');
  const [min, missing] = await turn([{ function: { name: 'zoom_evidence', arguments: { evidence_id: funding.evidence_id, path: 'min' } } },
    { function: { name: 'zoom_evidence', arguments: { evidence_id: funding.evidence_id, path: 'nowhere' } } }]);
  assert.equal(min.error, undefined, `zooming a shown field succeeds: ${min.error}`);
  assert.equal(min.provenance.parent_evidence_id, funding.evidence_id);
  assert.equal(min.provenance.contexts[0].source.source, FUNDING.source);
  assert.equal(min.provenance.contexts[0].timestamps.observed_at, FUNDING.observed_at);
  assert.equal(min.provenance.contexts[0].units, null, 'legacy result has no formal unit declaration');
  assert.equal(min.provenance.contexts[0].note, FUNDING.note);
  assert.equal(JSON.stringify(min).includes('-0.5'), true, 'the zoom returns the minimum the model was shown');
  assert.match(String(missing.error), /nothing at nowhere: no nowhere \(fields: kind/);
});

// The catalog's `shown` note joins what the model reads (2026-11-11), but not the stored result. A follow-up on the
// most traded prediction markets zoomed `shown` and got "nothing at shown: no shown (fields: kind, observed_at,
// polymarket, kalshi, note, result_meta)" (2026-11-21). It now reads the note the model saw; a path in neither view
// still fails.
test('a zoom into `shown` reads the card note the model saw', async t => {
  const home = mkdtempSync(join(tmpdir(), 'zoom-shown-')), store = createEvidenceStore({ home });
  t.after(() => { store.close(); rmSync(home, { recursive: true, force: true }); });
  const venue = (unit, title, price) => ({ unit, observed_at: 1795240000, age_seconds: 0, scanned_markets: 40,
    events: [{ rank: 1, title, volume_24h: 1200000, liquidity: 3400000, lead: { outcome: 'Yes', price } }] });
  const TOP = { kind: 'prediction_top', observed_at: 1795240000, polymarket: venue('usd', 'Fed cut in December?', 0.41),
    kalshi: venue('contracts', 'Fed cut in December?', 0.44), note: 'Fixture.', result_meta: { as_of: '2026-11-21T12:00:00Z' } };
  const shown = name => (name === 'top_prediction_markets' ? { card: 'prediction_top', purpose: 'Both ranked lists side by side', fields: 'polymarket.events, kalshi.events' } : null);
  const tools = [{ name: 'top_prediction_markets', description: 'Fixture.', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => TOP }, ...store.tools()];
  const turn = async calls => { let seen; const script = [{ content: '', tool_calls: calls }];
    await runAgentTurn({ question: 'What are the most traded prediction markets?', toolMap: false, tools, evidenceStore: store, shown, emit: () => {},
      modelCall: async ({ messages }) => { seen = messages; return script.shift() ?? { content: 'Done.' }; } });
    return seen.filter(m => m.role === 'tool').map(m => JSON.parse(m.content)); };
  const [top] = await turn([{ function: { name: 'top_prediction_markets', arguments: {} } }]);
  assert.equal(top.shown?.card, 'prediction_top', 'fixture: the model reads the card note');
  assert.equal('shown' in store.get(top.evidence_id).payload, false, 'fixture: the stored result has no shown field');
  const [note, card, missing] = await turn([
    { function: { name: 'zoom_evidence', arguments: { evidence_id: top.evidence_id, path: 'shown' } } },
    { function: { name: 'zoom_evidence', arguments: { evidence_id: top.evidence_id, path: 'shown.card' } } },
    { function: { name: 'zoom_evidence', arguments: { evidence_id: top.evidence_id, path: 'shown.nowhere' } } }]);
  assert.equal(note.error, undefined, `zooming shown succeeds: ${note.error}`);
  assert.equal(JSON.stringify(note).includes('Both ranked lists side by side'), true, 'it returns the note the model saw');
  assert.equal(card.error, undefined, `zooming shown.card succeeds: ${card.error}`);
  assert.equal(JSON.stringify(card).includes('prediction_top'), true);
  assert.match(String(missing.error), /nothing at shown\.nowhere/);
});
