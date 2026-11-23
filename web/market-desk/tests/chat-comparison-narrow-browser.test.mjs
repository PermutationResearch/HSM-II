// The comparison card's Window review and Outcome map in a narrow chat column (2026-11-09). The card is narrower than
// the viewport, so a layout keyed to the viewport squeezed rule names to one word per line and let the outcome bars
// run over them. These checks measure the rendered rows at the widths where that happened, and read the train and
// holdout marks off the chart: both sit on one scale, with zero between a loss and a gain.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium,launchOptions} from './playwright-env.mjs';
import {comparisonSpecStream} from '../../research/core/json-runtime/comparison-specstream.mjs';
const html=await readFile(process.env.RESEARCH_CHAT_PAGE||new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const registryJs=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const js=await readFile(process.env.RESEARCH_CHAT_SCRIPT||new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const win=(mean,samples,positive_count,median,positive_mean)=>({mean,median,positive_rate:samples?positive_count/samples:null,samples,eligible:4,positive_count,positive_mean});
const data={id:'comparison-1',question:'NVDA: compare pool_quote_gap_bps rules',product:'trenches',request:{split:1700000000,holdout_end:1700100000,evaluated_at:1700101000,source:{symbol:'NVDA'},features:[{id:'pool_quote_gap_bps'}]},result:{check:{provenance:{sha256:'c'.repeat(64),source_schema:'fixture',attribution:'fixture'},coverage:{input:25,outcome_eligible:20}},alternatives:[
 {name:'pool_quote_gap_bps <= 0',score:{outcome:{unit:'modeled_return_pct'},train:win(.21,12,8,.1,.5),holdout:win(.065,3,2,.013,.1),baseline:{train:win(.02,16,9,.01,.3),holdout:win(-.31,4,2,-.21,.2)},rule:[{id:'pool_quote_gap_bps',op:'<=',value:0}]}},
 {name:'pool_quote_gap_bps > 0',score:{outcome:{unit:'modeled_return_pct'},train:win(-.4,4,1,-.3,.2),holdout:win(-1.44,1,0,-1.44,null),baseline:{holdout:win(-.31,4,2,-.21,.2)},rule:[{id:'pool_quote_gap_bps',op:'>',value:0}]}}],note:'Exploratory results.'}};
const server=createServer(async(req,res)=>{if(req.url==='/threads'){res.setHeader('Content-Type','application/json');return res.end('[]')}if(req.url==='/research-registry.js'){res.setHeader('Content-Type','text/javascript');return res.end(registryJs)}if(req.url==='/chat.js'){res.setHeader('Content-Type','text/javascript');return res.end(js)}if(req.url==='/ask'){for await(const _ of req){}res.writeHead(200,{'Content-Type':'application/x-ndjson'});res.write(JSON.stringify({type:'ui_spec',stream_id:'t',spec:[...comparisonSpecStream(data)].at(-1)})+'\n');return res.end(JSON.stringify({type:'answer',text:'Ready.'})+'\n'+JSON.stringify({type:'done'})+'\n')}if(req.method==='POST'){res.setHeader('Content-Type','application/json');return res.end('{}')}res.writeHead(200,{'Content-Type':'text/html'});res.end(html)});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
// One row as a reader sees it: how many lines its rule name takes, whether the name is clipped, whether any two of its
// cells share pixels, and which cells carry a visible label of their own.
const measureRows=(page,selector)=>page.evaluate(selector=>[...document.querySelectorAll(selector)].filter(r=>getComputedStyle(r).display!=='none').map(row=>{const cells=[...row.children].filter(c=>getComputedStyle(c).display!=='none'),boxes=cells.map(c=>c.getBoundingClientRect()),name=cells[0],range=document.createRange();range.selectNodeContents(name);const lines=new Set([...range.getClientRects()].map(r=>Math.round(r.top))).size;let overlaps=0;for(let i=0;i<boxes.length;i++)for(let j=i+1;j<boxes.length;j++){const a=boxes[i],b=boxes[j];if(a.width&&b.width&&a.left<b.right-.5&&b.left<a.right-.5&&a.top<b.bottom-.5&&b.top<a.bottom-.5)overlaps++}const edge=row.getBoundingClientRect();return {name:name.textContent,lines,clipped:name.scrollWidth-name.clientWidth,overlaps,outside:boxes.filter(b=>b.right>edge.right+.5||b.left<edge.left-.5).length,chart:Math.round(boxes[1]?.width||0),labels:cells.slice(2).map(c=>getComputedStyle(c,'::before').content.replaceAll('"',''))}}),selector);
const marks=page=>page.evaluate(()=>[...document.querySelectorAll('.cmp-review-row:not(.cmp-cols)')].map(row=>{const centre=s=>{const m=row.querySelector(s);if(!m)return null;const b=m.getBoundingClientRect();return b.left+b.width/2},chart=row.querySelector('[role=img]');return {name:row.firstElementChild.textContent,train:centre('.train'),hold:centre('.hold'),zero:centre('.cmp-zero'),label:chart?.getAttribute('aria-label')||'',size:[...row.querySelectorAll('.train,.hold')].map(m=>Math.round(m.getBoundingClientRect().width))}}));
let browser;
try{browser=await chromium.launch(launchOptions({headless:true}));const page=await browser.newPage({viewport:{width:760,height:900}});await page.goto(`http://127.0.0.1:${server.address().port}/`);await page.getByLabel('Research question').fill('compare');await page.getByRole('button',{name:'Send'}).click();await page.getByRole('heading',{name:'Strategy comparison'}).waitFor({timeout:5000});
 const cardWidth=()=>page.locator('.cmp').evaluate(e=>e.getBoundingClientRect().width);
 // 760 and 900 are the widths where the names were squeezed; 390 is a phone; 1100 is the wide table.
 for(const width of [760,900,390,1100]){await page.setViewportSize({width,height:900});const card=Math.round(await cardWidth());
  for(const [tab,selector] of [['Window review','.cmp-review-row:not(.cmp-cols)'],['Outcome map','.cmp-outcome-row:not(.cmp-cols)']]){await page.getByRole('button',{name:tab,exact:true}).click();const rows=await measureRows(page,selector),at=`${tab} at a ${card}px card (viewport ${width})`;assert.equal(rows.length,3,`${at}: two rules and the baseline`);
   for(const row of rows){assert.ok(row.lines<=2,`${at}: "${row.name}" takes ${row.lines} lines; a rule name takes at most two`);assert.ok(row.clipped<=1,`${at}: "${row.name}" is clipped by ${row.clipped}px`);assert.equal(row.overlaps,0,`${at}: cells of "${row.name}" overlap`);assert.equal(row.outside,0,`${at}: a cell of "${row.name}" leaves its row`);assert.ok(row.chart>=110,`${at}: the chart of "${row.name}" is ${row.chart}px wide; it needs at least 110`)}
   // Without the header row each number names itself.
   const header=await page.locator(selector.replace(':not(.cmp-cols)','.cmp-cols')).isVisible();if(!header)for(const row of rows)assert.ok(row.labels.every(l=>l&&l!=='none'),`${at}: "${row.name}" has an unlabeled number (${JSON.stringify(row.labels)})`);if(width===1100)assert.ok(header,`${at}: the wide table keeps its header row`)}}
 await page.setViewportSize({width:760,height:900});await page.getByRole('button',{name:'Window review',exact:true}).click();
 const [gain,loss,base]=await marks(page);
 for(const row of [gain,loss,base])assert.ok(row.train!=null&&row.hold!=null&&row.zero!=null,`"${row.name}" shows a train mark, a holdout mark and zero`);
 assert.ok(gain.zero<gain.hold&&gain.hold<gain.train,`+0.065% holdout sits between zero and +0.21% train (zero ${gain.zero}, holdout ${gain.hold}, train ${gain.train})`);
 assert.ok(loss.hold<loss.train&&loss.train<loss.zero,`-1.44% holdout sits left of -0.4% train, both left of zero (holdout ${loss.hold}, train ${loss.train}, zero ${loss.zero})`);
 assert.ok(base.hold<base.zero&&base.zero<base.train,`the baseline crosses zero: -0.31% holdout, +0.02% train (holdout ${base.hold}, zero ${base.zero}, train ${base.train})`);
 assert.ok(Math.abs(gain.zero-loss.zero)<1&&Math.abs(gain.zero-base.zero)<1,'every rule is drawn on one scale: zero is at the same place in each row');
 assert.ok(gain.train-gain.hold<loss.train-loss.hold,'a 0.145 point gap is drawn shorter than a 1.04 point gap');
 assert.ok([...gain.size,...loss.size].every(s=>s>=8),`marks are at least 8px wide (${JSON.stringify([gain.size,loss.size])})`);
 assert.match(gain.label,/train \+0\.21%.*holdout \+0\.065%/,'the chart states its two values for a screen reader');
 for(const name of ['Train mean','Holdout mean','Zero'])assert.ok(await page.locator('.cmp-view').getByText(name,{exact:false}).first().isVisible(),`the legend names "${name}"`);
}finally{await browser?.close();server.close()}
console.log('comparison narrow-card browser checks passed');
