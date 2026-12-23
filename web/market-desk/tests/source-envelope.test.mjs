// The chat adds the same result metadata to every source tool (2026-11-12): provider, ISO observation time, coverage,
// unit and errors. It is additive; the payload's own fields stay where callers expect them.
import test from 'node:test';
import assert from 'node:assert/strict';
import { envelope, sourceManifest, wrapSources } from '../research/source-envelope.mjs';

test('a source result gains the provider envelope; a non-source result is untouched', () => {
  const payload = { observed_at: 1794388208, source: 'Deribit', index: 73709.83, unit: 'USD' };
  const wrapped = envelope('options_payoff', payload);
  assert.equal(wrapped.index, 73709.83, 'domain fields stay at the top level');
  assert.equal(wrapped.result_meta.schema, 'research-result/v1');
  assert.equal(wrapped.result_meta.provider, sourceManifest('options_payoff').provider);
  assert.equal(wrapped.result_meta.source, 'Deribit');
  assert.equal(wrapped.result_meta.as_of, new Date(1794388208 * 1000).toISOString());
  assert.equal(wrapped.result_meta.unit, 'USD');
  assert.deepEqual(wrapped.result_meta.errors, []);
  assert.equal(envelope('not_a_source', payload), payload, 'a non-source result passes through');
  assert.equal(envelope('options_payoff', wrapped), wrapped, 'the envelope is added once');
});

test('an error becomes a result error, not a second shape', () => {
  const wrapped = envelope('options_payoff', { error: 'No listed expiry 2020-01-01' });
  assert.deepEqual(wrapped.result_meta.errors, ['No listed expiry 2020-01-01']);
  assert.equal(wrapped.result_meta.as_of, null);
});

test('wrapping tools leaves non-source tools identical and envelopes source handlers', async () => {
  const source = { name: 'options_payoff', handler: () => ({ observed_at: 1700000000 }) };
  const other = { name: 'draft_scenario', handler: () => ({ macro: true }) };
  const [a, b] = wrapSources([source, other]);
  assert.equal(b, other, 'a non-source tool keeps its identity');
  assert.equal((await a.handler({})).result_meta.schema, 'research-result/v1');
});

// Owner, 2026-11-12: the term structure, skew, chain and payoff results said "Deribit public market data" while their
// provider was the Thalex endpoint. All four tools sit in the Thalex manifest and read Deribit by default; the
// provider now follows the venue the payload names, and the manifest's only when it names none.
test('the provider follows the venue a result names, not the manifest the tool is listed in', () => {
  const deribit = envelope('vol_term_structure', { observed_at: 1794388208, source: 'Deribit public market data', exchange: 'deribit' });
  assert.equal(deribit.result_meta.provider, 'https://www.deribit.com/api/v2/public');
  const thalex = envelope('vol_term_structure', { observed_at: 1794388208, source: 'Thalex public market data', exchange: 'thalex' });
  assert.equal(thalex.result_meta.provider, 'https://thalex.com/api/v2/public');
});
