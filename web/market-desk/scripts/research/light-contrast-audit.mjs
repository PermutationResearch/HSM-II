#!/usr/bin/env node
// Light-mode contrast audit (2026-11-08). Draws every research-chat renderer (each renderer-catalog example, plus the
// visual gallery) in the real client under each light combination: the app's light mode with the Desk visual theme,
// the Light visual theme in dark mode, and both together. Lists the text whose contrast with the background it sits on
// is under MIN_CONTRAST, grouped by where it sits. web/market-desk/tests/light-contrast-browser.test.mjs holds the line.
//   node web/market-desk/scripts/research/light-contrast-audit.mjs [--json]
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';

const WEB = new URL('../../../', import.meta.url);
export const MIN_CONTRAST = 3;
export const MODES = [
  { name: 'light app · Desk visuals', theme: 'light', visual: 'desk' },
  { name: 'dark app · Light visuals', theme: 'dark', visual: 'light' },
  { name: 'light app · Light visuals', theme: 'light', visual: 'light' },
];

async function pageFiles() {
  const read = p => readFile(new URL(p, WEB), 'utf8');
  return { registry: await read('research/core/json-runtime/research-registry.bundle.js'), html: await read('research/ui/local-workspace.html'), chat: await read('research/ui/chat-workspace.js') };
}

// Runs in the page: draws every example and the gallery, then measures each piece of text against its backdrop.
async function auditInPage({ examples, min }) {
  const wait = ms => new Promise(r => setTimeout(r, ms));
  const host = document.createElement('div'); host.className = 'timeline'; host.id = 'contrast-audit'; document.querySelector('#messages').append(host);
  for (const { kind, family, example } of examples) {
    const box = document.createElement('div'); box.dataset.kind = kind; host.append(box);
    try {
      if (family === 'card') box.append(window.researchUI.render(structuredClone(example)));
      else { const elements = { root: { type: 'VisualCard', props: { ...example }, children: [] } }; (example.rows || []).forEach((row, i) => { elements[`r${i}`] = { type: 'VisualRow', props: row }; elements.root.children.push(`r${i}`); }); window.renderResearchRegistry(box, { root: 'root', elements }); }
    } catch { /* a renderer that throws is the catalog test's business */ }
  }
  const q = document.querySelector('#question'); q.value = 'Show visual examples'; q.dispatchEvent(new Event('input', { bubbles: true })); document.querySelector('#ask').requestSubmit();
  for (let i = 0; i < 100 && !document.querySelector('.visual-showcase'); i++) await wait(20);
  await wait(700);
  const nums = s => (s.match(/[\d.]+/g) || []).map(Number);
  const lum = ([r, g, b]) => { const c = [r, g, b].map(v => { v /= 255; return v <= .03928 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4; }); return .2126 * c[0] + .7152 * c[1] + .0722 * c[2]; };
  const ratio = (a, b) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + .05) / (Math.min(x, y) + .05); };
  // The backdrop: the nearest box whose background is mostly opaque, blending translucent layers over the page.
  const opaque = c => c.length >= 3 && (c.length < 4 || c[3] >= .95);
  const page = [document.body, document.documentElement].map(e => nums(getComputedStyle(e).backgroundColor)).find(opaque)?.slice(0, 3) ?? (document.documentElement.dataset.theme === 'light' ? [247, 247, 246] : [16, 16, 18]);
  const backdrop = el => {
    const layers = [];
    for (let e = el; e; e = e.parentElement) { const c = nums(getComputedStyle(e).backgroundColor); if (c.length >= 3 && (c.length < 4 || c[3] > 0)) { layers.push(c); if (c.length < 4 || c[3] >= .95) break; } }
    let base = page;
    for (const c of layers.reverse()) { const a = c.length < 4 ? 1 : c[3]; base = base.map((v, i) => v * (1 - a) + c[i] * a); }
    return base;
  };
  const where = el => { const own = [...el.classList].join('.'); let up = el.parentElement; while (up && !up.className) up = up.parentElement; return `${up ? `.${[...up.classList].slice(0, 2).join('.')} ` : ''}${el.tagName.toLowerCase()}${own ? `.${own}` : ''}`; };
  const out = [];
  for (const scope of [host, document.querySelector('.visual-showcase')].filter(Boolean)) {
    for (const el of scope.querySelectorAll('*')) {
      const text = el.tagName === 'INPUT' ? el.value : [...el.childNodes].filter(n => n.nodeType === 3).map(n => n.textContent).join('').trim();
      if (!text || el.closest('svg') || el.closest('iframe')) continue;
      const cs = getComputedStyle(el), rect = el.getBoundingClientRect();
      if (cs.visibility === 'hidden' || cs.display === 'none' || Number(cs.opacity) === 0 || !rect.width) continue;
      const fg = nums(cs.color), alpha = fg.length > 3 ? fg[3] : 1, bg = backdrop(el), shown = fg.slice(0, 3).map((v, i) => v * alpha + bg[i] * (1 - alpha)), r = ratio(shown, bg);
      if (r < min) out.push({ kind: el.closest('[data-kind]')?.dataset.kind ?? 'gallery', where: where(el), text: text.slice(0, 28), color: cs.color, background: `rgb(${bg.map(Math.round).join(', ')})`, ratio: Math.round(r * 100) / 100 });
    }
  }
  host.remove();
  return out;
}

