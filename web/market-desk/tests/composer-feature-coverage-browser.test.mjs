// Representative source-family acceptance, not a claim that every possible result
// from every registered tool was exercised. The separate production catalog audit
// inventories the full registry; these cases exercise its shared visual seams.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium, launchOptions } from './playwright-env.mjs';
import { createComposerCatalog } from '../research/composer-catalog.mjs';
import { createComposerReferences } from '../research/composer-references.mjs';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';
import { SOURCE_MANIFESTS } from '../../research/sources/index.mjs';
import { FEATURE_FIXTURES, AFTER_SEND_FIXTURES } from './composer-feature-coverage-fixtures.mjs';

const files = Object.fromEntries(await Promise.all([
  ['/', '../../research/ui/local-workspace.html', 'text/html'], ['/chat.js', '../../research/ui/chat-workspace.js', 'text/javascript'],
  ['/token-composer.js', '../../research/ui/token-composer.bundle.js', 'text/javascript'], ['/token-composer.css', '../../research/ui/token-composer.css', 'text/css'],
  ['/research-registry.js', '../../research/core/json-runtime/research-registry.bundle.js', 'text/javascript'],
  ['/mcp-app-host.js', '../../research/ui/mcp-app-host.bundle.js', 'text/javascript'], ['/views.js', '../../research/ui/local-workspace-views.js', 'text/javascript'],
  ['/fonts/ObelMono-VF.woff2', '../../research/ui/fonts/ObelMono-VF.woff2', 'font/woff2'],
].map(async ([url, path, type]) => [url, { type, body: await readFile(new URL(path, import.meta.url)) }])));
const home = await mkdtemp(join(tmpdir(), 'research-feature-coverage-'));
const evidence = createEvidenceStore({ home });
const retained = FEATURE_FIXTURES.map(feature => ({ ...feature,
  evidence_id: evidence.put({ tool: feature.tool, args: {}, payload: feature.payload, threadId: 'feature-fixtures' }),
}));
let writes = 0, failedReads = 0;
const tools = [
  { name: 'create_watch', description: 'Create a monitoring watch after the person sends a request.', annotations: { readOnlyHint: false },
    inputSchema: { type: 'object', properties: { name: { type: 'string' } }, required: ['name'] }, handler: async () => { writes++; } },
  { name: 'feature_unavailable_reader', description: 'Read the unavailable fixture provider.', annotations: { readOnlyHint: true },
    inputSchema: { type: 'object', properties: {}, additionalProperties: false }, handler: async () => { failedReads++; throw Error('Fixture provider unavailable'); } },
];
const catalog = createComposerCatalog({ tools: () => tools, sources: SOURCE_MANIFESTS, playbooks: () => [],
  collections: () => retained.map(feature => ({ type: 'evidence', id: feature.evidence_id, title: feature.label, detail: feature.shape, read_only: true })) });
const references = createComposerReferences({ catalog, tools: () => tools, evidenceStore: evidence });
const sent = [], failures = [];
const answerPayload = { kind: 'future_capability', source: 'Fixture newly registered capability · not live',
  rows: [{ strategy: 'Alpha', score: 4, samples: 22 }, { strategy: 'Beta', score: -1, samples: 15 }], result: { state: 'completed' } };
