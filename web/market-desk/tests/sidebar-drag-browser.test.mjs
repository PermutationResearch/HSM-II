// The sidebar edge (2026-11-09, owner: "drag the sidebar edge until it automatically collapses when dragged to the left",
// then "redo it, no bugs"). With the real client and stylesheet and a real mouse: the edge follows the pointer down to
// 220 px and holds there with its contents visible; past 110 px it collapses at once, with no animation behind the
// pointer; it reopens only past 130 px, so jitter at the threshold cannot flicker; collapse and reopen animate; a
// collapsed sidebar is fully closed (no handle or resize cursor at the edge) and reopens from the header button; a lost
// window focus ends a drag; the width and state survive a reload; in the narrow layout dragging the drawer's edge closes it.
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

test('the sidebar edge resizes, holds at the minimum, collapses smoothly and fully past half of it without flicker', { timeout: 60_000 }, async () => {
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

    // Hold, then collapse at once, then no flicker around the threshold.
    await drag(s.handle, [300, 200, 150], { release: false });
    s = await state();
    assert.equal(s.width, 220, 'below the minimum it holds at 220 px');
    assert.ok(await page.evaluate(() => getComputedStyle(document.querySelector('.brand')).visibility === 'visible' && getComputedStyle(document.querySelector('#threads')).visibility === 'visible'), 'its contents stay visible while held');
    await page.mouse.move(100, 400);
    const crossing = await page.evaluate(() => ({ collapsed: document.querySelector('.app').classList.contains('sidebar-collapsed'), animating: document.querySelector('.app').classList.contains('sidebar-animating'), duration: getComputedStyle(document.querySelector('#research-sidebar')).transitionDuration }));
    assert.ok(crossing.collapsed && crossing.animating && /0\.2s/.test(crossing.duration), `past 110 px it collapses with an animation (${JSON.stringify(crossing)})`);
    await settle();
    assert.equal((await state()).width, 0, 'and ends fully closed');
    const flips = await page.evaluate(() => { let n = 0; const app = document.querySelector('.app'), seen = { v: app.classList.contains('sidebar-collapsed') }; new MutationObserver(() => { const v = app.classList.contains('sidebar-collapsed'); if (v !== seen.v) { n++; seen.v = v; } }).observe(app, { attributes: true }); window.__flips = () => n; return 0; });
    for (const x of [112, 105, 118, 108, 125, 111, 128]) await page.mouse.move(x, 400);
    assert.equal(await page.evaluate(() => window.__flips()), flips, 'jitter between 105 and 128 px never reopens it');
    await page.mouse.move(140, 400); await settle();
    s = await state();
    assert.ok(!s.collapsed && s.width === 220, `past 130 px it reopens at 220 px (${s.width})`);
    await page.mouse.move(40, 400); await page.mouse.up(); await settle();
    const shut = await page.evaluate(() => { const at = document.elementFromPoint(4, 400); return { width: Math.round(document.querySelector('#research-sidebar').getBoundingClientRect().width), collapsed: document.querySelector('.app').classList.contains('sidebar-collapsed'), resizing: document.querySelector('.app').classList.contains('is-resizing'), handle: getComputedStyle(document.querySelector('#sidebar-resize')).display, cursor: getComputedStyle(at).cursor, at: at.id || at.className }; });
    assert.ok(shut.collapsed && shut.width === 0 && shut.handle === 'none', `released collapsed, it is fully shut with no handle at the edge (${JSON.stringify(shut)})`);
    assert.ok(!shut.resizing && shut.cursor !== 'col-resize', `and the resize cursor does not stick at the edge (${shut.cursor} on ${shut.at})`);

    await page.click('#show-sidebar'); await settle();
    s = await state();
    assert.ok(!s.collapsed && s.width === 352, `the header button reopens it at the width it had before the collapse (${s.width})`);
    await drag(s.handle, [s.handle - 26, s.handle - 52]);
    s = await state();
    assert.equal(s.width, 300, 'and the edge resizes it again');

    await page.reload(); await page.waitForFunction(() => window.researchUI);
    s = await state();
    assert.ok(!s.collapsed && s.width === 300, 'the width survives a reload, with no slide from the default');

    await drag(s.handle, [200, 150]);
    s = await state();
    assert.ok(!s.collapsed && s.width === 220, `released below the minimum it rests at 220 px (${s.width})`);

    // A lost window focus ends a drag, so the resize cursor cannot stick.
    await page.mouse.move(s.handle, 400); await page.mouse.down(); await page.mouse.move(s.handle + 30, 400);
    await page.evaluate(() => window.dispatchEvent(new Event('blur')));
    assert.equal(await page.evaluate(() => document.querySelector('.app').classList.contains('is-resizing')), false, 'a lost window focus ends the drag');
    await page.mouse.up(); await settle();
    s = await state();

    // Nothing in the page can take the pointer during a drag.
    await page.mouse.move(s.handle, 400); await page.mouse.down(); await page.mouse.move(s.handle + 20, 400);
    assert.ok(await page.evaluate(() => { const f = document.createElement('iframe'); document.querySelector('.main').append(f); const none = getComputedStyle(f).pointerEvents === 'none'; f.remove(); return none && getComputedStyle(document.querySelector('.main')).userSelect === 'none'; }), 'frames are inert and no text is selected while dragging');
    await page.mouse.up(); await settle();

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
