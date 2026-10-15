import assert from 'node:assert/strict';
import { test } from 'node:test';
import { portfolioExamples, buildExample } from '../portfolio-examples.mjs';
import { evaluatePortfolio } from '../portfolio-model.mjs';

const nowMs = 1_800_000_000_000;
const stock = (symbol, index, extra = {}) => ({ symbol, name: symbol, token: `0x${index.toString(16).padStart(40, '0')}`, intraday_status: 'ready', intraday_asof: nowMs / 1000, momentum_5m_pct: 1, momentum_15m_pct: index, volume_ratio_5m: 2, volatility_1m_pct: 0.2, ...extra });
const example = (id) => portfolioExamples.find((item) => item.id === id);
const build = (id, catalog, options = {}) => buildExample(example(id), catalog, { nowMs, ...options });
const near = (actual, expected) => assert.ok(Math.abs(actual - expected) < 1e-8, `${actual} differs from ${expected}`);
const tactical = [stock('AAPL', 1), stock('NVDA', 2), stock('AMZN', 3), stock('GOOGL', 4), stock('TSLA', 5), stock('MSFT', 6)];

test('strategy library exposes distinct mandates and capital-preserving benchmark', () => {
  assert.deepEqual(portfolioExamples.map((item) => item.id), ['market-benchmark', 'ai-value-chain', 'momentum-leaders', 'inverse-volatility']);
  for (const item of portfolioExamples) for (const key of ['name', 'description', 'horizon', 'rule', 'tradeoff', 'reviewRule']) assert.ok(item[key]?.length, `${item.id} needs ${key}`);
  const result = build('market-benchmark', [stock('SPY', 1)], { capital: 24000, investedPct: 70, marketShockPct: -20 });
  assert.deepEqual(result.problems, []);
  assert.equal(result.model.capital, 24000);
  assert.equal(result.model.positions[0].targetWeight, 70);
  assert.equal(result.model.positions[0].currentWeight, 0);
  assert.equal(result.model.riskBudget.volatilityMode, 'manual');
  const computed = evaluatePortfolio(result.model);
  near(computed.scenario.pnlUsd, -3360);
  assert.equal(computed.currentCashPct, 100);
  assert.equal(computed.concentration.breaches.length, 0);
  assert.ok(result.evidence.notes.some((note) => /exception/i.test(note)));
});

test('required symbols never resolve ambiguously or receive invented contracts', () => {
  for (const catalog of [[], [stock('SPY', 1), stock('spy', 2)], [stock('SPY', 1, { token: 'bad' })]]) {
    const result = build('market-benchmark', catalog);
    assert.ok(result.problems.length);
    assert.equal(result.model, undefined);
    assert.ok(result.evidence.excluded.length);
  }
});

test('AI sleeves require all roles, preserve their budget and cap actual sectors', () => {
  assert.equal(build('ai-value-chain', [stock('NVDA', 1), stock('MSFT', 2)]).model, undefined);
  const catalog = [stock('NVDA', 1), stock('AMD', 2), stock('MSFT', 3), stock('AMZN', 4), stock('GOOGL', 5), stock('PLTR', 6)];
  const result = build('ai-value-chain', catalog, { investedPct: 90, positionCapPct: 30, sectorCapPct: 40 });
  assert.deepEqual(result.problems, []);
  const computed = evaluatePortfolio(result.model);
  near(computed.concentration.sectors.find((item) => item.sector === 'Technology').weightPct, 40);
  assert.equal(computed.concentration.breaches.length, 0);
  assert.ok(computed.targetCashPct > 10);
  assert.ok(result.evidence.excluded.some((item) => item.symbol === 'ADBE'));
  assert.equal(result.model.positions.find((item) => item.symbol === 'AMZN').sector, 'Consumer Discretionary');
  assert.equal(result.model.positions.find((item) => item.symbol === 'GOOGL').sector, 'Communication Services');
});

test('momentum selects top five positive confirmed leaders and reports rejected evidence', () => {
  const result = build('momentum-leaders', [...tactical, stock('SPY', 20), stock('AMD', 21, { momentum_5m_pct: -1 })]);
  assert.deepEqual(result.problems, []);
  assert.deepEqual(result.model.positions.map((item) => item.symbol), ['MSFT', 'TSLA', 'GOOGL', 'AMZN', 'NVDA']);
  assert.equal(result.evidence.eligibleCount, 6);
  assert.equal(result.evidence.selectedCount, 5);
  assert.equal(result.evidence.asof, nowMs / 1000);
  assert.ok(result.evidence.excluded.some((item) => item.symbol === 'AMD'));
  assert.equal(result.model.riskBudget.volatilityMode, 'intraday');
  for (const position of result.model.positions) near(position.targetWeight, 16);
});

test('tactical models refuse stale, unavailable, misaligned and insufficient measurements', () => {
  for (const id of ['momentum-leaders', 'inverse-volatility']) {
    for (const patch of [{ intraday_status: 'warming' }, { intraday_asof: nowMs / 1000 - 181 }, { intraday_asof: nowMs / 1000 + 1 }, { volatility_1m_pct: null }, { volatility_1m_pct: 0 }]) {
      const result = build(id, tactical.map((row) => ({ ...row, ...patch })));
      assert.equal(result.model, undefined, `${id} must not invent measurements for ${JSON.stringify(patch)}`);
      assert.ok(result.problems.length);
    }
    assert.equal(build(id, tactical.slice(0, 2)).model, undefined);
    assert.equal(build(id, tactical.map((row, index) => ({ ...row, intraday_asof: nowMs / 1000 - index }))).model, undefined);
  }
});

