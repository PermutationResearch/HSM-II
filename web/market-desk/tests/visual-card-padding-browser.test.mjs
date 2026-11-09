// The sandboxed HTML card under a visual theme (2026-11-08, owner: "fix how it's so close to the side"): the theme gives
// it a background box, so its title and content sit inside the box with the themed cards' padding, and its caption
// lines up with its content. Through the real chat client, its visual gallery and the workspace stylesheet.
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
  if (req.url.startsWith('/pdf')) { res.statusCode = 404; return res.end(); }
  res.setHeader('Content-Type', 'text/html'); res.end(html);
});

test('the HTML card keeps its content inside its box under a visual theme, and is flat in light mode', { timeout: 60_000 }, async () => {
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  const browser = await chromium.launch(launchOptions());
  try {
    const page = await browser.newPage({ viewport: { width: 1000, height: 1200 } }); page.setDefaultTimeout(8000);
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.waitForFunction(() => window.researchUI);
    await page.fill('#question', 'Show visual examples'); await page.press('#question', 'Enter');
    await page.waitForSelector('.visual-card');
    const box = await page.evaluate(() => {
      document.documentElement.dataset.visualTheme = 'fixture'; document.documentElement.style.setProperty('--vt-bg', '#121620');
      const card = document.querySelector('.visual-card'), r = el => el.getBoundingClientRect(), c = r(card);
      const left = el => Math.round(r(el).left - c.left), right = el => Math.round(c.right - r(el).right);
      return { background: getComputedStyle(card).backgroundColor, title: left(card.querySelector('.visual-title')), frame: left(card.querySelector('iframe')), frameRight: right(card.querySelector('iframe')), note: left(card.querySelector('.visual-note')) };
    });
    assert.notEqual(box.background, 'rgba(0, 0, 0, 0)', 'the theme draws the card as a box');
    assert.equal(box.title, 14, 'the title sits inside the box');
    assert.equal(box.frame, 14, 'the content sits inside the box');
    assert.ok(box.frameRight >= 14, `the content keeps clear of the right edge (${box.frameRight} px)`);
    assert.equal(box.note, box.frame, 'the caption lines up with the content');

    // The app's light mode with Desk visuals: like the other Desk cards there, the HTML card is flat, with no box behind
    // its frame (it used to be a white rectangle), and its content lines up under its title.
    const light = await page.evaluate(() => {
      delete document.documentElement.dataset.visualTheme; document.documentElement.style.removeProperty('--vt-bg'); document.documentElement.dataset.theme = 'light';
      const card = document.querySelector('.visual-card'), frame = card.querySelector('iframe'), r = el => el.getBoundingClientRect();
      return { card: getComputedStyle(card).backgroundColor, frame: getComputedStyle(frame).backgroundColor, title: Math.round(r(card.querySelector('.visual-title')).left), content: Math.round(r(frame).left) };
    });
    assert.equal(light.card, 'rgba(0, 0, 0, 0)', 'in light mode the card is flat, like the other Desk cards');
    assert.equal(light.frame, 'rgba(0, 0, 0, 0)', 'and nothing paints a box behind the frame');
    assert.equal(light.content, light.title, 'the content lines up under the title');
  } finally { await browser.close(); server.close(); }
});