/** Audit every light combination. Returns [{ mode, failures }]. */
export async function auditLightContrast({ chromium, launchOptions, min = MIN_CONTRAST }) {
  const { registry, html, chat } = await pageFiles();
  const { RENDERER_CATALOG } = await import(new URL('research/ui/renderer-catalog.mjs', WEB));
  const examples = RENDERER_CATALOG.renderers.map(({ kind, family, example }) => ({ kind, family, example }));
  const server = createServer((req, res) => {
    if (req.url === '/research-registry.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(registry); }
    if (req.url === '/mcp-app-host.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(''); }
    if (req.url === '/chat.js') { res.setHeader('Content-Type', 'text/javascript'); return res.end(chat); }
    if (req.url === '/threads') return res.end('{"threads":[]}');
    if (!req.url.endsWith('/')) { res.statusCode = 404; return res.end(); }
    res.setHeader('Content-Type', 'text/html'); res.end(html);
  });
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  const browser = await chromium.launch(launchOptions());
  try {
    const results = [];
    for (const mode of MODES) {
      const context = await browser.newContext({ viewport: { width: 1000, height: 1200 }, reducedMotion: 'reduce', locale: 'en-US', timezoneId: 'UTC' });
      await context.addInitScript(({ theme, visual }) => { try { localStorage.setItem('research-visual-theme-v1', JSON.stringify({ theme: visual })); localStorage.setItem('research-theme', theme); } catch {} document.addEventListener('DOMContentLoaded', () => { document.documentElement.dataset.theme = theme; }); }, mode);
      const page = await context.newPage(); page.setDefaultTimeout(15000);
      await page.clock.setFixedTime(Date.UTC(2026, 10, 8, 12));
      await page.goto(`http://127.0.0.1:${server.address().port}/`);
      await page.waitForFunction(() => window.researchUI && window.renderResearchRegistry);
      await page.evaluate(theme => { document.documentElement.dataset.theme = theme; }, mode.theme);
      results.push({ mode: mode.name, failures: await page.evaluate(auditInPage, { examples, min }) });
      await context.close();
    }
    return results;
  } finally { await browser.close(); server.close(); }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const { chromium, launchOptions } = await import(new URL('market-desk/tests/playwright-env.mjs', WEB));
  const results = await auditLightContrast({ chromium, launchOptions });
  if (process.argv.includes('--json')) console.log(JSON.stringify(results, null, 1));
  else for (const { mode, failures } of results) {
    const groups = new Map();
    for (const f of failures) { const key = `${f.where} · ${f.color} on ${f.background}`; const g = groups.get(key) ?? { ...f, count: 0, kinds: new Set() }; g.count++; g.kinds.add(f.kind); groups.set(key, g); }
    console.log(`\n== ${mode}: ${failures.length} under ${MIN_CONTRAST}:1 in ${groups.size} places`);
    for (const g of [...groups.values()].sort((a, b) => a.ratio - b.ratio)) console.log(`${String(g.ratio).padEnd(5)} ${g.where}  "${g.text}"  ${g.color} on ${g.background}  ×${g.count}  [${[...g.kinds].slice(0, 4).join(', ')}]`);
  }
}
