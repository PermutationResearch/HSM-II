#!/usr/bin/env node
// Renderer catalog builder (2026-11-08). Agents composing cards and dashboards look a renderer up instead of guessing,
// so the catalog has to be what the renderers really do. This script renders every renderer's example in a real
// browser through the client's public seams (window.researchUI.render for payload kinds, window.renderResearchRegistry
// for visualize_data kinds) and measures each entry:
//   - fields: every field path of the example is removed in turn. Removal that breaks the card (throws, draws nothing,
//     or shows undefined/NaN/Invalid Date) makes the field required; removal that changes the card makes it optional.
//     Payload kinds also run once through a recording proxy, so fields the renderer reads but the example lacks are
//     listed as optional. Visual fields the visualize_data validator cannot do without are required too.
//   - tokens: the --vt-* theme tokens used by the stylesheet rules that match the drawn card, and by its inline styles.
// Purpose and example are the only written parts (web/research/ui/renderer-docs.mjs); a visual kind takes its example
// from the visual gallery when the gallery shows one. Output: web/research/ui/renderer-catalog.mjs, a generated module
// (the package ships no loose JSON).
//   node web/market-desk/scripts/research/build-renderer-catalog.mjs [--check] [--only kind,kind] [--docs file.mjs]
// --check writes nothing and exits 1 when the committed catalog differs from a fresh build or an entry has a problem.
import { createServer } from 'node:http';
import { readFile, writeFile } from 'node:fs/promises';
import { isDeepStrictEqual } from 'node:util';
import { fileURLToPath, pathToFileURL } from 'node:url';

const WEB = new URL('../../../', import.meta.url);
const at = path => new URL(path, WEB);
export const CATALOG_PATH = fileURLToPath(at('research/ui/renderer-catalog.mjs'));
export const CATALOG_SCHEMA = 'research-renderer-catalog/v1';
// Renders run at a fixed clock, locale and zone so relative times and number formats are the same on every build.
const FIXED_TIME = Date.UTC(2026, 10, 8, 12, 0, 0);

/** kind → renderer function name, read from the RENDERERS map literal in the chat client. */
export function rendererNames(chatSource) {
  const body = /const RENDERERS=\{__proto__:null,([^}]*)\}/.exec(chatSource)?.[1];
  if (!body) throw new Error('RENDERERS map not found in chat-workspace.js');
  return Object.fromEntries(body.split(',').map(pair => pair.split(':').map(s => s.trim())));
}

