import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium, launchOptions } from './playwright-env.mjs';
import { createComposerCatalog } from '../research/composer-catalog.mjs';
import { createComposerReferences } from '../research/composer-references.mjs';
import { createComposerDiscovery } from '../research/composer-discovery.mjs';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';

const files = Object.fromEntries(await Promise.all([
  ['/', '../../research/ui/local-workspace.html', 'text/html'], ['/chat.js', '../../research/ui/chat-workspace.js', 'text/javascript'],
  ['/token-composer.js', '../../research/ui/token-composer.bundle.js', 'text/javascript'], ['/token-composer.css', '../../research/ui/token-composer.css', 'text/css'],
  ['/research-registry.js', '../../research/core/json-runtime/research-registry.bundle.js', 'text/javascript'],
].map(async ([url, path, type]) => [url, { body: await readFile(new URL(path, import.meta.url)), type }])));
const home = await mkdtemp(join(tmpdir(), 'composer-universal-')), evidence = createEvidenceStore({ home });
let writes = 0, reads = 0;
const sent = [];
const tools = [
  { name: 'inspect_orbit', description: 'Inspect an exact instrument from a newly registered provider.', annotations: { readOnlyHint: true },
    inputSchema: { type: 'object', properties: { asset: { type: 'string', minLength: 2 }, days: { type: 'integer', minimum: 1, maximum: 30 }, filters: { type: 'object', properties: { min: { type: 'number' } }, additionalProperties: false } }, required: ['asset'], additionalProperties: false },
    handler: async args => { reads++; return { kind: 'orbit', asset: args.asset, observed_at: 1800000000, price: 234, source: 'Fixture Orbit' }; } },
  { name: 'save_orbit_watch', description: 'Save a watch after the user sends the request.', inputSchema: { type: 'object', properties: { name: { type: 'string' } }, required: ['name'] }, handler: async () => { writes++; } },
  { name: 'search_polymarket', description: 'Find prediction contracts', annotations: { readOnlyHint: true }, inputSchema: { type: 'object' }, handler: async () => ({ source: 'Fixture Polymarket', observed_at: 1800000000,
    events: [{ title: 'Fed decision', markets: [{ question: 'Fed cuts rates in December?', resolution_rules: 'Official decision', outcomes: [{ token_id: '1234567890123', label: 'Yes', price: .42 }] }] }] }) },
];
const catalog = createComposerCatalog({ tools: () => tools, sources: [{ id: 'orbit', title: 'Orbit Research', tools: [{ name: 'inspect_orbit' }] }], playbooks: () => [],
  collections: () => [{ type: 'watch', id: 'watch-8', title: 'My funding watch', detail: 'Saved watch', read_only: true, action: { collection: 'local' } }] });
const resources = thread => thread === 'thread-a' ? [{ type: 'document', id: 'thread-a:7', title: 'Research memo.pdf', detail: 'Attached PDF' }] : [];
const discovery = createComposerDiscovery({ catalog, tools: () => tools, evidenceStore: evidence, resources,
  searchCompanies: async () => ({ source: 'Fixture symbol directory', instruments: [{ symbol: 'ORCL', name: 'Oracle Corporation', exchange: 'NYSE', instrument_type: 'EQUITY' }] }) });
const referencesFor = threadId => createComposerReferences({ catalog: { resolve: ref => discovery.resolve(ref, threadId) }, tools: () => tools, readOnlyTools: () => [], evidenceStore: evidence,
  readStored: async ({ item }) => item.kind === 'watch' ? { name: 'My funding watch', status: 'active', last_value: .01 }
    : item.kind === 'document' ? { name: 'Research memo.pdf', text: 'Retained memo context', source: 'User attachment' } : null });
