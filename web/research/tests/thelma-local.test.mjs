// THELMA freshness (2026-11-09): the pipeline builds new data on the owner's Mac every market day but stopped
// publishing it (the site still served Sept 28 on Nov 9). With localDir the reader takes the newer of the site and the
// local build, says which it used and the site's date; with no localDir, or an older local build, it reads the site.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createThelma } from '../sources/thelma/thelma.mjs';

const NOW = Date.parse('2026-11-09T18:00:00Z');
const panel = (asOf, symbol) => ({ as_of: asOf, model_targets: { rows: [{ rank: 1, symbol, expected_return_pct: 12 }] } });
const site = (body, ok = true) => async () => (ok ? new Response(JSON.stringify(body), { status: 200 }) : new Response('', { status: 503 }));
function localDir(t, body) { const dir = mkdtempSync(join(tmpdir(), 'thelma-')); t.after(() => rmSync(dir, { recursive: true, force: true })); if (body) writeFileSync(join(dir, 'model-targets.json'), JSON.stringify(body)); return dir; }

test('a newer local build wins, and the card is told the site is behind', async t => {
  const r = await createThelma({ now: () => NOW, fetchImpl: site(panel('2026-09-28', 'MSFT')), localDir: localDir(t, panel('2026-11-09', 'AAPL')) }).panel({});
  assert.deepEqual([r.as_of, r.published, r.site_as_of, r.targets[0].symbol, r.age_days], ['2026-11-09', false, '2026-09-28', 'AAPL', 0]);
  assert.match(r.note, /local build; thelmafinance\.com still serves 2026-09-28/);
});

test('the site wins when it is as new, when no local build exists, and when no localDir is set', async t => {
  const same = await createThelma({ now: () => NOW, fetchImpl: site(panel('2026-11-09', 'MSFT')), localDir: localDir(t, panel('2026-11-09', 'AAPL')) }).panel({});
  assert.deepEqual([same.published, same.targets[0].symbol], [true, 'MSFT']);
  const missing = await createThelma({ now: () => NOW, fetchImpl: site(panel('2026-09-28', 'MSFT')), localDir: localDir(t, null) }).panel({});
  assert.deepEqual([missing.published, missing.as_of], [true, '2026-09-28']);
  const unset = await createThelma({ now: () => NOW, fetchImpl: site(panel('2026-09-28', 'MSFT')) }).panel({});
  assert.deepEqual([unset.published, unset.age_days > 7], [true, true]);
});

test('with the site down the local build still answers; with neither, the site error surfaces', async t => {
  const r = await createThelma({ now: () => NOW, fetchImpl: site(null, false), localDir: localDir(t, panel('2026-11-09', 'AAPL')) }).panel({});
  assert.deepEqual([r.published, r.site_as_of, r.targets[0].symbol], [false, null, 'AAPL']);
  await assert.rejects(createThelma({ now: () => NOW, fetchImpl: site(null, false), localDir: localDir(t, null) }).panel({}), /HTTP 503/);
});
