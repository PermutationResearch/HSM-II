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
/** The app's own controls are small text, so they are held to WCAG's 4.5:1. */
export const CHROME_CONTRAST = 4.5;
/** Chrome controls whose hover state is measured. */
export const HOVERED = ['#new-chat', '#hide-sidebar', '#show-sidebar', '.workspace-menu summary', '#theme-toggle'];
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
async function auditInPage({ examples, min, chromeMin }) {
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
  // SVG text is drawn on whatever shape lies under its middle (a bar, a value tag), not on its box's background.
  const visibleFill = e => { const st = getComputedStyle(e), f = nums(st.fill); return f.length >= 3 && (f.length < 4 || f[3] > 0) && Number(st.fillOpacity) > 0 && st.visibility !== 'hidden' ? f : null; };
  const shapeUnder = el => {
    const box = el.getBoundingClientRect(), cx = box.left + box.width / 2, cy = box.top + box.height / 2, inside = e => { const r = e.getBoundingClientRect(); return r.width && cx >= r.left && cx <= r.right && cy >= r.top && cy <= r.bottom; };
    // A shape drawn before the text in the same group and covering its middle (a value tag's rect, a bar), else a hit test.
    let hit = [...(el.parentElement?.children || [])].slice(0, [...el.parentElement.children].indexOf(el)).reverse().find(e => /^(rect|path|circle|polygon)$/i.test(e.tagName) && visibleFill(e) && inside(e));
    if (!hit) { el.scrollIntoView({ block: 'center', inline: 'center' }); const r = el.getBoundingClientRect(); hit = document.elementsFromPoint(r.left + r.width / 2, r.top + r.height / 2).find(e => e !== el && e.closest('svg') && /^(rect|path|circle|polygon)$/i.test(e.tagName) && visibleFill(e)); }
    if (!hit) return null;
    const f = visibleFill(hit), a = (f.length > 3 ? f[3] : 1) * Number(getComputedStyle(hit).fillOpacity), under = backdrop(hit);
    return under.map((v, i) => v * (1 - a) + f[i] * a);
  };
  const where = el => { const own = [...el.classList].join('.'); let up = el.parentElement; while (up && !up.className) up = up.parentElement; return `${up ? `.${[...up.classList].slice(0, 2).join('.')} ` : ''}${el.tagName.toLowerCase()}${own ? `.${own}` : ''}`; };
  const out = [];
  const iconButtons = 'button.panel-button, #theme-toggle, .visual-controls button';
  const measure = (scope, label) => {
    for (const el of scope.querySelectorAll('*')) {
      // An icon button draws its icon in its own color; it is measured like text.
      const icon = el.matches(iconButtons) && el.querySelector('svg') && !el.textContent.trim();
      const text = icon ? el.getAttribute('aria-label') || 'icon' : el.tagName === 'INPUT' ? el.value : [...el.childNodes].filter(n => n.nodeType === 3).map(n => n.textContent).join('').trim();
      const svgText = el.tagName.toLowerCase() === 'text' || el.tagName.toLowerCase() === 'tspan';
      if (!text || (el.closest('svg') && !svgText) || el.closest('iframe')) continue;
      const cs = getComputedStyle(el), rect = el.getBoundingClientRect();
      if (cs.visibility === 'hidden' || cs.display === 'none' || Number(cs.opacity) === 0 || !rect.width) continue;
      const fg = nums(svgText ? cs.fill : cs.color), alpha = fg.length > 3 ? fg[3] : 1, bg = svgText ? shapeUnder(el) ?? backdrop(el) : backdrop(el), shown = fg.slice(0, 3).map((v, i) => v * alpha + bg[i] * (1 - alpha)), r = ratio(shown, bg);
      const floor = el.closest('.top, .sidebar, #ask, .hint') ? chromeMin : min;
      if (r < floor) out.push({ kind: label ?? el.closest('[data-kind]')?.dataset.kind ?? 'gallery', where: where(el), text: text.slice(0, 28), color: cs.color, background: `rgb(${bg.map(Math.round).join(', ')})`, ratio: Math.round(r * 100) / 100 });
    }
  };
  // Collapsed sections count: open every details element in the drawn examples before measuring (a generic card's
  // Details held near-white values on light surfaces, unseen while closed).
  for (const d of host.querySelectorAll('details')) d.open = true;
  // The whole page: the drawn examples, the gallery, and the chrome around them (header, sidebar, composer).
  document.querySelector('#research-sidebar')?.classList.add('open');
  const menu = document.querySelector('.workspace-menu'); if (menu) menu.open = true;
  measure(document.body);
  if (menu) menu.open = false;
  // Views behind tabs (a comparison's Evidence graph, Lineage, Window review, Outcome map): open each and measure it.
  for (const views of document.querySelectorAll('.cmp-views')) {
    for (const tab of [...views.querySelectorAll('.cmp-tabs button')]) { tab.click(); await wait(250); measure(views, `tab: ${tab.textContent.trim()}`); }
  }
  host.remove();
  return out;
}

