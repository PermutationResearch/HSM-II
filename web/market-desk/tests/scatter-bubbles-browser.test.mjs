// Two owner fixes from testing the live chat (2026-11-08), through the real chat client, registry bundle and stylesheet:
// a scatter whose rows carry size draws each dot at its own size (the crisp-chart rule had pinned every dot to 3 px),
// and a renderer-catalog card opens its details from its one line instead of a separate Details toggle.
// Plain scatter dots are 4.5 px since 2026-11-21 (owner: points were tiny anonymous dots); a line's dots keep 3 px.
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
    assert.deepEqual(radii.plain, [4.5, 4.5], 'scatter dots without a size draw at 4.5 px');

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

// The owner's card (2026-11-21): "Most traded prediction markets: price vs liquidity", 10 rows, had raw y ticks down to
// -5,017,141, only the x ends 0.0015 and 0.963, no axis names and no market names. Same value ranges here.
test('a scatter draws round ticks in its units, names both axes and its three largest points', { timeout: 60_000 }, async () => {
  if (!server.listening) await new Promise(r => server.listen(0, '127.0.0.1', r));
  const browser = await chromium.launch(launchOptions());
  try {
    const page = await browser.newPage({ viewport: { width: 1000, height: 1200 } }); page.setDefaultTimeout(8000);
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.waitForFunction(() => window.renderResearchRegistry);
    const titles = ['Will the Fed cut rates in December 2026?', 'Bitcoin above $150k on December 31?', "Who will win the 2026 Ballon d'Or?", 'Super Bowl LXI winner', 'Will Ethereum flip $10k in 2026?', 'NYC mayoral approval above 50%?', 'Next UK general election before 2027?', 'Will SpaceX reach Mars orbit in 2026?', 'Eurovision 2027 host city', 'Oscars 2027 Best Picture'];
    const price = [0.963, 0.52, 0.45, 0.31, 0.0015, 0.12, 0.77, 0.05, 0.66, 0.88], liquidity = [62737895, 41200000, 27600000, 18950000, 1750, 3100000, 9400000, 820000, 12300000, 5250000];
    const rows = titles.map((label, i) => ({ label, x: price[i], y: liquidity[i] }));
    const seen = await page.evaluate(async rows => {
      const node = document.createElement('div'), elements = { root: { type: 'VisualCard', props: { kind: 'scatter', title: 'Most traded prediction markets: price vs liquidity', source: 'Fixture', unit: '', x_axis: { label: 'Lead price', format: 'probability' }, y_axis: { label: 'Liquidity', format: 'usd' } }, children: [] } };
      rows.forEach((row, i) => { elements[`r${i}`] = { type: 'VisualRow', props: row }; elements.root.children.push(`r${i}`); });
      document.querySelector('#messages').append(node); window.renderResearchRegistry(node, { root: 'root', elements });
      await new Promise(r => setTimeout(r, 300));
      const texts = sel => [...node.querySelectorAll(sel)].map(t => t.textContent), box = e => { const r = e.getBoundingClientRect(); return { x: r.left, y: r.top, w: r.width, h: r.height }; };
      const ticks = [...node.querySelectorAll('svg text.plot-label:not(.plot-axis-title):not(.plot-point-label)')];
      const labels = [...node.querySelectorAll('text.plot-point-label')].map(box), dots = [...node.querySelectorAll('circle.plot-point')];
      dots[0].dispatchEvent(new MouseEvent('click', { bubbles: true }));
      await new Promise(r => setTimeout(r, 100));
      return { y: ticks.filter(t => t.getAttribute('text-anchor') === 'end').map(t => t.textContent), x: ticks.filter(t => t.getAttribute('text-anchor') === 'middle').map(t => t.textContent),
        titles: texts('text.plot-axis-title'), names: texts('text.plot-point-label'), labels, dots: dots.map(box), radius: parseFloat(getComputedStyle(dots[0]).r),
        caption: [...node.querySelectorAll('.catalog-caption')].map(c => c.textContent).join(' | ') };
    }, rows);
    assert.deepEqual(seen.y, ['$0', '$20M', '$40M', '$60M', '$80M'], 'y ticks are round dollars from zero, none negative');
    assert.deepEqual(seen.x, ['0%', '20%', '40%', '60%', '80%', '100%'], 'six x ticks read the 0–1 price as a percentage');
    assert.deepEqual(seen.titles, ['Lead price', 'Liquidity'], 'both axes are named');
    assert.deepEqual(seen.names, ['Will the Fed cut rates…', 'Bitcoin above $150k on…', 'Who will win the 2026…'], 'the three largest by liquidity are named, short');
    const hit = (a, b) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
    seen.labels.forEach((a, i) => seen.labels.slice(i + 1).forEach(b => assert.ok(!hit(a, b), `point names do not overlap: ${JSON.stringify([a, b])}`)));
    seen.labels.forEach(a => seen.dots.forEach(d => assert.ok(!hit(a, d), `a point name covers no point: ${JSON.stringify([a, d])}`)));
    assert.equal(seen.radius, 4.5);
    assert.match(seen.caption, /Will the Fed cut rates in December 2026\?: Lead price 96\.3%, Liquidity \$62,737,895/, 'a click still inspects the point in full');
  } finally { await browser.close(); server.close(); }
});
