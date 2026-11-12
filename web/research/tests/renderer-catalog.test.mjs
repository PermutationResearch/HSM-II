// The renderer catalog (ui/renderer-catalog.mjs) is generated from the renderers, so these tests hold it to the code
// without a browser: every renderer has exactly one entry, the written parts (ui/renderer-docs.mjs) match what was
// generated, visual examples pass the visualize_data validator, and the CLI and the ui_catalog tool return the same data.
// Whether each example still renders, and the measured fields and tokens, is checked in a browser by
// web/market-desk/tests/renderer-catalog-browser.test.mjs.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { RENDERER_DOCS } from '../ui/renderer-docs.mjs';
import { createUiCatalogTool, listRenderers, loadCatalog, main, showRenderer } from '../ui/catalog.mjs';
import { VISUAL_KINDS, validateVisual } from '../core/json-runtime/visual-catalog.mjs';
import { CARD_SOURCES } from '../core/research-cards.mjs';
import { groupOf } from '../core/tool-map.mjs';

const REBUILD = 'run node web/market-desk/scripts/research/build-renderer-catalog.mjs';
const chat = readFileSync(new URL('../ui/chat-workspace.js', import.meta.url), 'utf8');
const rendererKinds = () => {
  const body = /const RENDERERS=\{__proto__:null,([^}]*)\}/.exec(chat)?.[1];
  assert.ok(body, 'the RENDERERS map literal is where the catalog expects it in ui/chat-workspace.js');
  return body.split(',').map(pair => pair.split(':')[0].trim());
};
const visualKinds = VISUAL_KINDS;
const catalog = loadCatalog();
const byKind = new Map(catalog.renderers.map(r => [r.kind, r]));

test('every renderer has exactly one catalog entry, and every entry is a renderer', () => {
  const cards = rendererKinds(), kinds = [...cards, ...visualKinds];
  assert.equal(catalog.renderers.length, byKind.size, 'one entry per kind');
  for (const kind of cards) assert.equal(byKind.get(kind)?.family, 'card', `RENDERERS.${kind} has no catalog entry: add it to ui/renderer-docs.mjs and ${REBUILD}`);
  for (const kind of visualKinds) assert.equal(byKind.get(kind)?.family, 'visual', `visualize_data kind ${kind} has no catalog entry: ${REBUILD}`);
  for (const kind of byKind.keys()) assert.ok(kinds.includes(kind), `catalog entry ${kind} has no renderer: ${REBUILD}`);
  for (const kind of Object.keys(RENDERER_DOCS)) assert.ok(kinds.includes(kind), `ui/renderer-docs.mjs documents ${kind}, which has no renderer`);
});

test('the written parts match the generated catalog, and every entry is complete', () => {
  for (const entry of catalog.renderers) {
    const doc = RENDERER_DOCS[entry.kind];
    assert.ok(doc?.purpose, `${entry.kind} needs a purpose in ui/renderer-docs.mjs`);
    assert.equal(entry.purpose, doc.purpose, `${entry.kind}: purpose changed in renderer-docs.mjs; ${REBUILD}`);
    if (doc.example) assert.deepEqual(entry.example, doc.example, `${entry.kind}: example changed in renderer-docs.mjs; ${REBUILD}`);
    else assert.equal(entry.example_from, 'visual gallery', `${entry.kind} has no example in renderer-docs.mjs`);
    assert.ok(!/\n/.test(entry.purpose) && entry.purpose.length <= 140, `${entry.kind}: purpose is one line`);
    assert.equal(entry.example.kind, entry.kind, `${entry.kind}: example kind`);
    assert.ok(entry.fields.required.includes('kind'), `${entry.kind}: kind is always required`);
    assert.ok(entry.tokens.every(t => /^--vt-[a-z0-9-]+$/.test(t)), `${entry.kind}: tokens are --vt-* names`);
  }
});

test('visual examples are what visualize_data accepts', () => {
  for (const kind of visualKinds) assert.ok(validateVisual(byKind.get(kind).example), `${kind}: the example is rejected by the visualize_data validator`);
});

