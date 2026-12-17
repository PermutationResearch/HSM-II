// The real chat registry: source/export follows the selected view and theme, and expansion preserves keyboard use.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile, mkdir} from 'node:fs/promises';
import {chromium, launchOptions} from './playwright-env.mjs';

const [html, chat, registry] = await Promise.all([
  readFile(new URL('../../research/ui/local-workspace.html', import.meta.url), 'utf8'),
  readFile(new URL('../../research/ui/chat-workspace.js', import.meta.url), 'utf8'),
  readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js', import.meta.url), 'utf8'),
]);
const rows = Array.from({length:300}, (_,i) => ({label:new Date(Date.UTC(2026,0,i+1)).toISOString().slice(0,10), at:Date.UTC(2026,0,i+1)/1000, value:100 + i / 10 + Math.sin(i / 9) * 4}));
const fixture = {kind:'time_series', title:'Recorded reference price', source:'Illustrative retained dataset', source_url:'https://example.com/observations', observed_at:'2026-10-27T12:00:00Z', assumptions:'Daily observations; not a live quote.', unit:'USD', evidence_id:'ev_figure_fixture', rows};
const server = createServer((req,res) => {
  if (req.url === '/chat.js') {res.setHeader('content-type','text/javascript'); return res.end(chat);}
  if (req.url === '/research-registry.js') {res.setHeader('content-type','text/javascript'); return res.end(registry);}
  if (req.url === '/mcp-app-host.js') {res.setHeader('content-type','text/javascript'); return res.end('');}
  if (req.url === '/threads') return res.end('{"threads":[]}');
  res.setHeader('content-type','text/html');
  res.setHeader('Content-Security-Policy',"default-src 'self'; img-src 'self' data:; frame-src 'self' blob: https://thalextech.github.io; script-src 'self' 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'");
  res.end(html);
});
await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
const browser = await chromium.launch(launchOptions({headless:true}));
try {
  const context = await browser.newContext({viewport:{width:1100,height:1000}, permissions:['clipboard-read','clipboard-write']});
  const page = await context.newPage(); page.setDefaultTimeout(8000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.waitForFunction(() => window.renderResearchRegistry);
  const mount = async (data, id = 'figure') => page.evaluate(({data,id}) => {
    let target = document.getElementById(id);
    if (!target) {target = document.createElement('div'); target.id = id; document.querySelector('#messages').append(target);}
    const elements = {root:{type:'VisualCard',props:data,children:[]}};
    data.rows.forEach((row,i) => {elements[`r${i}`] = {type:'VisualRow',props:row}; elements.root.children.push(`r${i}`);});
    window.renderResearchRegistry(target,{root:'root',elements});
  }, {data,id});
  await mount(fixture);
  const card = page.locator('#figure .research-figure');
  await card.getByRole('heading',{name:fixture.title}).waitFor();
  assert.equal(await card.locator('.figure-actions').count(),1,'one toolbar inside the figure');
  await card.getByLabel('History range').selectOption('100');
  await card.getByRole('button',{name:'Source',exact:true}).click();
  const source = card.getByLabel('SVG source'); await source.waitFor();
  const svg = await source.innerText();
  assert.match(svg,/^<svg xmlns=/); assert.match(svg,/ev_figure_fixture/); assert.match(svg,/Daily observations/);
  assert.doesNotMatch(svg,/var\(--/,'export resolves theme tokens');
  const exported = await page.evaluate(svg => {
    const doc = new DOMParser().parseFromString(svg,'image/svg+xml');
    return {errors:doc.querySelectorAll('parsererror').length,points:doc.querySelector('polyline.plot-line')?.getAttribute('points').split(' ').length,source:doc.querySelector('desc').textContent};
  },svg);
  assert.equal(exported.errors,0); assert.equal(exported.points,100,'export follows the selected history window');
  assert.match(exported.source,/Illustrative retained dataset/);
  await card.getByRole('button',{name:'Data',exact:true}).click();
  assert.equal(JSON.parse(await card.getByLabel('Retained data').innerText()).rows.length,300,'Data retains the complete input, distinct from visible SVG');
  await card.getByRole('button',{name:'Copy',exact:true}).click();
  assert.equal(JSON.parse(await page.evaluate(() => navigator.clipboard.readText())).rows[299].value,rows[299].value,'copy preserves unrounded input');
  const downloaded = page.waitForEvent('download'); await card.getByRole('button',{name:'Download data',exact:true}).click();
  assert.equal((await downloaded).suggestedFilename(),'Recorded-reference-price.json');
  await card.getByRole('button',{name:'Source',exact:true}).click();
  assert.equal(await card.getByLabel('History range').inputValue(),'100','source toggling keeps chart selections');
  const expand = card.getByRole('button',{name:`Expand ${fixture.title}`,exact:true}); await expand.click();
  await page.getByRole('dialog',{name:fixture.title}).waitFor();
  await page.waitForFunction(()=>document.querySelector('#figure .catalog-expand')===document.activeElement);
  await card.getByRole('button',{name:'Source',exact:true}).focus(); await page.keyboard.press('Shift+Tab');
  assert.equal(await card.locator('.catalog-source a').evaluate(node=>node===document.activeElement),true,'Shift+Tab wraps within the expanded figure');
  await page.keyboard.press('Escape'); await expand.waitFor();
  assert.equal(await expand.evaluate(node=>node===document.activeElement),true,'closing restores focus');
  await page.evaluate(() => {document.documentElement.dataset.theme='light'; document.documentElement.style.setProperty('--vt-accent','#2359a6');});
  await card.getByRole('button',{name:'Source',exact:true}).click(); await card.getByRole('button',{name:'SVG',exact:true}).click();
  const lightSvg = await card.getByLabel('SVG source').innerText(); assert.notEqual(lightSvg,svg,'export follows the current theme');
  const imageLoaded = await page.evaluate(async text => {const img=new Image();img.src=`data:image/svg+xml;charset=utf-8,${encodeURIComponent(text)}`;await img.decode();return img.naturalWidth>0;},lightSvg);
  assert.ok(imageLoaded,'standalone SVG loads as an image without app CSS');
  await card.getByRole('button',{name:'Source',exact:true}).click();
  await page.setViewportSize({width:390,height:844});
  if (await page.getByRole('button',{name:'Close sidebar',exact:true}).isVisible()) await page.getByRole('button',{name:'Close sidebar',exact:true}).click();
  await page.locator('.sidebar').waitFor({state:'hidden'});
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),'toolbar fits a phone');
  const geometry = await card.evaluate(node => {const r=node.getBoundingClientRect();return [...node.querySelectorAll('.figure-actions button')].every(button=>{const b=button.getBoundingClientRect();return b.left>=r.left&&b.right<=r.right;});});
  assert.ok(geometry,'all actions remain inside the card');
  // Replayed payloads use exactly the same renderer and tools in a fresh browser context.
  await mount({...fixture,kind:'bar',title:'Venue comparison',rows:[{label:'Venue A',value:3.25},{label:'Venue B',value:-1.5}]},'bars');
  await page.locator('#bars').getByRole('button',{name:'Source',exact:true}).click();
  assert.match(await page.locator('#bars pre').innerText(),/Venue comparison/);
  await mount({...fixture,kind:'table',title:'Retained observations',rows:[{label:'A',before:1,after:2}]},'table');
  await page.locator('#table').getByRole('button',{name:'Source',exact:true}).click();
  assert.equal(JSON.parse(await page.locator('#table pre').innerText()).rows[0].after,2,'non-SVG visuals expose honest data source');
  if (process.env.FIGURE_SCREENSHOT_DIR) {
    await mkdir(process.env.FIGURE_SCREENSHOT_DIR,{recursive:true});
    await card.locator('.figure-status').waitFor({state:'detached'});
    await page.setViewportSize({width:1100,height:1000}); await card.screenshot({path:`${process.env.FIGURE_SCREENSHOT_DIR}/research-figure-light.png`});
    await page.evaluate(()=>{document.documentElement.dataset.theme='dark';document.documentElement.style.removeProperty('--vt-accent');});
    await card.screenshot({path:`${process.env.FIGURE_SCREENSHOT_DIR}/research-figure-dark.png`});
    await page.setViewportSize({width:390,height:844}); await page.locator('.sidebar').waitFor({state:'hidden'}); await card.screenshot({path:`${process.env.FIGURE_SCREENSHOT_DIR}/research-figure-mobile.png`});
  }
  await context.close();
  console.log('figure tools: rendered SVG, retained data, clipboard, download, theme, image decode, expansion and mobile passed');
} finally {await browser.close(); await new Promise(resolve=>server.close(resolve));}
