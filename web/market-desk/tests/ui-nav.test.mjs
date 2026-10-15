// Static checks on the shared desktop shell markup of every page this suite owns:
// consistent navigation, cache-busted shared CSS, honest JSON links, decorative
// menus, self-hosted fonts, and no leftover third-party credit line.
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
// UI_ROOT checks an older copy of the site for red/green proof.
const root = process.env.UI_ROOT ? new URL(`file://${process.env.UI_ROOT.replace(/\/?$/, '/')}`) : new URL('../', import.meta.url);
const read = (name) => readFileSync(new URL(name, root), 'utf8');
const pages = ['index.html', 'stocks.html', 'portfolio.html', 'account.html'];
const anchors = (html, region) => [...region.matchAll(/<a\b[^>]*>/g)].map((m) => m[0]);
const between = (html, open, close) => { const a = html.indexOf(open); assert.ok(a >= 0, `missing ${open}`); return html.slice(a, html.indexOf(close, a)); };
for (const page of pages) {
  const html = read(page);
  const desktop = between(html, 'class="desktop-icons"', '</nav>'), start = between(html, 'id="start-menu"', '</nav>');
  const menu = between(html, 'class="menu-bar"', page === 'index.html' ? '</div>' : '</nav>');
  for (const [name, region] of [['desktop icons', desktop], ['Start menu', start]]) assert.ok(/href="\/hyperliquid"/.test(region), `${page}: ${name} link to /hyperliquid`);
  assert.ok(/href="\/hyperliquid"/.test(menu), `${page}: window menu links /hyperliquid`);
  assert.ok(/href="\/"[^>]*>Live Tape/.test(menu) || page === 'index.html', `${page}: window menu links Live Tape`);
  for (const sheet of ['instrument.css', 'win98.css']) assert.ok(new RegExp(`href="/?${sheet.replace('.', '\\.')}\\?v=8"`).test(html), `${page}: ${sheet} is cache-busted with ?v=8`);
  for (const a of anchors(html, html).filter((tag) => /href="\/api\//.test(tag))) {
    assert.ok(/target="_blank"/.test(a) && /rel="[^"]*noopener/.test(a), `${page}: raw JSON link opens in a new tab with rel=noopener: ${a}`);
  }
  for (const m of html.matchAll(/<a\b[^>]*href="\/api\/[^"]*"[^>]*>([^<]*(?:<span[^>]*>[^<]*<\/span>)*[^<]*)<\/a>/g)) {
    const text = m[1].replace(/<[^>]+>/g, '');
    if (!/^\s*(?:[^\w(]*\s)?(?:Status|Tape|Stocks?|Account config|Stock data)/i.test(text)) continue;
    assert.ok(/\(JSON\)/.test(text), `${page}: JSON endpoint link "${text.trim()}" is labelled (JSON)`);
  }
  assert.ok(!/fonts\.googleapis\.com|fonts\.gstatic\.com/.test(html), `${page}: no third-party font host`);
}
const index = read('index.html');
for (const word of ['File', 'Edit', 'View', 'Help']) assert.ok(new RegExp(`<span class="menu-inert" aria-hidden="true">${word}</span>`).test(index), `index: ${word} is a decorative, aria-hidden entry`);
assert.ok(!/degenerate_defi|educational reconstruction/i.test(index), 'index: no leftover reference-interface credit line');
assert.ok(/<footer>Data:[^<]*<a href="https:\/\/rhtrenches\.com"/.test(index), 'index footer names the data sources incl. the rhtrenches.com feed');
assert.ok(/\.menu-bar \.menu-inert[^{]*\{[^}]*cursor: default/.test(read('instrument.css')), 'inert menu entries have no pointer cursor');
// Self-hosted fonts: every @font-face file exists and no stylesheet imports a third-party host.
const fontsCss = read('fonts/fonts.css');
for (const [, file] of fontsCss.matchAll(/url\("\/fonts\/([^"]+)"\)/g)) assert.ok(existsSync(new URL(`fonts/${file}`, root)), `fonts/${file} exists`);
assert.match(fontsCss, /font-display: swap/);
for (const family of ['Fira Code', 'Geist', 'Geist Mono', 'JetBrains Mono']) assert.ok(fontsCss.includes(`font-family: "${family}"`), `@font-face for ${family}`);
for (const css of ['win98.css', 'portfolio.css']) assert.ok(/@import url\("\/fonts\/fonts\.css"\);/.test(read(css)), `${css} imports the local font sheet`);
for (const css of ['win98.css', 'portfolio.css', 'style.css', 'instrument.css', 'account.css', 'stocks.css']) assert.ok(!/googleapis|gstatic/.test(read(css)), `${css}: no third-party font host`);
assert.ok(existsSync(new URL('fonts/LICENSE-OFL.txt', root)), 'font licence notes ship with the fonts');
console.log(`ui-nav: ${pages.length} pages have Hyperliquid navigation, ?v=8 shared CSS, (JSON) new-tab endpoint links; decorative menus, self-hosted fonts and neutral footer passed`);
