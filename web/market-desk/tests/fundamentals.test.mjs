// Point-in-time fundamentals (owner, 2026-11-12): a figure counts as of a date only if it was filed by then, tags a
// company switched between are merged, a quarter is never read from a year-to-date figure, and actions stop at as_of.
import test from 'node:test';
import assert from 'node:assert/strict';
import { pointInTime, corporateActions, createFundamentals } from '../research/fundamentals.mjs';

const facts = { 'us-gaap': {
  Revenues: { units: { USD: [{ start: '2018-07-01', end: '2018-09-29', val: 62.9, fy: 2018, fp: 'Q4', form: '10-K', filed: '2018-11-05' }] } },
  RevenueFromContractWithCustomerExcludingAssessedTax: { units: { USD: [
    { start: '2026-03-29', end: '2026-06-27', val: 109.4, fy: 2026, fp: 'Q3', form: '10-Q', filed: '2026-07-31' },
    { start: '2025-09-28', end: '2026-06-27', val: 300.1, fy: 2026, fp: 'Q3', form: '10-Q', filed: '2026-07-31' },
    { start: '2025-09-28', end: '2026-09-26', val: 478.8, fy: 2026, fp: 'FY', form: '10-K', filed: '2026-11-03' },
    { start: '2025-12-28', end: '2026-03-28', val: 95.0, fy: 2026, fp: 'Q2', form: '10-Q', filed: '2026-05-01' }] } },
  Assets: { units: { USD: [{ end: '2026-06-27', val: 350, filed: '2026-07-31' }, { end: '2026-09-26', val: 360, filed: '2026-11-03' }] } } } };

test('only figures filed by as_of count; switched tags merge; a quarter is never a year-to-date figure', () => {
  const now = pointInTime(facts, 'revenue', '2026-11-12');
  assert.equal(now.quarter.value, 109.4, 'the newest quarter, not 2018\'s Revenues tag, nor the nine-month figure');
  assert.equal(now.fiscal_year.value, 478.8);
  const june = pointInTime(facts, 'revenue', '2026-06-01');
  assert.equal(june.quarter.value, 95.0, 'the July filing is not known on June 1');
  assert.equal(june.fiscal_year, null);
  assert.equal(pointInTime(facts, 'assets', '2026-10-01').value, 350);
  assert.equal(pointInTime(facts, 'assets', '2018-01-01'), null);
});

test('corporate actions stop at as_of, with the trailing-year dividend sum', () => {
  const t = d => Date.parse(`${d}T13:30:00Z`) / 1000, events = { dividends: { a: { date: t('2025-11-10'), amount: 0.26 }, b: { date: t('2026-02-10'), amount: 0.26 }, c: { date: t('2026-11-10'), amount: 0.27 } }, splits: { s: { date: t('2020-08-31'), splitRatio: '4:1' } } };
  const r = corporateActions(events, '2026-06-01');
  assert.deepEqual(r.dividends.map(d => d.date), ['2025-11-10', '2026-02-10']);
  assert.equal(r.dividends_ttm, 0.52);
  assert.deepEqual(r.splits, [{ date: '2020-08-31', ratio: '4:1' }]);
});

test('the tool refuses an as_of after today and maps the ticker through SEC search', async () => {
  const fetchImpl = async url => new Response(JSON.stringify(String(url).includes('efts.sec.gov') ? { hits: { hits: [{ _id: '320193', _source: { entity: 'Apple Inc. (AAPL)', tickers: 'AAPL' } }] } } : String(url).includes('companyfacts') ? { facts } : { chart: { result: [{ events: {} }] } }), { status: 200 });
  const tool = createFundamentals({ fetchImpl, now: () => Date.parse('2026-11-12T12:00:00Z') });
  await assert.rejects(tool.handler({ symbol: 'AAPL', as_of: '2026-12-01' }), /no look-ahead/);
  const r = await tool.handler({ symbol: 'AAPL' });
  assert.equal(r.cik, '0000320193');
  assert.equal(r.latest_filing_used, '2026-11-03');
  assert.equal(r.fields.revenue.quarter.value, 109.4);
});
