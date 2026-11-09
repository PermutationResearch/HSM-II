// The renderer catalog (web/research/ui/renderer-catalog.mjs) against the renderers, in a real browser
// (2026-11-08): every example still renders cleanly, carries no field the renderer ignores, and the fields and theme
// tokens measured now are the ones committed. A renderer added without docs, a broken example or a stale catalog fails.
// The fast checks without a browser are in web/research/tests/renderer-catalog.test.mjs.
import test from 'node:test';
import assert from 'node:assert/strict';
import { chromium, launchOptions } from './playwright-env.mjs';
import { buildCatalog, readCommittedCatalog } from '../scripts/research/build-renderer-catalog.mjs';

test('every renderer example renders, and the committed catalog matches a fresh measurement', { timeout: 240_000 }, async () => {
  const { catalog, problems } = await buildCatalog({ chromium, launchOptions });
  assert.deepEqual(problems, [], 'renderer catalog problems (fix the example in web/research/ui/renderer-docs.mjs or the renderer)');
  const committed = await readCommittedCatalog();
  for (const fresh of catalog.renderers) {
    const old = committed.renderers.find(r => r.kind === fresh.kind);
    assert.deepEqual(old, fresh, `${fresh.kind} changed; run node web/market-desk/scripts/research/build-renderer-catalog.mjs`);
  }
  assert.deepEqual(committed, catalog, 'renderer-catalog.mjs is stale; run node web/market-desk/scripts/research/build-renderer-catalog.mjs');
});