test('the research_card entry lists the card sources a spec can name', () => {
  const sources = byKind.get('research_card').sources;
  assert.deepEqual(sources.map(s => s.source).sort(), Object.keys(CARD_SOURCES).sort(), REBUILD);
  for (const s of sources) {
    assert.equal(s.tool, CARD_SOURCES[s.source].tool);
    assert.deepEqual(s.views, CARD_SOURCES[s.source].views);
  }
});

test('the CLI lists every kind and shows one entry; an unknown kind or bad usage fails', () => {
  const run = argv => { const out = [], err = []; const code = main(argv, s => out.push(s), s => err.push(s)); return { code, out: out.join('\n'), err: err.join('\n') }; };
  const list = run(['list']);
  assert.equal(list.code, 0);
  for (const kind of byKind.keys()) assert.match(list.out, new RegExp(`\\b${kind}\\b`), `list shows ${kind}`);
  const shown = run(['show', 'time_series', '--json']);
  assert.equal(shown.code, 0);
  assert.deepEqual(JSON.parse(shown.out), showRenderer('time_series'));
  assert.match(run(['show', 'kalshi']).out, /Required: kind/);
  const unknown = run(['show', 'kalshi_books']);
  assert.equal(unknown.code, 1);
  assert.match(unknown.err, /No renderer for kind "kalshi_books"\. Close: kalshi/);
  assert.equal(run(['frobnicate']).code, 2);
  const visual = JSON.parse(run(['list', '--family', 'visual', '--json']).out);
  assert.deepEqual(visual.renderers.map(r => r.kind).sort(), [...visualKinds].sort());
});

test('the CLI runs as a program', () => {
  const cli = fileURLToPath(new URL('../ui/catalog.mjs', import.meta.url));
  const shown = JSON.parse(execFileSync(process.execPath, [cli, 'show', 'data_grid', '--json'], { encoding: 'utf8' }));
  assert.equal(shown.entry.kind, 'data_grid');
  assert.ok(shown.entry.fields.required.includes('grid.columns'));
});

test('the ui_catalog tool returns the same data as the CLI but is not a model tool', () => {
  const tool = createUiCatalogTool();
  assert.equal(tool.annotations.readOnlyHint, true);
  assert.equal(groupOf('ui_catalog'), null, 'the model decides the cut; the renderer picks the kind, so no catalog tool rides in a group');
  const names = tool.handler({});
  assert.deepEqual([...names.kinds.card, ...names.kinds.visual].sort(), [...byKind.keys()].sort());
  assert.deepEqual(tool.handler({ kind: 'kalshi' }), showRenderer('kalshi'));
  assert.deepEqual(tool.handler({ family: 'visual' }), listRenderers({ family: 'visual' }));
  const funding = tool.handler({ query: 'funding' }).renderers;
  assert.ok(funding.length > 0 && funding.every(r => `${r.kind} ${r.purpose}`.toLowerCase().includes('funding')));
  assert.throws(() => tool.handler({ kind: 'nope' }), /No renderer for kind/);
  assert.throws(() => tool.handler({ family: 'charts' }), /family must be card or visual/);
});

// The chat draws a tool result with the renderer its top-level kind names, so every catalog answer is renderer_catalog
// and never the kind it describes: on 2026-11-08 ui_catalog({kind:'perp_funding'}) drew as "undefined · undefined funding now".
test('every ui_catalog answer is drawn by the catalog card, never as the payload card it describes', () => {
  const tool = createUiCatalogTool();
  for (const args of [{}, { family: 'card' }, { query: 'funding' }, ...[...byKind.keys()].map(kind => ({ kind }))]) {
    const result = tool.handler(args);
    assert.equal(result.kind, 'renderer_catalog', `ui_catalog(${JSON.stringify(args)}) is drawn as ${result.kind}`);
  }
  assert.equal(tool.handler({ kind: 'perp_funding' }).entry.kind, 'perp_funding');
});