function serve({ registry, html, chat }) {
  const server = createServer((req, res) => {
    if (req.url === '/research-registry.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(registry); }
    if (req.url === '/mcp-app-host.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(''); }
    if (req.url === '/chat.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(chat); }
    if (req.url === '/threads') return res.end('{"threads":[]}');
    res.setHeader('Content-Type', 'text/html'); res.end(html);
  });
  return new Promise(resolve => server.listen(0, '127.0.0.1', () => resolve(server)));
}

// Runs in the page. Draws each entry's example and its field removals, and collects the theme tokens it uses.
async function probeInPage(entries) {
  const host = document.createElement('div'); host.className = 'timeline'; host.id = 'catalog-probe'; document.querySelector('#messages').append(host);
  const frame = () => new Promise(r => setTimeout(r, 16));
  const sig = node => node.innerHTML.replace(/«r[0-9a-z]+»|:r[0-9a-z]+:|_r_[0-9a-z]+_/g, 'ID').replace(/\brich[A-Za-z0-9]*/g, 'richID');
  // Done when a frame passes with no change (React visuals commit a frame or two after render), at most 25 frames.
  async function settle(node) { let last = node.innerHTML; for (let i = 0; i < 25; i++) { await frame(); const s = node.innerHTML; if (s === last && s) return; last = s; } }
  async function draw(family, payload) {
    let node;
    try {
      if (family === 'card') node = window.researchUI.render(payload);
      else {
        node = document.createElement('div');
        const elements = { root: { type: 'VisualCard', props: { ...payload }, children: [] } };
        for (const [i, row] of (payload.rows || []).entries()) { elements[`row-${i}`] = { type: 'VisualRow', props: row }; elements.root.children.push(`row-${i}`); }
        if (!window.renderResearchRegistry(node, { root: 'root', elements })) return { error: 'the registry refused the visual' };
      }
      host.replaceChildren(node); await settle(node);
    } catch (e) { return { error: `throws: ${String(e?.message || e).slice(0, 160)}` }; }
    return { node };
  }
  function broken(node) {
    const text = node.textContent, bad = /\bundefined\b|\bNaN\b|Invalid Date|\[object Object\]/.exec(text) || /="[^"]*\bNaN\b/.exec(node.innerHTML);
    if (bad) return `shows ${bad[0].replace(/^="[^"]*/, 'attribute ')}`;
    if (!text.trim() && !node.querySelector('svg,canvas,img')) return 'draws nothing';
    return null;
  }
  const isObj = v => v && typeof v === 'object' && !Array.isArray(v);
  // Every field path of a value: "a", "a.b", and "rows[].value" for a key of the objects in an array.
  function childPaths(value) {
    const out = [];
    // values: every value found at path p, across the elements of the arrays above it.
    const visit = (values, p) => {
      const items = values.filter(Array.isArray).flat();
      if (items.length) keysOf(items.filter(isObj), `${p}[]`);
      keysOf(values.filter(isObj), p);
    };
    const keysOf = (objs, p) => {
      for (const k of new Set(objs.flatMap(Object.keys))) { const q = p ? `${p}.${k}` : k; out.push(q); visit(objs.map(o => o[k]).filter(x => x !== undefined), q); }
    };
    visit([value], '');
    return [...new Set(out)];
  }
  function without(value, path) {
    const copy = structuredClone(value);
    // Normalise "a[].b.c[].d" into steps: each step names a key, "[]" marks that the key holds an array to fan over.
    const steps = path.replace(/\[\]\./g, '[] ').replace(/\./g, ' ').split(' ');
    const walk = (v, i) => {
      if (v == null || typeof v !== 'object') return;
      const step = steps[i], fan = step.endsWith('[]'), key = fan ? step.slice(0, -2) : step;
      const target = Array.isArray(v) ? v : [v];
      for (const t of target) {
        if (!isObj(t)) continue;
        if (i === steps.length - 1) { delete t[key]; continue; }
        const next = t[key];
        if (fan) { if (Array.isArray(next)) for (const el of next) walk(el, i + 1); } else walk(next, i + 1);
      }
    };
    walk(copy, 0);
    return copy;
  }
  function tracked(value, reads) {
    const wrap = (v, path) => {
      if (!v || typeof v !== 'object') return v;
      return new Proxy(v, {
        get(t, k, r) {
          const val = Reflect.get(t, k, r);
          if (typeof k !== 'string') return val;
          if (Array.isArray(t)) return /^\d+$/.test(k) ? wrap(val, `${path}[]`) : val;
          const p = path ? `${path}.${k}` : k; reads.add(p); return wrap(val, p);
        },
        has(t, k) { if (typeof k === 'string' && !Array.isArray(t)) reads.add(path ? `${path}.${k}` : k); return Reflect.has(t, k); },
        getOwnPropertyDescriptor(t, k) {
          const d = Reflect.getOwnPropertyDescriptor(t, k);
          if (!d || typeof k !== 'string' || !('value' in d) || !d.configurable) return d;
          const p = Array.isArray(t) ? `${path}[]` : (path ? `${path}.${k}` : k);
          if (!Array.isArray(t)) reads.add(p);
          return { ...d, value: wrap(d.value, p) };
        },
      });
    };
    return wrap(value, '');
  }
  // Stylesheet rules that use a theme token, with their selectors.
  const rules = [];
  const collect = list => { for (const rule of list) { if (rule.cssRules?.length) collect(rule.cssRules); if (rule.selectorText && rule.style) { const used = [...rule.style.cssText.matchAll(/var\(\s*--vt-([a-z0-9-]+)/g)].map(m => m[1]); if (used.length) rules.push({ selector: rule.selectorText, used }); } } };
  for (const sheet of document.styleSheets) { try { collect(sheet.cssRules); } catch { /* cross-origin sheet */ } }
  const DYNAMIC = /::?(?:hover|focus-visible|focus-within|focus|active|visited|before|after|placeholder|marker|selection|first-letter|first-line)\b/g;
  const matches = (el, selector) => { try { return el.matches(selector) || el.matches(selector.replace(DYNAMIC, '')); } catch { return false; } };
  function tokens(node) {
    const found = new Set([...node.outerHTML.matchAll(/var\(\s*--vt-([a-z0-9-]+)/g)].map(m => m[1]));
    const els = [node, ...node.querySelectorAll('*')], root = document.documentElement, had = root.dataset.visualTheme;
    for (const theme of [null, 'probe']) {
      if (theme) root.dataset.visualTheme = theme; else delete root.dataset.visualTheme;
      for (const rule of rules) if (!rule.used.every(t => found.has(t)) && els.some(el => matches(el, rule.selector))) rule.used.forEach(t => found.add(t));
    }
    if (had) root.dataset.visualTheme = had; else delete root.dataset.visualTheme;
    return [...found].sort().map(t => `--vt-${t}`);
  }

  const results = {};
  for (const { kind, family, example } of entries) {
    const r = results[kind] = { problems: [] };
    const base = await draw(family, structuredClone(example));
    if (base.error) { r.problems.push(`example does not render: ${base.error}`); continue; }
    const why = broken(base.node);
    if (why) { r.problems.push(`example does not render cleanly: it ${why}`); continue; }
    const baseline = sig(base.node);
    r.tokens = tokens(base.node);
    const again = await draw(family, structuredClone(example));
    const stable = !again.error && sig(again.node) === baseline;
    if (!stable) r.problems.push('two renders of the example differ, so field effects cannot be measured');
    if (family === 'card') {
      const reads = new Set();
      const proxied = await draw(family, tracked(structuredClone(example), reads));
      r.reads = proxied.error ? null : [...reads];
    }
    r.removals = {};
    for (const path of childPaths(example)) {
      if (path === 'kind') continue;
      const out = await draw(family, without(example, path));
      r.removals[path] = out.error ? `breaks: ${out.error}` : broken(out.node) ? `breaks: it ${broken(out.node)}` : stable && sig(out.node) === baseline ? 'same' : 'changed';
    }
  }
  host.remove();
  return results;
}

// Runs in the page: opens the visual gallery the way a person does and records each visual it draws.
async function galleryInPage() {
  const seen = [], original = window.renderResearchRegistry;
  window.renderResearchRegistry = (target, snapshot, options) => {
    const root = snapshot?.elements?.[snapshot.root];
    if (root?.type === 'VisualCard') seen.push(structuredClone({ ...root.props, rows: root.children.map(id => snapshot.elements[id]?.props).filter(Boolean) }));
    return original(target, snapshot, options);
  };
  const q = document.querySelector('#question'); q.value = 'Show visual examples'; q.dispatchEvent(new Event('input', { bubbles: true }));
  document.querySelector('#ask').requestSubmit();
  for (let i = 0; i < 100 && !document.querySelector('.visual-showcase'); i++) await new Promise(r => setTimeout(r, 20));
  window.renderResearchRegistry = original;
  if (!document.querySelector('.visual-showcase')) throw new Error('the visual gallery did not open');
  return seen;
}

function classify(kind, family, probe, validate) {
  const removals = probe.removals || {}, reads = new Set(probe.reads || []), problems = [];
  const required = ['kind'], optional = [];
  for (const [path, effect] of Object.entries(removals)) {
    const rejected = validate && !validate(path);
    if (effect.startsWith('breaks') || rejected) required.push(path);
    // A visual field the validator accepts is optional even when this example does not show its effect.
    else if (effect === 'changed' || reads.has(path) || family === 'visual') optional.push(path);
    else problems.push(`example field ${path} is never read and changes nothing; remove it from the example`);
  }
  const inExample = new Set(Object.keys(removals));
  // Fields the renderer read that the example does not carry: the renderer looks for them, so they are optional.
  for (const path of reads) if (!inExample.has(path) && path !== 'kind' && !/(^|\.)(?:constructor|toJSON|then|length)$/.test(path)) optional.push(path);
  return { required, optional: [...new Set(optional)].sort(), problems };
}

/** Build the catalog. Returns { catalog, problems }. */
export async function buildCatalog({ chromium, launchOptions, only = null, docsUrl = at('research/ui/renderer-docs.mjs') } = {}) {
  const [registry, html, chat] = await Promise.all(['research/core/json-runtime/research-registry.bundle.js', 'research/ui/local-workspace.html', 'research/ui/chat-workspace.js'].map(p => readFile(at(p), 'utf8')));
  const { RENDERER_DOCS } = await import(`${docsUrl}?t=${Date.now()}`);
  const { createVisualTool, validateVisual } = await import(at('research/core/json-runtime/visual-catalog.mjs'));
  const { CARD_SOURCES } = await import(at('research/core/research-cards.mjs'));
  const visualKinds = createVisualTool().inputSchema.properties.kind.enum, names = rendererNames(chat);
  const server = await serve({ registry, html, chat }), browser = await chromium.launch(launchOptions());
  const problems = [];
  try {
    const context = await browser.newContext({ locale: 'en-US', timezoneId: 'UTC', reducedMotion: 'reduce', viewport: { width: 1000, height: 1200 } });
    const page = await context.newPage(); page.setDefaultTimeout(20000);
    await page.clock.setFixedTime(FIXED_TIME);
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.waitForFunction(() => window.researchUI && typeof window.renderResearchRegistry === 'function');
    const cardKinds = await page.evaluate(() => window.researchUI.kinds());
    const gallery = await page.evaluate(galleryInPage);
    const galleryExample = Object.fromEntries(gallery.reverse().map(v => { const { illustrative, ...rest } = v; void illustrative; return [v.kind, rest]; }));
    const wanted = [...cardKinds.map(kind => ({ kind, family: 'card' })), ...visualKinds.map(kind => ({ kind, family: 'visual' }))].filter(e => !only || only.has(e.kind));
    for (const kind of Object.keys(RENDERER_DOCS)) if (!cardKinds.includes(kind) && !visualKinds.includes(kind)) problems.push({ kind, problem: 'renderer-docs.mjs documents a kind that has no renderer' });
    const entries = [];
    for (const e of wanted) {
      const doc = RENDERER_DOCS[e.kind];
      const example = doc?.example ?? (e.family === 'visual' ? galleryExample[e.kind] : undefined);
      if (!doc?.purpose) problems.push({ kind: e.kind, problem: 'no purpose in web/research/ui/renderer-docs.mjs' });
      if (!example) { problems.push({ kind: e.kind, problem: 'no example (renderer-docs.mjs, or the visual gallery for a visual kind)' }); continue; }
      if (example.kind !== e.kind) { problems.push({ kind: e.kind, problem: `example has kind ${example.kind}` }); continue; }
      entries.push({ ...e, purpose: doc?.purpose ?? null, example, example_from: doc?.example ? 'renderer-docs' : 'visual gallery' });
    }
    const probes = await page.evaluate(probeInPage, entries.map(({ kind, family, example }) => ({ kind, family, example })));
    const renderers = entries.map(e => {
      const probe = probes[e.kind];
      for (const problem of probe.problems) problems.push({ kind: e.kind, problem });
      let validate = null;
      if (e.family === 'visual') {
        if (!validateVisual(e.example)) problems.push({ kind: e.kind, problem: 'example is rejected by the visualize_data validator' });
        const whole = probe.removals ? Object.keys(probe.removals) : [];
        const verdict = Object.fromEntries(whole.map(p => [p, !!validateVisual(withoutNode(e.example, p))]));
        validate = p => verdict[p];
      }
      const fields = classify(e.kind, e.family, probe, validate);
      for (const problem of fields.problems) problems.push({ kind: e.kind, problem });
      const renderer = e.family === 'card' ? names[e.kind] ?? null : 'VisualCard';
      const shared = e.family === 'card' ? Object.keys(names).filter(k => k !== e.kind && names[k] === renderer) : [];
      return {
        kind: e.kind, family: e.family, purpose: e.purpose, renderer, ...(shared.length ? { shares_renderer_with: shared } : {}),
        ...(e.family === 'visual' ? { produced_by: 'visualize_data' } : {}),
        fields: { required: fields.required, optional: fields.optional }, tokens: probe.tokens ?? [], example: e.example, example_from: e.example_from,
        ...(e.kind === 'research_card' ? { sources: cardSources(CARD_SOURCES) } : {}),
      };
    });
    await context.close();
    const catalog = {
      schema: CATALOG_SCHEMA,
      generated_by: 'node web/market-desk/scripts/research/build-renderer-catalog.mjs',
      note: 'Generated; do not edit. Purpose and example come from web/research/ui/renderer-docs.mjs (visual kinds may take the gallery example); fields and tokens are measured by rendering the example in a browser.',
      fields_note: 'A nested field (a.b, rows[].x) listed as required is required whenever its parent is present; the parent itself may be optional.',
      token_roles: 'Write a visual color as var(--vt-<role>,<fallback>); roles: bg, fg, muted, grid, accent, on-accent, up, down, series2, series3 (web/research/AGENTS.md).',
      renderers: renderers.sort((a, b) => a.family.localeCompare(b.family) || a.kind.localeCompare(b.kind)),
    };
    return { catalog, problems };
  } finally { await browser.close(); server.close(); }
}

/** The committed catalog, imported fresh. */
export async function readCommittedCatalog() { return (await import(`${pathToFileURL(CATALOG_PATH)}?t=${Date.now()}`)).RENDERER_CATALOG; }

/** The catalog as the module the package ships. */
export function catalogModule(catalog) {
  return `// Generated by node web/market-desk/scripts/research/build-renderer-catalog.mjs from the renderers and renderer-docs.mjs.\n// Do not edit; rebuild instead. Read it with catalog.mjs (CLI and the ui_catalog tool).\nexport const RENDERER_CATALOG = ${JSON.stringify(catalog, null, 1)};\n`;
}

// Node twin of the page's field removal, for the validator check.
function withoutNode(value, path) {
  const copy = structuredClone(value), steps = path.replace(/\[\]\./g, '[] ').replace(/\./g, ' ').split(' ');
  const isObj = v => v && typeof v === 'object' && !Array.isArray(v);
  const walk = (v, i) => {
    for (const t of Array.isArray(v) ? v : [v]) {
      if (!isObj(t)) continue;
      const step = steps[i], fan = step.endsWith('[]'), key = fan ? step.slice(0, -2) : step;
      if (i === steps.length - 1) { delete t[key]; continue; }
      if (fan) { if (Array.isArray(t[key])) for (const el of t[key]) walk(el, i + 1); } else walk(t[key], i + 1);
    }
  };
  walk(copy, 0);
  return copy;
}

// The research card sources a card spec can name: label, backing tool, the views (visual kinds) it can be drawn as,
// its staleness limit, and the parameters it needs (what checking an empty spec says, or its defaults).
function cardSources(sources) {
  return Object.entries(sources).map(([source, s]) => {
    let params;
    try { params = { defaults: s.params({}) }; } catch (e) { params = { requires: e.message }; }
    return { source, label: s.label, tool: s.tool, views: s.views, max_age_seconds: s.maxAgeSeconds, params };
  });
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const { chromium, launchOptions } = await import(at('market-desk/tests/playwright-env.mjs'));
  const arg = name => process.argv.includes(name) ? process.argv[process.argv.indexOf(name) + 1] : null;
  const only = arg('--only') ? new Set(arg('--only').split(',')) : null, check = process.argv.includes('--check');
  const docsUrl = arg('--docs') ? pathToFileURL(arg('--docs')) : undefined;
  const { catalog, problems } = await buildCatalog({ chromium, launchOptions, only, ...(docsUrl ? { docsUrl } : {}) });
  for (const p of problems) console.log(`PROBLEM ${p.kind}: ${p.problem}`);
  if (check || only || docsUrl) {
    if (!only && !docsUrl) {
      const committed = await readCommittedCatalog().catch(() => null);
      if (!isDeepStrictEqual(committed, catalog)) { console.log('renderer-catalog.mjs is stale: run node web/market-desk/scripts/research/build-renderer-catalog.mjs'); process.exitCode = 1; }
    }
    if (only) for (const r of catalog.renderers) console.log(JSON.stringify({ kind: r.kind, fields: r.fields, tokens: r.tokens }));
    if (problems.length) process.exitCode = 1;
  } else {
    await writeFile(CATALOG_PATH, catalogModule(catalog));
    console.log(`wrote ${catalog.renderers.length} renderers to ${CATALOG_PATH}${problems.length ? ` with ${problems.length} problems` : ''}`);
    if (problems.length) process.exitCode = 1;
  }
}
