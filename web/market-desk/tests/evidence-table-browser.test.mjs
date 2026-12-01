import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium,launchOptions} from './playwright-env.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const server=createServer((req,res)=>{
 if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
 if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
 if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
 if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
 if(req.url==='/desk-state'){res.setHeader('content-type','application/json');return res.end('{}')}
 if(req.url==='/workspace-events'){res.writeHead(200,{'content-type':'text/event-stream'});res.write(': connected\n\n');req.on('close',()=>res.end());return}
 res.setHeader('content-type','text/html');res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
 browser=await chromium.launch(launchOptions({headless:true}));const page=await browser.newPage({viewport:{width:1100,height:900}}),errors=[];page.on('pageerror',e=>errors.push(e.message));
 await page.goto('http://127.0.0.1:'+server.address().port);await page.waitForFunction(()=>window.renderResearchRegistry&&window.researchUI&&window.researchShape);
 await page.evaluate(()=>{
  const target=document.createElement('div');target.id='table-test';document.querySelector('#messages').replaceChildren(target);
  const elements={root:{type:'VisualCard',props:{kind:'table',title:'Comparison keyboard test',source:'Deterministic fixture'},children:[]}};
  for(let i=0;i<10000;i++){const key='row'+i;elements.root.children.push(key);elements[key]={type:'VisualRow',props:{label:'Item '+String(i).padStart(5,'0'),before:i,after:i+2}}}
  window.renderResearchRegistry(target,{root:'root',elements});
 });
 const grid=page.getByRole('grid',{name:'Comparison keyboard test'});await grid.waitFor();assert.equal(await grid.getAttribute('aria-rowcount'),'10001');assert.equal(await grid.getAttribute('aria-colcount'),'4');assert.ok(await grid.locator('tbody tr:not([aria-hidden=true])').count()<40);
 const activeText=()=>grid.evaluate(node=>document.getElementById(node.getAttribute('aria-activedescendant'))?.textContent);
 await grid.focus();await page.keyboard.press('Control+End');await page.waitForFunction(()=>document.querySelector('[role=grid] tr[aria-rowindex="10001"]'));
 assert.equal(await activeText(),'2');assert.match(await grid.locator('tr[aria-rowindex="10001"]').innerText(),/Item 09999/);
 await page.keyboard.press('PageUp');await page.keyboard.press('Home');assert.equal(await activeText(),'Item 09991');
 await page.keyboard.press('ArrowRight');assert.equal(await activeText(),'9,991');await page.keyboard.press('ArrowLeft');assert.equal(await activeText(),'Item 09991');
 await page.keyboard.press('Control+Home');assert.equal(await activeText(),'Item 00000');
 const viewport=page.locator('.evidence-table-viewport');await viewport.evaluate(n=>{n.scrollTop=22000});await page.waitForFunction(()=>Number(document.querySelector('[role=grid] tbody tr:not([aria-hidden=true])')?.getAttribute('aria-rowindex'))>400);
 assert.equal(await grid.evaluate(n=>document.activeElement===n),true,'scrolling out a row preserves the keyboard stop');
 const before=page.getByRole('button',{name:'Sort by Before',exact:true});await before.focus();await page.keyboard.press('Enter');assert.equal(await grid.getByRole('columnheader',{name:/Before/}).getAttribute('aria-sort'),'ascending');
 await page.keyboard.press('Enter');assert.equal(await grid.getByRole('columnheader',{name:/Before/}).getAttribute('aria-sort'),'descending');
 await page.getByRole('searchbox',{name:'Filter rows',exact:true}).fill('Item 09999');await page.waitForFunction(()=>document.querySelector('[role=grid]')?.getAttribute('aria-rowcount')==='2');assert.match(await grid.innerText(),/Item 09999/);
 await page.getByRole('searchbox',{name:'Filter rows',exact:true}).fill('no matching row');await page.waitForFunction(()=>document.querySelector('[role=grid]')?.getAttribute('aria-rowcount')==='1');assert.equal(await grid.getAttribute('aria-activedescendant'),null);assert.match(await page.locator('.evidence-table [role=status]').innerText(),/No matching rows/);
 await page.evaluate(()=>{
  const result={kind:'code_run',ok:true,result:{rows:[{venue:'Hyperliquid',funding_usd:2.17},{venue:'Bybit',funding_usd:1.50},{venue:'Binance',funding_usd:1.85}]},receipts:[]};
  document.querySelector('#table-test').replaceChildren(window.researchUI.render(result));
 });
 await page.locator('.code-run-card .shape-view').waitFor();await page.getByRole('button',{name:'Table',exact:true}).click();await page.getByRole('cell',{name:'Bybit',exact:true}).waitFor();
 assert.equal(await page.locator('.code-run').evaluate(n=>n.open),false,'computed rows stay visible outside the folded code');
 await page.evaluate(()=>document.querySelector('#table-test').replaceChildren(window.researchUI.render({kind:'code_run',ok:false,error:'Computation failed',result:{rows:[{label:'A',value:1},{label:'B',value:2}]},receipts:[]})));
 assert.equal(await page.locator('.shape-view').count(),0,'a failed calculation cannot draw a result');assert.match(await page.locator('.code-run').innerText(),/Computation failed/);
 assert.deepEqual(errors,[]);console.log('Evidence table browser: bounded rows, full-range keyboard navigation, focus, sorting, filtering, empty state and retained code-result inspection PASS');
}finally{await browser?.close();await new Promise(r=>server.close(r))}
