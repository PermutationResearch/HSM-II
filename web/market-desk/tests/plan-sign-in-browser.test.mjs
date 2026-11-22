// Connect a plan from the page (owner, 2026-11-22: "clicking on a button … opens the thing of Claude or Codex so people
// can connect, and then it remembers this account"). Each installed plan app has a Connect button; Claude's row takes the
// code its sign-in page shows and keeps a refusal on screen; Codex's row updates by itself once its sign-in comes back;
// the dialog then names the connected account. The plans sit inside the dialog's padding, not against its edge.
// Fixture server standing in for the desk's /sign-in and provider status; real client.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';

const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8');
const chat = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8');
const registry = await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js', import.meta.url), 'utf8');
const LINKS = { codex: 'https://auth.example.test/oauth/authorize?client=codex', claude: 'https://claude.example.test/oauth/authorize?client=claude' };
const plan = { codex: { ready: false, pending: null, account: null, polls: 0 }, claude: { ready: false, pending: null, account: null } };
const calls = [];
const status = () => {
  // Codex's browser step "comes back" on the second status read after it started.
  if (plan.codex.pending && ++plan.codex.polls >= 2) Object.assign(plan.codex, { ready: true, pending: null, account: { plan: 'ChatGPT' } });
  return { default: 'codex', providers: [
    ...['codex', 'claude'].map(id => ({ id, label: id === 'codex' ? 'Codex' : 'Claude', kind: 'subscription', ready: plan[id].ready, ...(plan[id].ready ? {} : { why: 'Not signed in' }),
      sign_in: { command: id === 'codex' ? 'codex login' : 'claude auth login', installed: true, ...(plan[id].pending ? { pending: plan[id].pending } : {}), ...(plan[id].account ? { account: plan[id].account } : {}) } })),
    { id: 'anthropic', label: 'Claude API', kind: 'api', ready: false, why: 'Needs a key', key: 'none', fields: {} }] };
};
const server = createServer(async (req, res) => {
  const json = (v, code = 200) => { res.statusCode = code; res.setHeader('content-type', 'application/json'); res.end(JSON.stringify(v)); };
  if (req.url === '/chat.js') { res.setHeader('content-type', 'text/javascript'); return res.end(chat); }
  if (req.url === '/research-registry.js') { res.setHeader('content-type', 'text/javascript'); return res.end(registry); }
  if (req.url === '/mcp-app-host.js') { res.setHeader('content-type', 'text/javascript'); return res.end(''); }
  if (req.url === '/threads') return json({ threads: [], errors: [] });
  if (req.url.startsWith('/provider-status')) return json(status());
  if (req.url === '/sign-in') {
    let b = ''; for await (const c of req) b += c; const body = JSON.parse(b), p = plan[body.provider]; calls.push(body);
    if (body.action === 'cancel') { p.pending = null; return json({ cancelled: true, ready: p.ready }); }
    if (body.action === 'code') {
      p.pending = null;
      if (body.code !== 'good#state') return json({ finished: true, ok: false, message: 'Login failed: Request failed with status code 400', ready: false });
      Object.assign(p, { ready: true, account: { email: 'owner@example.test', plan: 'max' } });
      return json({ finished: true, ok: true, message: 'Signed in', ready: true });
    }
    p.pending = { url: LINKS[body.provider], needs_code: body.provider === 'claude' };
    return json({ ...p.pending, ready: false });
  }
  if (req.url === '/' || req.url.startsWith('/?')) { res.writeHead(200, { 'content-type': 'text/html' }); return res.end(html); }
  json({});
});
await new Promise(r => server.listen(0, '127.0.0.1', r)); let browser;
try {
  browser = await chromium.launch(launchOptions({ headless: true }));
  const page = await (await browser.newContext({ viewport: { width: 1100, height: 900 } })).newPage(); page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const panel = page.getByRole('region', { name: 'Connect a model' });
  await panel.waitFor();
  const claudeRow = () => page.locator('#connect-model .plan-row[data-provider="claude"]');

  // Claude: Connect, the sign-in page's link, a bad code stays visible, then the right code connects.
  await panel.getByRole('button', { name: 'Connect Claude' }).click();
  const link = claudeRow().getByRole('link', { name: 'Open the sign-in page' });
  await link.waitFor();
  assert.equal(await link.getAttribute('href'), LINKS.claude);
  assert.equal(await link.getAttribute('target'), '_blank');
  await claudeRow().getByRole('textbox', { name: 'Claude sign-in code' }).fill('wrong');
  await claudeRow().getByRole('button', { name: 'Finish' }).click();
  await claudeRow().getByRole('button', { name: 'Connect Claude' }).waitFor();
  assert.match(await claudeRow().innerText(), /Login failed: Request failed with status code 400/, 'a refused code is still on screen after the row resets');
  await claudeRow().getByRole('button', { name: 'Connect Claude' }).click();
  await claudeRow().getByRole('textbox', { name: 'Claude sign-in code' }).fill('good#state');
  await claudeRow().getByRole('button', { name: 'Finish' }).click();
  await panel.waitFor({ state: 'detached' });
  assert.deepEqual(calls.filter(c => c.provider === 'claude').map(c => c.action ?? 'start'), ['start', 'code', 'start', 'code']);

  // The dialog remembers who is connected, and Codex connects without a check-again click.
  await page.locator('#provider-trigger').click();
  await page.getByRole('button', { name: 'Connect a model…' }).click();
  const dialog = page.getByRole('dialog', { name: 'Connect a model' });
  await dialog.waitFor();
  const row = id => dialog.locator(`.plan-row[data-provider="${id}"]`);
  assert.match(await row('claude').innerText(), /Connected as owner@example\.test · Max/);
  await row('codex').getByRole('button', { name: 'Connect Codex' }).click();
  await row('codex').getByText('Finish signing in on the page that opened').waitFor();
  assert.equal(await row('codex').getByRole('link', { name: 'Open the sign-in page' }).getAttribute('href'), LINKS.codex);
  await row('codex').getByText('Connected · ChatGPT').waitFor();

  // The plans sit inside the dialog's padding.
  const gap = await page.evaluate(() => { const panel = document.querySelector('.provider-keys-panel').getBoundingClientRect(), list = document.querySelector('.provider-keys-panel .sign-in-list').getBoundingClientRect(); return Math.round(list.left - panel.left); });
  assert.ok(gap >= 12, `the plans are ${gap}px from the dialog's edge`);
  console.log('plans: Connect opens each app\'s sign-in, Claude takes its code, Codex updates by itself, and the dialog names who is connected');
} finally { await browser?.close(); server.close(); }
