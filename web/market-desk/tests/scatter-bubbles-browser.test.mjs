// Two owner fixes from testing the live chat (2026-11-08), through the real chat client, registry bundle and stylesheet:
// a scatter whose rows carry size draws each dot at its own size (the crisp-chart rule had pinned every dot to 3 px),
// and a renderer-catalog card opens its details from its one line instead of a separate Details toggle.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const registry = await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js', import.meta.url), 'utf8');
const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const chat = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const server = createServer((req, res) => {
  if (req.url === '/research-registry.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(registry); }
  if (req.url === '/mcp-app-host.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(''); }
  if (req.url === '/chat.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(chat); }
  if (req.url === '/threads') return res.end('{"threads":[]}');
  res.setHeader('Content-Type', 'text/html'); res.end(html);
});

test('sized scatter dots keep their sizes; the catalog card opens from its line', { timeout: 60_000 }, async () => {
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  const browser = await chromium.launch(launchOptions());
  try {
    const page = await browser.newPage({ viewport: { width: 1000, height: 1200 } }); page.setDefaultTimeout(8000);
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.waitForFunction(() => window.researchUI && window.renderResearchRegistry);
    const radii = await page.evaluate(async () => {
      const draw = rows => { const node = document.createElement('div'), elements = { root: { type: 'VisualCard', props: { kind: 'scatter', title: 'Bubbles', source: 'Fixture', unit: '%', rows }, children: [] } };
        rows.forEach((row, i) => { elements[`r${i}`] = { type: 'VisualRow', props: row }; elements.root.children.push(`r${i}`); });
        document.querySelector('#messages').append(node); window.renderResearchRegistry(node, { root: 'root', elements }); return node; };
      const sized = draw([{ label: 'Small', x: 1, y: 1, size: 1 }, { label: 'Large', x: 2, y: 2, size: 9 }]), plain = draw([{ label: 'A', x: 1, y: 1 }, { label: 'B', x: 2, y: 2 }]);
      await new Promise(r => setTimeout(r, 300));
      const r = node => [...node.querySelectorAll('circle.plot-point')].map(c => parseFloat(getComputedStyle(c).r));
      return { sized: r(sized), plain: r(plain) };
    });
    assert.equal(radii.sized.length, 2);
    assert.ok(radii.sized[1] > radii.sized[0] * 2, `the larger size draws a larger dot: ${radii.sized}`);
    assert.deepEqual(radii.plain, [3, 3], 'dots without a size keep the crisp 3 px');

    const card = await page.evaluate(() => {
      const node = window.researchUI.render({ kind: 'renderer_catalog', entry: { kind: 'alerts', family: 'card', purpose: 'Alerts raised by watches.', renderer: 'alertsCard', fields: { required: ['kind'], optional: ['alerts'] }, tokens: ['--vt-fg'], example: { kind: 'alerts' } } });
      document.querySelector('#messages').append(node);
      const details = node.querySelector('details'), summary = details?.querySelector('summary'), before = details?.open;
      summary?.click();
      return { summary: summary?.textContent, before, after: details?.open, toggles: [...node.querySelectorAll('summary')].map(s => s.textContent) };
    });
    assert.match(card.summary, /^Alerts raised by watches\. Card, drawn by alertsCard\.$/, 'the one line is the click target');
    assert.deepEqual(card.toggles, [card.summary], 'there is no separate Details toggle');
    assert.equal(card.before, false);
    assert.equal(card.after, true, 'clicking the line opens the details');
  } finally { await browser.close(); server.close(); }
});
