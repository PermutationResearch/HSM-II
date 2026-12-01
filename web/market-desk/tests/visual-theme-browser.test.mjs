// Visual themes (2026-11-08): Tools → Visual theme recolors the strike ladder, order book and charts with one of
// Pinechart's palettes, keeps the choice across reloads, and leaves today's colors untouched on the default (Desk).
// Rendered through the real chat client, registry bundle and workspace stylesheet.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium,launchOptions} from './playwright-env.mjs';

const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const ladder=Array.from({length:9},(_,i)=>({ticker:`KXBTCD-L${i}`,outcome:`$${(74000+i*500).toLocaleString('en-US')} or above`,midpoint:+(0.705-i*0.05).toFixed(3),yes_bid:+(0.70-i*0.05).toFixed(3),yes_ask:+(0.71-i*0.05).toFixed(3),volume_24h:4500,rules:'Resolves on the CF Benchmarks BRTI.'}));
const series=Array.from({length:40},(_,i)=>({label:`Nov ${1+Math.floor(i/10)}`,value:+(i<8?0.355:i<12?0.4:i<30?0.385:i<33?0.225:0.295).toFixed(3)}));
const server=createServer((req,res)=>{
  if(req.url==='/research-registry.js'){res.setHeader('Content-Type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('Content-Type','text/javascript');return res.end('')}
  if(req.url==='/chat.js'){res.setHeader('Content-Type','text/javascript');return res.end(chat)}
  if(req.url==='/threads')return res.end('{"threads":[]}');
  res.setHeader('Content-Type','text/html');res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
const rgb=hex=>`rgb(${[1,3,5].map(i=>parseInt(hex.slice(i,i+2),16)).join(', ')})`;
try{
  browser=await chromium.launch(launchOptions());
  const page=await browser.newPage({viewport:{width:1000,height:1300}});page.setDefaultTimeout(8000);
  const draw=()=>page.evaluate(({ladder,series})=>{
    const timeline=document.createElement('div');timeline.className='timeline';timeline.id='fixture';document.querySelector('#messages').append(timeline);
    const strike=window.researchUI.render({kind:'kalshi',source:'Kalshi public market data',query:'btc',observed_at:1794124800,series:[],note:'Indicative prices.',events:[{event_ticker:'KXBTCD',title:'BTC price on Nov 13, 2026 at 5pm EST?',sub_title:'',markets:ladder}]});strike.id='strike';
    const book=window.researchUI.render({kind:'kalshi_book',ticker:'KXBTCD-L4',title:'BTC above $76,000?',outcome:'$76,000 or above',bids:[{price:.49,size:4500},{price:.48,size:100}],asks:[{price:.50,size:3000},{price:.51,size:500}],best_bid:.49,best_ask:.50,spread:.01,note:'Fixture.'});book.id='book';
    const chart=document.createElement('div');chart.id='chart';const elements={root:{type:'VisualCard',props:{kind:'time_series',title:'Outcome token price',source:'Fixture',unit:''},children:[]}};series.forEach((row,i)=>{elements[`r${i}`]={type:'VisualRow',props:row};elements.root.children.push(`r${i}`)});
    timeline.append(strike,book,chart);window.renderResearchRegistry(chart,{root:'root',elements});
  },{ladder,series});
  const read=()=>page.evaluate(()=>{const css=(sel,prop)=>{const n=document.querySelector(sel);return n?getComputedStyle(n)[prop]:null};
    return {attr:document.documentElement.dataset.visualTheme??null,strikeBg:css('#strike','backgroundColor'),centre:css('#strike .strike-row.centre','boxShadow'),bid:css('#book .depth-row.bid .depth-price','color'),ask:css('#book .depth-row.ask .depth-price','color'),barOpacity:css('#strike .strike-bar i','opacity'),depth:(()=>{const n=document.querySelector('#book .depth-row.bid');return n?getComputedStyle(n,'::after').backgroundColor:null})(),label:document.querySelector('#visual-theme-state')?.textContent}});
  await page.goto(`http://127.0.0.1:${server.address().port}/`);await draw();
  await page.locator('#book .depth-row.bid').first().waitFor();await page.locator('#chart .plot-line').first().waitFor();
  const desk=await read();
  assert.equal(desk.attr,null,'Desk sets no theme on the page');
  assert.equal(desk.label,'Desk');
  assert.equal(desk.bid,rgb('#5fd39a'),'Desk keeps today\'s bid green');
  assert.equal(desk.ask,rgb('#f07a8a'),'Desk keeps today\'s ask red');
  assert.equal(desk.strikeBg,'rgba(0, 0, 0, 0)','on Desk the ladder stays flat on the chat');
  assert.equal(desk.barOpacity,'1');
  assert.equal(desk.depth,'rgba(63, 191, 131, 0.42)','Desk keeps today\'s depth shading, written as before');

  await page.locator('.workspace-menu summary').click();await page.getByRole('button',{name:/Visual theme/}).click();
  const dialog=page.getByRole('dialog',{name:'Visual theme'});await dialog.waitFor();
  await dialog.locator('#visual-theme-select').selectOption('midnight'); // the native select under the picker
  const midnight=await read();
  assert.equal(midnight.attr,'midnight');
  assert.equal(midnight.label,'Midnight','the Tools menu names the theme in force');
  assert.equal(midnight.strikeBg,rgb('#101622'),'a themed ladder sits on the theme background');
  assert.equal(midnight.bid,rgb('#49b6a0'),'bids take the theme\'s up color');
  assert.equal(midnight.ask,rgb('#e2788f'),'asks take the theme\'s down color');
  assert.ok(midnight.centre.includes(rgb('#d7b66e')),`the centre strike is marked in the theme accent (${midnight.centre})`);
  assert.ok(/0\.286\d* 0\.713\d* 0\.627\d* \/ 0\.42/.test(midnight.depth),`bid depth shading takes the theme's up color (${midnight.depth})`);

  await page.locator('#visual-up').fill('#ff0000');await page.locator('#visual-opacity').fill('50');
  const overridden=await read();
  assert.equal(overridden.bid,'rgb(255, 0, 0)','an up override recolors the bids');
  assert.equal(overridden.barOpacity,'0.5','bar opacity applies to the strike bars');
  await dialog.getByRole('button',{name:'Done'}).click();await dialog.waitFor({state:'hidden'});

  await page.reload();await draw();await page.locator('#book .depth-row.bid').first().waitFor();
  const reloaded=await read();
  assert.deepEqual({attr:reloaded.attr,bid:reloaded.bid,ask:reloaded.ask,opacity:reloaded.barOpacity},{attr:'midnight',bid:'rgb(255, 0, 0)',ask:rgb('#e2788f'),opacity:'0.5'},'the theme, override and opacity survive a reload');

  await page.locator('.workspace-menu summary').click();await page.getByRole('button',{name:/Visual theme/}).click();
  await page.getByRole('dialog',{name:'Visual theme'}).locator('#visual-theme-select').selectOption('desk');
  const back=await read();
  assert.deepEqual({attr:back.attr,bid:back.bid,ask:back.ask,bg:back.strikeBg,depth:back.depth},{attr:null,bid:rgb('#5fd39a'),ask:rgb('#f07a8a'),bg:'rgba(0, 0, 0, 0)',depth:'rgba(63, 191, 131, 0.42)'},'choosing Desk restores today\'s colors and clears the override');
  console.log('visual theme browser test passed');
}finally{await browser?.close();server.close()}