/** Audit every light combination. Returns [{ mode, failures }]. */
export async function auditLightContrast({ chromium, launchOptions, min = MIN_CONTRAST, modes = MODES }) {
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
    for (const mode of modes) {
      const context = await browser.newContext({ viewport: { width: 1000, height: 1200 }, reducedMotion: 'reduce', locale: 'en-US', timezoneId: 'UTC' });
      await context.addInitScript(({ theme, visual }) => { try { localStorage.setItem('research-visual-theme-v1', JSON.stringify({ theme: visual })); localStorage.setItem('research-theme', theme); } catch {} document.addEventListener('DOMContentLoaded', () => { document.documentElement.dataset.theme = theme; }); }, mode);
      const page = await context.newPage(); page.setDefaultTimeout(15000);
      await page.clock.setFixedTime(Date.UTC(2026, 10, 8, 12));
      await page.goto(`http://127.0.0.1:${server.address().port}/`);
      await page.waitForFunction(() => window.researchUI && window.renderResearchRegistry);
      await page.evaluate(theme => { document.documentElement.dataset.theme = theme; }, mode.theme);
      const failures = await page.evaluate(auditInPage, { examples, min, chromeMin: CHROME_CONTRAST });
      // Sandboxed HTML frames: their text against their own background, or what shows through it from the card.
      for (const frame of page.frames().filter(f => f !== page.mainFrame())) {
        const element = await frame.frameElement().catch(() => null);
        if (!element) continue;
        const behind = await element.evaluate(el => { const nums = s => (s.match(/[\d.]+/g) || []).map(Number); for (let e = el; e; e = e.parentElement) { const c = nums(getComputedStyle(e).backgroundColor); if (c.length >= 3 && (c.length < 4 || c[3] > .5)) return c.slice(0, 3); } return [255, 255, 255]; });
        const inside = await frame.evaluate(({ behind, min }) => {
          const nums = s => (s.match(/[\d.]+/g) || []).map(Number), lum = ([r, g, b]) => { const c = [r, g, b].map(v => { v /= 255; return v <= .03928 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4; }); return .2126 * c[0] + .7152 * c[1] + .0722 * c[2]; };
          const bgOf = el => { for (let e = el; e; e = e.parentElement) { const c = nums(getComputedStyle(e).backgroundColor); if (c.length >= 3 && (c.length < 4 || c[3] > .5)) return c.slice(0, 3); } return behind; };
          const out = [];
          for (const el of document.body.querySelectorAll('*')) {
            const text = [...el.childNodes].filter(n => n.nodeType === 3).map(n => n.textContent).join('').trim();
            if (!text || el.closest('svg')) continue;
            const fg = nums(getComputedStyle(el).color).slice(0, 3), bg = bgOf(el), x = lum(fg), y = lum(bg), r = (Math.max(x, y) + .05) / (Math.min(x, y) + .05);
            if (r < min) out.push({ kind: 'sandboxed html', where: `iframe ${el.tagName.toLowerCase()}${el.className ? `.${el.className}` : ''}`, text: text.slice(0, 28), color: getComputedStyle(el).color, background: `rgb(${bg.join(', ')})`, ratio: Math.round(r * 100) / 100 });
          }
          return out;
        }, { behind, min }).catch(() => []);
        failures.push(...inside);
      }
      // Hover states, which a page script cannot trigger: hover each chrome control with the mouse and measure its text
      // or icon (both drawn in its color) against its own fill.
      for (const selector of HOVERED) {
        const target = page.locator(selector).first();
        if (!(await target.isVisible().catch(() => false))) continue;
        await target.hover();
        const r = await target.evaluate((el, min) => {
          const nums = s => (s.match(/[\d.]+/g) || []).map(Number), lum = ([r, g, b]) => { const c = [r, g, b].map(v => { v /= 255; return v <= .03928 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4; }); return .2126 * c[0] + .7152 * c[1] + .0722 * c[2]; };
          let bg = null; for (let e = el; e && !bg; e = e.parentElement) { const c = nums(getComputedStyle(e).backgroundColor); if (c.length >= 3 && (c.length < 4 || c[3] > .5)) bg = c.slice(0, 3); }
          const fg = nums(getComputedStyle(el).color).slice(0, 3), x = lum(fg), y = lum(bg || [255, 255, 255]), ratio = (Math.max(x, y) + .05) / (Math.min(x, y) + .05);
          return ratio < min ? { kind: 'chrome (hover)', where: el.id ? `#${el.id}` : el.className || el.tagName, text: (el.textContent || el.getAttribute('aria-label') || '').trim().slice(0, 28), color: getComputedStyle(el).color, background: `rgb(${(bg || []).join(', ')})`, ratio: Math.round(ratio * 100) / 100 } : null;
        }, min);
        if (r) failures.push(r);
      }
      await page.mouse.move(0, 0);
      results.push({ mode: mode.name, failures });
      await context.close();
    }
    return results;
  } finally { await browser.close(); server.close(); }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const { chromium, launchOptions } = await import(new URL('market-desk/tests/playwright-env.mjs', WEB));
  // --all-themes: the app's light mode under every visual theme too.
  const themes = process.argv.includes('--all-themes') ? [...(await readFile(new URL('research/ui/chat-workspace.js', WEB), 'utf8')).matchAll(/^ ([a-z]+):P\('/gm)].map(m => m[1]) : [];
  const modes = [...MODES, ...themes.filter(t => !['desk', 'light'].includes(t)).map(visual => ({ name: `light app · ${visual} visuals`, theme: 'light', visual }))];
  const results = await auditLightContrast({ chromium, launchOptions, modes });
  if (process.argv.includes('--json')) console.log(JSON.stringify(results, null, 1));
  else for (const { mode, failures } of results) {
    const groups = new Map();
    for (const f of failures) { const key = `${f.where} · ${f.color} on ${f.background}`; const g = groups.get(key) ?? { ...f, count: 0, kinds: new Set() }; g.count++; g.kinds.add(f.kind); groups.set(key, g); }
    console.log(`\n== ${mode}: ${failures.length} under ${MIN_CONTRAST}:1 (app controls ${CHROME_CONTRAST}:1) in ${groups.size} places`);
    for (const g of [...groups.values()].sort((a, b) => a.ratio - b.ratio)) console.log(`${String(g.ratio).padEnd(5)} ${g.where}  "${g.text}"  ${g.color} on ${g.background}  ×${g.count}  [${[...g.kinds].slice(0, 4).join(', ')}]`);
  }
}