const server = createServer(async (req, res) => {
  const json = (value, status = 200) => { res.writeHead(status, { 'content-type': 'application/json' }); res.end(JSON.stringify(value)); };
  if (req.url === '/composer-catalog') return json({ ...catalog.catalog(), playbooks: [] });
  if (req.url.startsWith('/composer-search?')) { const params = new URL(req.url, 'http://fixture').searchParams; return json(await discovery.search(params.get('q'), { threadId: params.get('thread_id') })); }
  if (req.url.startsWith('/composer-context?')) { const symbols = new URL(req.url, 'http://fixture').searchParams.get('symbols').split(','); return json({ companies: symbols.map(symbol => ({ symbol, name: symbol, price: null, latest_event: null, upcoming_event: null, chart: null })) }); }
  if (req.url === '/threads') return json({ threads: [], errors: [] });
  if (req.url === '/composer-preview' || req.url === '/ask') {
    let raw = ''; for await (const chunk of req) raw += chunk;
    try {
      const body = JSON.parse(raw), refs = referencesFor(body.thread_id);
      if (req.url === '/composer-preview') return json(await refs.preview(body));
      const resolved = await refs.resolveMany(body.composer_references); sent.push({ ...body, resolved });
      res.writeHead(200, { 'content-type': 'application/x-ndjson' }); return res.end('{"type":"answer","text":"Reference-aware answer."}\n{"type":"done"}\n');
    } catch (error) { return json({ error: error.message }, 400); }
  }
  const file = files[req.url]; if (!file) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { 'content-type': file.type, 'content-security-policy': "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'none'" }); res.end(file.body);
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
let browser;
try {
  browser = await chromium.launch(launchOptions({ headless: true }));
  for (const width of [1100, 390]) {
    const page = await browser.newPage({ viewport: { width, height: 900 } }); page.setDefaultTimeout(10000);
    const errors = []; page.on('pageerror', error => errors.push(error.message));
    const readsAtStart = reads;
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    const input = page.getByRole('textbox', { name: 'Research question', exact: true });
    const menu = page.locator('.token-menu'), panel = page.getByRole('region', { name: 'Research references before sending' });

    await input.fill('/inspect_orbit'); await menu.getByRole('option').first().waitFor(); await input.press('Enter');
    await panel.locator('.reference-options').waitFor();
    assert.equal(await panel.getByLabel('asset', { exact: false }).isVisible(), true, 'required schema parameters are directly available without opening optional settings');
    assert.equal(await panel.getByLabel('filters', { exact: false }).isVisible(), false, 'optional structured parameters stay collapsed');
    assert.equal(await panel.getByText('Identifier', { exact: true }).isVisible(), false, 'technical identifiers stay in Details');
    await panel.locator('.reference-options summary').click();
    assert.equal(reads, readsAtStart, 'selecting a capability does not perform a source read');
    await panel.getByLabel('asset', { exact: false }).fill('ORCL');
    await panel.getByLabel('filters', { exact: false }).fill('{');
    assert.equal(await page.getByRole('button', {name:'Send',exact:true}).isDisabled(), true, 'invalid structured parameters block sending');
    await panel.getByLabel('filters', { exact: false }).fill('{"min":3}');
    await panel.getByRole('button', { name: 'Load preview' }).click();
    try { await panel.locator('.reference-visual').getByText('234', { exact: true }).waitFor(); } catch(error) { console.log('Preview failure state:', await panel.innerText()); console.log('Selected state:', JSON.stringify(await page.evaluate(()=>window.researchTokenComposer.references()))); await page.screenshot({path:'/tmp/research-universal-failure.png'}); throw error; }
    await panel.locator('.reference-options summary').click();
    assert.equal(await panel.getByLabel('asset', { exact: false }).isVisible(), true);
    assert.equal(await panel.getByLabel('filters', { exact: false }).isVisible(), false);
    assert.equal(await panel.getByText('1800000000', {exact:true}).isVisible(), false, 'raw timestamps stay hidden');
    const firstReadCount = reads;
    await input.focus(); await input.press('End'); await input.pressSequentially(' with @saved: funding');
    await menu.getByRole('option', {name:/My funding watch/}).waitFor(); await input.press('Enter');
    await panel.locator('.reference-visual').getByText('active', {exact:true}).waitFor();
    await panel.getByRole('tab', {name:'inspect orbit',exact:true}).click();
    await panel.locator('.reference-visual').getByText('234', {exact:true}).waitFor();
    assert.equal(reads, firstReadCount, 'switching reference tabs reopens retained evidence without reading again');
    const beforeSendReads = reads;
    await input.focus(); await input.press('End'); await input.pressSequentially(' for this instrument');
    if (process.env.RESEARCH_UNIVERSAL_SCREENSHOT) await page.locator('.composer').screenshot({ path: `${process.env.RESEARCH_UNIVERSAL_SCREENSHOT}-read-${width}.png` });
    const originalQuestion = (await page.locator('#question').inputValue()).trim();
    await page.getByRole('button', { name: 'Send', exact: true }).click();
    await page.getByText('Reference-aware answer.', { exact: true }).waitFor();
    assert.equal(sent.at(-1).resolved[0].id, 'inspect_orbit');
    assert.deepEqual(sent.at(-1).resolved[0].arguments, { asset: 'ORCL', filters: { min: 3 } });
    assert.ok(sent.at(-1).resolved[0].evidence_id);
    assert.ok(sent.at(-1).resolved.some(item=>item.kind==='watch'&&item.id==='watch-8'), 'all selected objects reach the harness');
    assert.equal(reads, beforeSendReads, 'sending reuses retained reference evidence rather than repeating the read');
    assert.equal(sent.at(-1).question, originalQuestion, 'internal spaces and the original text are preserved');

    await input.fill('/save_orbit_watch'); await menu.getByRole('option').first().waitFor(); await input.press('Enter');
    await panel.getByText('Prepared for your question. This action has not been executed.', { exact: true }).waitFor();
    assert.equal(await panel.getByRole('button', { name: 'Load preview' }).count(), 0);
    assert.equal(writes, 0, 'write capabilities never run during composition');

    await input.fill('Review @saved: funding'); await menu.getByRole('option', { name: /My funding watch/ }).waitFor(); await input.press('Enter');
    await panel.locator('.reference-visual').getByText('active', { exact: true }).waitFor();
    assert.equal((await page.locator('#question').inputValue()).trimEnd(), 'Review My funding watch');

    await input.fill('Analyze @company: Oracle'); await menu.getByRole('option', { name: /Oracle Corporation/ }).waitFor(); await input.press('Enter');
    await page.locator('.company-pill[data-symbol=ORCL]').waitFor();
    assert.equal((await page.evaluate(() => window.researchTokenComposer.references()))[0].reference.id, 'ORCL', 'companies beyond the branding list retain canonical tickers');

    await input.fill('Analyze @polymarket: Fed'); await menu.getByRole('option', { name: /Fed cuts rates/ }).waitFor(); await input.press('Enter');
    await panel.getByText('42¢', { exact: true }).waitFor();
    assert.equal(await panel.locator('.research-data-tabs:visible').count(), 0, 'market metadata stays compact before exploration');
    assert.equal(await panel.getByText('1234567890123', { exact: true }).isVisible(), false, 'market preview shows the share price rather than the contract ID');
    if (process.env.RESEARCH_UNIVERSAL_SCREENSHOT) await page.locator('.composer').screenshot({ path: `${process.env.RESEARCH_UNIVERSAL_SCREENSHOT}-market-${width}.png` });
    const marketExplore = panel.getByRole('button', { name: 'Explore data', exact: true });
    await marketExplore.click();
    const marketDialog = page.getByRole('dialog'); await marketDialog.waitFor();
    assert.ok((await marketDialog.innerText()).includes('42¢'), 'market exploration preserves the source quote in cents');
    await page.keyboard.press('Escape'); await marketDialog.waitFor({ state: 'hidden' });
    await page.waitForFunction(node => node === document.activeElement, await marketExplore.elementHandle());
    assert.equal(await marketExplore.evaluate(node => node === document.activeElement), true);
    await panel.locator('.reference-result summary').click();
    await panel.getByText('1234567890123', { exact: true }).waitFor();
    assert.equal((await page.evaluate(() => window.researchTokenComposer.references()))[0].reference.kind, 'evidence');

    await input.fill('Read @source: Orbit'); await menu.getByRole('option', { name: /Orbit Research/ }).waitFor(); await input.press('Enter');
    await panel.getByText('Orbit Research', { exact: true }).first().waitFor();

    await page.evaluate(() => window.researchTokenComposer.setThread('thread-a'));
    await input.fill('Read @memo');
    try { await menu.getByRole('option', { name: /Research memo.pdf/ }).waitFor(); }
    catch (error) { console.log('Document search failure:', width, await page.locator('.composer').innerText(), await page.evaluate(() => window.researchTokenComposer.references())); throw error; }
    await input.press('Enter');
    await panel.locator('.reference-visual').getByText('Retained memo context', { exact: true }).waitFor();
    await input.fill('$ORCL'); await page.locator('.company-pill[data-symbol=ORCL]').waitFor();
    assert.equal((await page.locator('#question').inputValue()).trimEnd(), '$ORCL');
    await input.fill('$ORCL and $ORCL');
    await page.waitForFunction(()=>document.querySelectorAll('.company-pill[data-symbol=ORCL]').length===2);
    assert.equal((await page.evaluate(()=>window.researchTokenComposer.references())).length, 1, 'repeated mentions share one canonical reference');
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false);
    assert.deepEqual(errors, []);
    await page.close();
  }
  console.log('universal composer browser: registry capabilities, safe read/write previews, schema parameters, stable send refs, arbitrary companies, exact markets, saved objects, documents and sources passed at 1100px and 390px');
} finally { await browser?.close(); await new Promise(resolve => { server.close(resolve); server.closeAllConnections(); }); evidence.close(); await rm(home, { recursive: true, force: true }); }
