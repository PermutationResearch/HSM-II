// The research package's lines (web/research/AGENTS.md, brief §10): nothing in it reaches outside web/research/,
// a source is one folder with a manifest and a Node-only module that imports no other source, sources stay small,
// no captures or Python ship in it, and the generated source index matches the manifests.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync, statSync, existsSync } from 'node:fs';
import { join, dirname, resolve, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { readManifests, renderIndex } from '../core/build-source-index.mjs';

const PKG = fileURLToPath(new URL('../', import.meta.url));
const walk = d => readdirSync(d, { withFileTypes: true }).flatMap(e => e.name === 'node_modules' ? [] : e.isDirectory() ? walk(join(d, e.name)) : [join(d, e.name)]);
const files = walk(PKG);
const code = files.filter(f => /\.(m?js)$/.test(f) && !/\.bundle\.js$/.test(f));
const relSpecs = src => [...src.matchAll(/(?:\bfrom\s*|\bimport\s*\(\s*|new URL\(\s*)['"`](\.{1,2}\/[^'"`$]*)['"`]/g)].map(m => m[1]);
const bareSpecs = src => [...src.matchAll(/(?:\bfrom\s*|\bimport\s*\(\s*)['"]([^'"./][^'"]*)['"]/g)].map(m => m[1]).filter(s => !s.startsWith('node:') && /^(@[\w.-]+\/)?[\w.-]+(\/[\w./-]+)?$/.test(s));

test('nothing in the package reaches outside web/research/', () => {
  const outside = [];
  for (const f of code) for (const s of relSpecs(readFileSync(f, 'utf8'))) {
    const target = resolve(dirname(f), s);
    if (!(target + '/').startsWith(PKG)) outside.push(`${relative(PKG, f)} -> ${s}`);
  }
  assert.deepEqual(outside, [], 'pass the host capability in as an argument instead');
});

test('core and the model providers have no package imports outside the visual catalog, and the Claude SDK stays optional', () => {
  const found = code.filter(f => (f.startsWith(join(PKG, 'core/')) && !f.includes('/json-runtime/')) || f.startsWith(join(PKG, 'models/')))
    .flatMap(f => bareSpecs(readFileSync(f, 'utf8')).map(s => `${relative(PKG, f)}: ${s}`));
  assert.deepEqual(found, ['models/providers.mjs: @anthropic-ai/sdk'], 'core and models use Node built-ins; dependencies belong to json-runtime/');
  assert.match(readFileSync(join(PKG, 'models/providers.mjs'), 'utf8'), /loadAnthropic = \(\) => import\('@anthropic-ai\/sdk'\)/, 'the SDK is loaded only when the anthropic provider is used');
});

test('a source is one folder: manifest, a Node-only module beside it, under 20 KB, importing no other source', () => {
  const dir = join(PKG, 'sources'), ids = readdirSync(dir).filter(d => statSync(join(dir, d)).isDirectory());
  assert.ok(ids.length >= 20, `only ${ids.length} source folders`);
  for (const id of ids) {
    const m = JSON.parse(readFileSync(join(dir, id, 'manifest.json'), 'utf8'));
    assert.match(m.module, /^\.\/[\w.-]+\.mjs$/, `${id}: the module sits beside its manifest`);
    const mod = join(dir, id, m.module);
    assert.ok(existsSync(mod), `${id}: ${m.module} missing`);
    const src = readFileSync(mod, 'utf8');
    assert.deepEqual([...relSpecs(src), ...bareSpecs(src)], [], `${id} imports only node: built-ins`);
    assert.ok(statSync(mod).size < 20 * 1024, `${id} is ${Math.round(statSync(mod).size / 1024)} KB`);
  }
});

test('the generated source index matches the manifests', () => {
  assert.equal(readFileSync(join(PKG, 'sources/index.mjs'), 'utf8'), renderIndex(readManifests()), 'run node web/research/core/build-source-index.mjs');
});

test('no captures, dumps or Python files ship in the package', () => {
  const nonCode = files.filter(f => /\.(har|py|pyc)$/.test(f) || f.includes('__pycache__') || (!/\.(m?js|md)$/.test(f) && /-reference-|-wire-|-observations-/.test(f))
    || (/\.json$/.test(f) && !/(package|package-lock|manifest|codex-response\.schema)\.json$/.test(f)));
  assert.deepEqual(nonCode.map(f => relative(PKG, f)), [], 'reference material belongs in web/market-desk/research-reference/');
});

// Measured at extraction (2026-11-08): core 549 KB without json-runtime/, above the brief's ~300 KB target. The ceiling
// stops growth; lower it as core shrinks, never raise it. 2026-11-18: the series store, computations and studies moved
// to series/ (core 518 KB), so the ceiling came down from 560 to 520. 2026-11-22: the model providers moved to models/
// (core 509 KB), so it came down to 510. Later that day the Codex and Claude CLI adapters (streaming-models.mjs) moved to
// models/ too, beside the new Grok one (core 498 KB), so it came down to 500.
test('core stays under its footprint ceiling', () => {
  const size = files.filter(f => f.startsWith(join(PKG, 'core/')) && !f.includes('/json-runtime/') && /\.(m?js|json)$/.test(f)).reduce((a, f) => a + statSync(f).size, 0);
  assert.ok(size < 500 * 1024, `core is ${Math.round(size / 1024)} KB`);
});
