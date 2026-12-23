// The private-chat composer and reply actions (2026-11-21): the attach pill and the send button sit in the field's
// bottom row under the textarea, the hint strip with the input-usage ring is the box's top row, the suggestions are
// below the box, and each finished answer has Copy and Ask again before the thumbs. Compare in the Tools menu is a
// custom select over the native one. Ask again shows only on the latest
// turn and only while nothing runs; it asks the same question as a new turn. Fixture server; real chat client.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const registry = await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js', import.meta.url), 'utf8');
const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const chat = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const asked = [];
let hold = null;
const server = createServer(async (req, res) => {
  if (req.url === '/research-registry.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(registry); }
  if (req.url === '/mcp-app-host.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(''); }
  if (req.url === '/chat.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(chat); }
  if (req.url === '/threads') return res.end('{"threads":[]}');
  if (req.url === '/ask') {
    let body = ''; for await (const part of req) body += part;
    asked.push(JSON.parse(body).question);
    const n = asked.length;
    res.writeHead(200, { 'content-type': 'application/x-ndjson' });
    res.write(`${JSON.stringify({ type: 'trace', id: `trace-${n}` })}\n`);
    if (n === 2 && hold) await hold.promise;
    return res.end([{ type: 'answer', text: `Funding answer ${n}.` }, { type: 'done', status: 'finished' }].map(e => `${JSON.stringify(e)}\n`).join(''));
  }
  if (!req.url.endsWith('/')) { res.statusCode = 404; return res.end(); }
  res.setHeader('Content-Type', 'text/html'); res.end(html);
});

const box = locator => locator.evaluate(node => { const r = node.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height, right: r.right, bottom: r.bottom }; });

test('the composer has the private-chat layout and each answer can be copied or asked again', { timeout: 60_000 }, async () => {
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  const browser = await chromium.launch(launchOptions());
  try {
    const context = await browser.newContext({ viewport: { width: 1200, height: 900 } });
    await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: `http://127.0.0.1:${server.address().port}` });
    const page = await context.newPage(); page.setDefaultTimeout(8000);
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.waitForFunction(() => window.researchUI);

    // Layout, on the empty chat.
    const composer = await box(page.locator('.composer'));
    const strip = page.locator('.composer > .composer-strip');
    assert.equal(await strip.count(), 1, 'the hint strip is the box\'s top row');
    assert.equal(await page.locator('.composer-strip #context-usage').count(), 1, 'the input-usage element lives in the strip');
    const hint = await box(page.locator('.composer-strip #composer-hint')), usage = await box(page.locator('.composer-strip #context-usage'));
    assert.ok(usage.x > hint.x + hint.w - 1 && usage.right <= composer.right, `usage sits to the right of the hint (${usage.x} vs ${hint.x + hint.w})`);
    assert.ok(composer.w <= 760.5 && composer.w > 600, `the box is at most 760px wide (${composer.w})`);
    assert.equal(await page.locator('.composer').evaluate(n => getComputedStyle(n).borderRadius), '16px');
    assert.equal(await page.locator('#ask').evaluate(n => getComputedStyle(n).borderRadius), '12px');
    const field = await box(page.locator('#ask')), area = await box(page.locator('#question'));
    const actions = page.locator('#ask > .form-actions');
    assert.equal(await actions.locator('#attach-pdf').count(), 1, 'the attach pill is in the field\'s bottom row');
    assert.equal(await actions.locator('#send').count(), 1, 'send is in the field\'s bottom row');
    assert.equal(await actions.locator('#stop-research').count(), 1, 'stop is in the field\'s bottom row');
    const row = await box(actions), attach = await box(page.locator('#attach-pdf')), send = await box(page.locator('#send'));
    assert.ok(row.y >= area.bottom - 1, 'the bottom row is below the textarea');
    assert.ok(attach.x < send.x && attach.right <= field.x + field.w / 2, 'attach is on the left, send on the right');
    assert.ok(send.right <= field.right && send.bottom <= field.bottom, 'send is inside the field');
    assert.deepEqual([Math.round(send.w), Math.round(send.h)], [32, 32], 'send is a 32px square');
    assert.equal(Math.round(attach.h), 30, 'attach is a 30px pill');
    assert.equal(await page.locator('#attach-pdf').evaluate(n => getComputedStyle(n).borderRadius), '999px');
    assert.equal((await page.locator('#attach-pdf').innerText()).trim(), 'Attach', 'the pill says Attach');
    const suggestions = await box(page.locator('#suggestions'));
    assert.equal(await page.locator('.composer #suggestions').count(), 0, 'suggestions are not inside the box');
    assert.ok(suggestions.y >= composer.bottom + 15, `suggestions sit 16px below the box (${suggestions.y - composer.bottom})`);
    const pill = await box(page.locator('#suggestions button').first());
    assert.equal(Math.round(pill.h), 32, 'a suggestion is a 32px pill');

    // A question, its answer, and the reply actions.
    await page.fill('#question', 'funding'); await page.press('#question', 'Enter');
    await page.waitForSelector('.answer');
    assert.equal(await page.locator('#suggestions').isHidden(), true, 'suggestions hide once the chat has a turn');
    await page.waitForSelector('.reply-again:not([hidden])');
    const order = await page.locator('.answer-feedback').first().evaluate(row => [...row.children].map(n => n.getAttribute('aria-label')));
    assert.deepEqual(order.slice(0, 4), ['Copy', 'Ask again', 'Helpful', 'Not helpful'], `Copy and Ask again come before the thumbs (${order})`);
    const buttonBox = await box(page.getByRole('button', { name: 'Copy', exact: true }));
    assert.deepEqual([Math.round(buttonBox.w), Math.round(buttonBox.h)], [32, 32], 'reply actions are 32px squares');

    await page.getByRole('button', { name: 'Copy', exact: true }).click();
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), 'Funding answer 1.', 'Copy puts the answer text on the clipboard');
    await page.waitForSelector('.reply-copy.copied');
    await page.waitForFunction(() => !document.querySelector('.reply-copy.copied'), null, { timeout: 4000 });

    // Ask again: a new turn with the same question; the button waits while the new turn runs and moves to the latest turn.
    hold = Promise.withResolvers();
    await page.getByRole('button', { name: 'Ask again', exact: true }).click();
    await page.waitForFunction(() => document.querySelectorAll('.user-turn').length === 2);
    assert.deepEqual(asked, ['funding', 'funding'], 'it asks the same question again');
    assert.equal(await page.locator('.reply-again:visible').count(), 0, 'no Ask again while a turn is running');
    hold.resolve();
    await page.getByText('Funding answer 2.').waitFor();
    await page.waitForSelector('.reply-again:not([hidden])');
    assert.equal(await page.locator('.reply-again:visible').count(), 1, 'one Ask again, on the latest turn only');
    assert.equal(await page.locator('.reply-again').count(), 2, 'both answers have the button; the older one is hidden');
    assert.equal(await page.locator('.answer').count(), 2, 'the second answer is a new turn, not a replacement');

    // Compare, in the Tools menu, is a Kokonut-style select over the native one, which stays the source of truth.
    await page.locator('.workspace-menu > summary').click();
    const trigger = page.locator('.comparison-controls .pick-trigger');
    await trigger.click();
    assert.equal(await trigger.getAttribute('aria-expanded'), 'true', 'the Compare list opens');
    assert.equal(await page.getByRole('option', { name: 'Model A' }).isDisabled(), true, 'the current model cannot be its own comparison');
    await page.getByRole('option', { name: 'Model B' }).click();
    assert.equal(await page.locator('#comparison-provider').inputValue(), 'claude', 'choosing an option sets the native select');
    assert.equal((await trigger.textContent()).trim(), 'Model B', 'the trigger shows the choice');
    assert.equal(await page.locator('#compare-options').isHidden(), true, 'the list closes after a choice');
    await trigger.click();
    await page.keyboard.press('Escape');
    assert.equal(await page.locator('#compare-options').isHidden(), true, 'Escape closes the list');
  } finally { await browser.close(); server.close(); }
});