test('inverse volatility preserves relative inverse scores without claiming risk parity', () => {
  const catalog = [stock('AAPL', 1, { volatility_1m_pct: 0.1 }), stock('AMZN', 2, { volatility_1m_pct: 0.2 }), stock('GOOGL', 3, { volatility_1m_pct: 0.4 })];
  const result = build('inverse-volatility', catalog, { investedPct: 60, positionCapPct: 100, sectorCapPct: 100 });
  assert.deepEqual(result.problems, []);
  const weights = Object.fromEntries(result.model.positions.map((position) => [position.symbol, position.targetWeight]));
  // The 0.5% per-name planned-risk cap clips AAPL at 25%; other base weights remain unexpanded.
  near(weights.AAPL, 25);
  near(weights.AMZN, 60 * 2 / 7);
  near(weights.GOOGL, 60 / 7);
  assert.ok(result.evidence.notes.some((note) => /not risk parity/i.test(note)));
});

test('tactical allocations obey position, sector and planned-loss budgets deterministically', () => {
  const catalog = tactical.map((row) => ({ ...row, volatility_1m_pct: 3 }));
  for (const id of ['momentum-leaders', 'inverse-volatility']) {
    const options = { investedPct: 100, positionCapPct: 12, sectorCapPct: 15 };
    const result = build(id, catalog, options);
    const reverse = build(id, [...catalog].reverse(), options);
    assert.deepEqual(result.model.positions, reverse.model.positions);
    const computed = evaluatePortfolio(result.model);
    assert.equal(computed.valid, true);
    assert.equal(computed.concentration.breaches.length, 0);
    let plannedRisk = 0;
    for (const position of result.model.positions) {
      const loss = position.targetWeight * Math.max(2, 2 * 3 * Math.sqrt(15)) / 100;
      assert.ok(loss <= 0.5 + 1e-9);
      plannedRisk += loss;
    }
    assert.ok(plannedRisk <= 3 + 1e-9);
    assert.ok(computed.targetCashPct > 0);
    assert.equal(result.model.exampleOrigin.generatedAt, nowMs);
    assert.equal(result.model.exampleOrigin.options.investedPct, 100);
  }
});

test('invalid inputs are rejected before models or nonfinite outputs can escape', () => {
  for (const patch of [{ capital: 0 }, { capital: Number.MAX_SAFE_INTEGER + 1 }, { capital: '10000' }, { investedPct: NaN }, { investedPct: 0 }, { positionCapPct: 101 }, { sectorCapPct: -1 }, { marketShockPct: -101 }, { nowMs: Infinity }]) {
    const result = build('market-benchmark', [stock('SPY', 1)], patch);
    assert.ok(result.problems.length, JSON.stringify(patch));
    assert.equal(result.model, undefined);
  }
  assert.ok(buildExample({ id: 'unknown' }, [], { nowMs }).problems.length);
});

test('aggregate planned-loss cap reduces a broad inverse-volatility basket proportionally', () => {
  const catalog = ['AAPL', 'NVDA', 'AMD', 'MSFT', 'AMZN', 'GOOGL', 'TSLA', 'META'].map((symbol, index) => stock(symbol, index + 1, { volatility_1m_pct: 4 / (2 * Math.sqrt(15)) }));
  const result = build('inverse-volatility', catalog, { investedPct: 100, positionCapPct: 100, sectorCapPct: 100 });
  assert.deepEqual(result.problems, []);
  for (const position of result.model.positions) near(position.targetWeight, 9.375);
  near(evaluatePortfolio(result.model).targetCashPct, 25);
});

test('tactical strategies select the newest qualifying same-time cohort and explain exclusions', () => {
  for (const id of ['momentum-leaders', 'inverse-volatility']) {
    const catalog = tactical.slice(0, 4).map((row, index) => ({ ...row, intraday_asof: nowMs / 1000 - (index === 3 ? 60 : 0) }));
    const result = build(id, catalog);
    assert.deepEqual(result.problems, []);
    assert.equal(result.evidence.asof, nowMs / 1000);
    assert.equal(result.evidence.eligibleCount, 3);
    assert.equal(result.model.positions.length, 3);
    assert.ok(!result.model.positions.some((row) => row.symbol === 'GOOGL'));
    assert.match(result.evidence.excluded.find((row) => row.symbol === 'GOOGL').reason, /endpoint/i);
    assert.ok(result.model.exampleOrigin.observations.every((row) => row.asof === result.evidence.asof));
    // A newer lone observation must not prevent using a still-fresh coherent trio.
    const newer = catalog.map((row, index) => ({ ...row, intraday_asof: nowMs / 1000 - (index === 3 ? 0 : 60) }));
    assert.equal(build(id, newer).evidence.asof, nowMs / 1000 - 60);
    const fragmented = catalog.map((row, index) => ({ ...row, intraday_asof: nowMs / 1000 - (index < 2 ? 0 : 60) }));
    assert.equal(build(id, fragmented).model, undefined);
  }
});
