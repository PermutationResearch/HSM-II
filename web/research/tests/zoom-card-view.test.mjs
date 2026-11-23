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
