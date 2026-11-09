// The sidebar edge (2026-11-09, owner: "drag the sidebar edge until it automatically collapses when dragged to the left").
// With the real client and stylesheet and a real mouse: the edge resizes; below the minimum the sidebar follows the
// pointer, past 80 px it snaps shut while the button is still down, and it reopens when dragged back; a collapsed sidebar opens from its edge strip; the width
// and state survive a reload; in the narrow layout dragging the open drawer's edge left closes it.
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
  if (!req.url.endsWith('/')) { res.statusCode = 404; return res.end(); }
  res.setHeader('Content-Type', 'text/html'); res.end(html);
});

test('the sidebar edge resizes, follows the pointer, snaps shut past 80 px while dragging, and opens again from its edge', { timeout: 60_000 }, async () => {
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  const browser = await chromium.launch(launchOptions());
  try {
    const page = await browser.newPage({ viewport: { width: 1400, height: 900 } }); page.setDefaultTimeout(8000);
    const url = `http://127.0.0.1:${server.address().port}/`;
    await page.goto(url); await page.waitForFunction(() => window.researchUI);
    const settle = () => page.waitForTimeout(260);
    const state = () => page.evaluate(() => { const h = document.querySelector('#sidebar-resize').getBoundingClientRect(); return { width: Math.round(document.querySelector('#research-sidebar').getBoundingClientRect().width), collapsed: document.querySelector('.app').classList.contains('sidebar-collapsed'), handle: Math.round(h.left + h.width / 2), handleVisible: getComputedStyle(document.querySelector('#sidebar-resize')).visibility === 'visible' && h.width > 0 }; });
    const drag = async (from, steps, { release = true } = {}) => { await page.mouse.move(from, 400); await page.mouse.down(); for (const x of steps) await page.mouse.move(x, 400); if (release) await page.mouse.up(); await settle(); };

    let s = await state();
    assert.equal(s.width, 272);
    await drag(s.handle, [s.handle + 40, s.handle + 80]);
    s = await state();
    assert.equal(s.width, 352, 'dragging right widens it');

    await drag(s.handle, [300, 200, 150], { release: false });
    const following = (await state()).width;
    assert.ok(following >= 140 && following <= 160, `below the minimum it follows the pointer (${following})`);
    await page.mouse.move(60, 400); await settle();
    s = await state();
    assert.ok(s.collapsed && s.width === 0, 'past 80 px it snaps shut while the button is still down');
    await page.mouse.move(300, 400); await settle();
    s = await state();
    assert.ok(!s.collapsed && s.width >= 220, 'dragging back out reopens it under the pointer');
    await page.mouse.move(40, 400); await page.mouse.up(); await settle();
    s = await state();
    assert.ok(s.collapsed && s.width === 0, 'released past the snap point, it stays shut');
    assert.ok(s.handleVisible && s.handle >= 0 && s.handle <= 12, `a collapsed sidebar keeps a grab strip at the edge (${s.handle})`);

    await drag(s.handle, [100, 200, 300]);
    s = await state();
    assert.ok(!s.collapsed && s.width >= 290 && s.width <= 310, `dragging the edge strip opens it at the pointer (${s.width})`);

    await page.reload(); await page.waitForFunction(() => window.researchUI);
    s = await state();
    assert.ok(!s.collapsed && s.width >= 290 && s.width <= 310, 'the width survives a reload, with no slide from the default');

    await drag(s.handle, [200, 150]);
    s = await state();
    assert.ok(!s.collapsed && s.width === 220, `released below the minimum it springs back to 220 px (${s.width})`);

    await page.setViewportSize({ width: 600, height: 900 }); await settle();
    await page.click('#show-sidebar'); await settle();
    const open = await page.evaluate(() => document.querySelector('.app').classList.contains('mobile-sidebar-open'));
    assert.ok(open, 'the narrow layout opens the drawer');
    s = await state();
    assert.ok(s.handleVisible, 'the open drawer has its handle');
    await drag(s.handle, [s.handle - 60, s.handle - 160]);
    const closed = await page.evaluate(() => !document.querySelector('.app').classList.contains('mobile-sidebar-open'));
    assert.ok(closed, 'dragging the drawer edge left closes it');
  } finally { await browser.close(); server.close(); }
});