const server = createServer(async (req, res) => {
  const json = (value, status = 200) => { res.writeHead(status, { 'content-type': 'application/json' }); res.end(JSON.stringify(value)); };
  try {
    if (req.url === '/composer-catalog') return json({ ...catalog.catalog(), playbooks: [] });
    if (req.url.startsWith('/composer-search?')) return json(await catalog.search(new URL(req.url, 'http://fixture').searchParams.get('q'), { limit: 30 }));
    if (req.url.startsWith('/composer-context?')) return json({ companies: [] });
    if (req.url === '/threads') return json({ threads: [], errors: [] });
    if (req.url === '/desk-state') return json({});
    if (req.url.startsWith('/launcher?')) return json({ results: [], total: 0 });
    if (req.url === '/composer-preview' || req.url === '/ask') {
      let raw = ''; for await (const chunk of req) raw += chunk;
      const body = JSON.parse(raw);
      if (req.url === '/composer-preview') return json(await references.preview(body));
      sent.push({ ...body, resolved: await references.resolveMany(body.composer_references) });
      res.writeHead(200, { 'content-type': 'application/x-ndjson' });
      return res.end(JSON.stringify({ type: 'evidence', name: 'future_capability', data: answerPayload }) + '\n'
        + '{"type":"answer","text":"Fixture research response."}\n{"type":"done"}\n');
    }
    const file = files[req.url]; if (!file) { res.writeHead(404); return res.end(); }
    res.writeHead(200, { 'content-type': file.type,
      'content-security-policy': "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'none'" });
    res.end(file.body);
  } catch (error) { failures.push(error.message); json({ error: error.message }, 400); }
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const screenshots = new Set(['macro', 'fx', 'lending', 'book', 'calendar', 'study', 'document', 'watch']);
const selectedFamilies = process.env.RESEARCH_FEATURE_CASES?.split(',').filter(Boolean);
const selected = selectedFamilies ? retained.filter(feature => selectedFamilies.includes(feature.id)) : retained;
assert.ok(selected.length > 0, 'the selected feature coverage run must execute at least one case');
const accepted = [];
async function inspectViews(visual) {
  const tabs = visual.locator('.research-data-tabs [role=tab]');
  const names = await tabs.allTextContents();
  const initial = names.length ? await visual.locator('.research-data-tabs [aria-selected=true]').textContent() : null;
  const texts = []; let charts = 0, tables = 0, comparisons = 0;
  async function observe() {
    const more = visual.locator('.research-more-fields:not([open]) > summary');
    if (await more.count()) await more.click();
    texts.push((await visual.innerText()).replace(/\s+/g, ' '));
    charts = Math.max(charts, await visual.locator('.research-chart svg').count());
    tables = Math.max(tables, await visual.getByRole('table').count());
    comparisons = Math.max(comparisons, await visual.locator('.research-category-comparison').count());
    assert.equal(await visual.locator('pre:visible').count(), 0, 'each available view is readable without raw JSON');
    const opened = visual.locator('.research-more-fields[open] > summary');
    if (await opened.count()) await opened.click();
  }
  for (const name of names.length ? names : [null]) {
    if (name) await visual.getByRole('tab', { name, exact: true }).click();
    const selector = visual.getByRole('combobox', { name: 'Chart measure', exact: true }).or(visual.getByRole('combobox', { name: 'Record set', exact: true }));
    if (await selector.count()) {
      const original = await selector.inputValue(), options = await selector.locator('option').evaluateAll(nodes => nodes.map(node => node.value));
      for (const option of options) { await selector.selectOption(option); await observe(); }
      await selector.selectOption(original);
    } else await observe();
  }
  if (initial) await visual.getByRole('tab', { name: initial, exact: true }).click();
  return { text: texts.join(' '), charts, tables, comparisons };
}
let browser;
try {
  browser = await chromium.launch(launchOptions({ headless: true }));
  for (const width of [1100, 390]) {
    const page = await browser.newPage({ viewport: { width, height: 1000 } }); page.setDefaultTimeout(10000);
    const errors = [], external = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('request', request => { if (!request.url().startsWith(`http://127.0.0.1:${server.address().port}/`) && !request.url().startsWith('data:')) external.push(request.url()); });
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.getByRole('button', { name: 'Switch to light theme', exact: true }).click();
    const input = page.getByRole('textbox', { name: 'Research question', exact: true });
    const menu = page.locator('.token-menu'), panel = page.getByRole('region', { name: 'Research references before sending' });
    for (const feature of selected) {
      await input.fill(`Inspect @${feature.id}`);
      await menu.getByRole('option', { name: new RegExp(feature.label, 'i') }).click();
      const visual = panel.locator('.reference-visual');
      try { await visual.waitFor(); }
      catch (error) {
        console.error('Feature preview failed', JSON.stringify({ family: feature.id, width, panel: await panel.innerText(), backend: failures }));
        await page.screenshot({ path: join(tmpdir(), `research-feature-failure-${feature.id}-${width}.png`) });
        throw error;
      }
      assert.equal(await visual.locator('.research-data-tabs:visible').count(), 0, `${feature.id}/${width}: full data controls stay out of the compact preview`);
      assert.equal(await visual.locator('pre:visible').count(), 0, `${feature.id}/${width}: default context is readable without raw JSON`);
      assert.equal(await page.getByRole('dialog').count(), 0, 'exploration requires an explicit action');
      if (process.env.RESEARCH_FEATURE_SCREENSHOT_DIR && screenshots.has(feature.id)) await page.locator('.composer').screenshot({ path: join(process.env.RESEARCH_FEATURE_SCREENSHOT_DIR, `research-features-${feature.id}-${width}.png`) });
      const explore = panel.getByRole('button', { name: 'Explore data', exact: true });
      const compactText = await panel.innerText();
      if (feature.id === 'watch') assert.ok(!/1[,.]?795[,.]?046[,.]?[14]00/.test(compactText), 'watch sample timestamps are formatted dates rather than raw Unix seconds');
      assert.equal(await panel.locator('.reference-result').getAttribute('open'), null, 'reference metadata stays collapsed before exploration');
      await explore.click();
      const dialog = page.getByRole('dialog');
      await dialog.waitFor();
      const observed = await inspectViews(dialog), { text } = observed;
      assert.ok(compactText.includes(feature.payload.source), `${feature.id}/${width}: the compact preview names its retained source`);
      assert.ok(text.includes(feature.payload.source), `${feature.id}/${width}: the expanded dialog keeps its provider provenance accessible`);
      for (const fragment of feature.checks.text || []) assert.ok(text.toLowerCase().includes(fragment.toLowerCase()), `${feature.id}/${width} presents ${fragment}: ${text}`);
      for (const fragment of feature.checks.forbidden || []) assert.ok(!text.includes(fragment), `${feature.id}/${width} must not invent unit ${fragment}`);
      assert.equal(await dialog.locator('pre:visible').count(), 0, `${feature.id}/${width} is a visual presentation, not raw JSON`);
      if (feature.checks.chart) assert.ok(observed.charts > 0, `${feature.id}/${width} has a real timestamped chart`);
      if (feature.checks.noChart) assert.equal(observed.charts, 0, `${feature.id}/${width} does not invent a time axis`);
      if (feature.checks.table) assert.ok(observed.tables > 0, `${feature.id}/${width} exposes readable rows`);
      if (feature.checks.comparison) assert.ok(observed.comparisons > 0, `${feature.id}/${width} compares compatible observations`);
      if (feature.checks.percent) assert.ok(text.includes('%'), `${feature.id}/${width} labels rates as percentages`);
      if (feature.checks.empty) assert.match(text, /no (?:chartable |matching )?(?:observations|records|rows|data)|nothing to show/i, 'empty results explain the absence without invented observations');
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1), false, `${feature.id}/${width} does not overflow the page`);
      if (process.env.RESEARCH_FEATURE_SCREENSHOT_DIR && screenshots.has(feature.id)) await dialog.screenshot({ path: join(process.env.RESEARCH_FEATURE_SCREENSHOT_DIR, `research-features-${feature.id}-explore-${width}.png`) });
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'hidden' });
      await page.waitForFunction(node => node === document.activeElement, await explore.elementHandle());
      assert.equal(await explore.evaluate(node => node === document.activeElement), true, `${feature.id}/${width}: Escape returns focus to Explore data`);
      assert.equal(writes, 0, 'exploration does not execute a write');
      accepted.push({ family: feature.id, width, shape: feature.shape, charts: observed.charts, tables: observed.tables });
    }

    await input.fill('/create_watch'); await menu.getByRole('option').first().waitFor(); await input.press('Enter');
    await panel.getByText('Prepared for your question. This action has not been executed.', { exact: true }).waitFor();
    assert.equal(await panel.getByRole('button', { name: 'Load preview', exact: true }).count(), 0);
    assert.equal(writes, 0, 'mutations never run during composition');
    await input.fill('/feature_unavailable_reader'); await menu.getByRole('option').first().waitFor(); await input.press('Enter');
    await panel.getByRole('button', { name: 'Load preview', exact: true }).click();
    await panel.getByText('Preview unavailable. You can still ask Research about this.', { exact: true }).waitFor();
    assert.equal(writes, 0); assert.equal(failedReads, width === 1100 ? 1 : 2, 'the unavailable source was attempted only on explicit preview');

    // Exercise the answer stream and generic fallback through the actual chat.
    await input.fill('Explain the retained research snapshot.'); await page.getByRole('button', { name: 'Send', exact: true }).click();
    await page.getByText('Fixture research response.', { exact: true }).waitFor();
    // main's design shows a streamed result as a card in the conversation (no separate evidence pane).
    const streamed = page.locator('#messages .card', { hasText: 'Future capability' }).last(); await streamed.waitFor();
    assert.ok((await streamed.innerText()).includes('Alpha')); assert.ok((await streamed.innerText()).includes('Beta'));
    // main's shape view picks a chart for numeric rows and offers the table as a choice.
    await streamed.getByRole('button', { name: 'Table', exact: true }).click();
    assert.ok(await streamed.getByRole('table').count() > 0, 'new answer capabilities get a readable table without a dedicated renderer');
    assert.equal(await streamed.locator('pre:visible').count(), 0);

    // Public answer renderers mount the same chart, with source units intact.
    for (const feature of AFTER_SEND_FIXTURES) {
      const nodeId = `coverage-answer-${feature.id}`;
      await page.evaluate(({ payload, nodeId }) => { const node = window.researchUI.render(payload); node.id = nodeId; document.querySelector('#messages').append(node); }, { payload: feature.payload, nodeId });
      const graph = page.locator(`#${nodeId} .research-chart`); await graph.locator('svg').waitFor();
      assert.ok(await graph.getByRole('button', { name: '7D', exact: true }).count() > 0, 'answer graphs share period controls');
      const plot = graph.locator('.research-chart-plot'); await plot.focus(); await plot.press('Home');
      assert.deepEqual(await graph.locator('.research-chart-readout strong').allTextContents(), feature.first, `${feature.id}/${width}: first answer observations keep actual source units`);
      await plot.press('End'); assert.deepEqual(await graph.locator('.research-chart-readout strong').allTextContents(), feature.last);
      await page.evaluate(nodeId => { const node = document.getElementById(nodeId); node.remove(); document.querySelector('#messages').append(node); }, nodeId);
      await graph.locator('svg').waitFor(); assert.equal(await page.locator(`#${nodeId} .research-chart`).count(), 1, 'remove/reappend remounts one chart without leaking a second root');
    }
    assert.equal(await page.evaluate(() => window.researchResultGraphs.render({ kind: 'time_series', title: 'Undated observations', unit: 'USD', rows: [{ label: 'A', value: 1 }, { label: 'B', value: 2 }] })), null, 'undated result rows never gain invented timestamps');
    assert.equal(await page.evaluate(() => window.researchResultGraphs.render({ kind: 'area', title: 'Legacy area', unit: 'USD', rows: [{ at: 1795000000, value: 1 }, { at: 1795086400, value: 2 }] })), null, 'area retains the established registry renderer');
    await page.evaluate(() => {
      const node = window.researchResultGraphs.render({ kind: 'time_series', title: 'Follow-up preservation', unit: 'USD', partial: true,
        suggestions: ['Explain this retained series'], rows: [{ at: 1795000000, value: 1 }, { at: 1795086400, value: 2 }] });
      node.id = 'coverage-answer-followup'; document.querySelector('#messages').append(node);
    });
    await page.locator('#coverage-answer-followup').getByRole('button', { name: 'Explain this retained series', exact: true }).waitFor();
    await page.locator('#coverage-answer-followup').getByText('Receiving visual data…', { exact: true }).waitFor();
    assert.deepEqual(errors, []); assert.deepEqual(external, []); await page.close();
  }
  assert.equal(writes, 0); assert.deepEqual(failures, []); assert.equal(sent.length, 2);
  console.log(JSON.stringify({ check: 'composer feature-family browser coverage', accepted, answer_families: AFTER_SEND_FIXTURES.map(feature => feature.id), mutations_executed: writes, expected_failed_reads: failedReads, widths: [1100, 390], scope: 'Representative source-shaped contracts; full capability inventory is a separate production catalog audit.' }, null, 2));
} catch (error) { console.error('Browser acceptance failure:', error); throw error; } finally { await browser?.close(); await new Promise(resolve => { server.close(resolve); server.closeAllConnections(); }); evidence.close(); await rm(home, { recursive: true, force: true }); }
