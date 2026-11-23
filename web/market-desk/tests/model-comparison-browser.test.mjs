import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium } from '../../company-console/node_modules/playwright/index.mjs';

test('comparison controls send selected providers and display independent results', async t => {
  const html = await readFile(new URL('../../research/ui/local-workspace.html', import.meta.url));
  const script = await readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url));
  let sent;
  const server = createServer(async (req, res) => {
    if (req.url === '/chat.js') return res.writeHead(200, { 'content-type': 'text/javascript' }).end(script);
    if (req.url === '/threads') return res.end('{"threads":[],"errors":[]}');
    if (req.url === '/ask') {
      let body = ''; for await (const chunk of req) body += chunk; sent = JSON.parse(body);
      if (sent.require_verified) return res.writeHead(400, { 'content-type': 'application/json' }).end(JSON.stringify({ error: 'Every selected provider must support verified confidential transport' }));
      const payload = { kind: 'model_comparison', results: [{ id: 'codex', status: 'answered', answer: 'First perspective', attestation: { status: 'verified', scope: 'workload', transport: 'encrypted-to-attested-workload', releaseDigest: 'sha256:example', verifiedAt: '2026-11-14T00:00:00Z' } }, { id: 'claude', status: 'answered', answer: 'Second perspective', attestation: { status: 'verified', scope: 'router', transport: 'encrypted-to-attested-workload' } }], synthesis: { status: 'answered', provider: 'codex', answer: 'Shared uncertainty' }, inspection: { status: 'not_requested' }, reputation: { status: 'available', subject: 'tool:example:search:v1', score: -20, confidence: 0.3, evidenceStatus: 'thin_file', modelVersion: 'v1' }, note: 'Unverified model opinions.' };
      return res.end([JSON.stringify({ type: 'evidence', name: 'compare_models', data: payload }), JSON.stringify({ type: 'answer', text: 'Comparison complete.' }), JSON.stringify({ type: 'done' })].join('\n') + '\n');
    }
    if (req.url === '/') return res.writeHead(200, { 'content-type': 'text/html' }).end(html);
    res.writeHead(404).end();
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise(resolve => { server.closeAllConnections(); server.close(resolve); }));
  const browser = await chromium.launch({ headless: true, executablePath: process.env.CHROME_BIN || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research tools', { exact: true }).click();
  // The provider picker is a button and listbox over a hidden select (2026-11-22); choose through what a person clicks.
  await page.getByRole('button', { name: 'Compare with another provider' }).click();
  const claude = (await page.locator('#comparison-provider option[value="claude"]').textContent()).trim();
  await page.getByRole('listbox', { name: 'Compare with another provider' }).getByRole('option', { name: claude, exact: true }).click();
  assert.equal(await page.locator('#comparison-provider').inputValue(), 'claude', 'the picker sets the comparison provider');
  await page.getByLabel('Sentinel reputation subject').fill('tool:example:search:v1');
  await page.getByLabel('Research question').fill('What is the outlook?');
  await page.getByRole('button', { name: 'Send' }).click();

  await page.getByText('First perspective').waitFor();
  assert.equal(sent.provider, 'codex');
  assert.equal(sent.compare_provider, 'claude');
  assert.equal(sent.require_verified, false);
  assert.equal(sent.reputation_subject, 'tool:example:search:v1');
  assert.equal(await page.getByText('Second perspective').count(), 1);
  assert.equal(await page.getByText('Shared uncertainty').count(), 1);
  assert.equal(await page.getByText('Unverified model opinions.').count(), 1);
  assert.equal(await page.getByText('Verified workload transport', { exact: true }).count(), 1);
  assert.equal(await page.getByText('Release: sha256:example', { exact: true }).count(), 1);
  assert.equal(await page.getByText('Verified at: 2026-11-14T00:00:00Z', { exact: true }).count(), 1);
  assert.equal(await page.getByText('Verified router transport', { exact: true }).count(), 0, 'mismatched receipts must not appear verified');
  assert.equal(await page.getByText(/evidence thin_file/).count(), 1);
  await page.getByLabel('Research tools', { exact: true }).click();
  await page.getByLabel('Require verified hardware transport').check();
  assert.equal(await page.getByText(/Requests are refused unless both routes are configured/).count(), 1);
  await page.getByLabel('Research question').fill('A second synthetic question');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await page.getByText(/Every selected provider must support verified confidential transport/).waitFor();
  assert.equal(sent.require_verified, true);
});
