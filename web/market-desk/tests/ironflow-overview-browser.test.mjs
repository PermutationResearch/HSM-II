import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {presentationHints} from '../../research/core/presentation-hints.mjs';
import {visualSpecStream} from '../../research/core/json-runtime/visual-catalog.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const js=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const evidence={kind:'ironflow_series',coin:'#10',feature:'taker_flow_imbalance',unit:'ratio',note:'Publication times are not verified.',source:{sha256:'a'.repeat(64)},segments:[{rows:[{at:60,value:.2},{at:120,value:.3}]},{rows:[{at:300,value:.6}]}]};
const visual=presentationHints('research_ironflow_series',evidence).available.find(item=>item.kind==='scatter').visual;
const candles=presentationHints('research_ironflow_series',{kind:'ironflow_trade_candles',coin:'#10',unit:'USDC per contract',note:'Observed trades, not strategy fills.',source:{sha256:'b'.repeat(64)},segments:[{rows:[{at:60,open:.2,high:.4,low:.2,close:.3},{at:120,open:.3,high:.5,low:.3,close:.4}]},{rows:[{at:300,open:.4,high:.6,low:.4,close:.5}]}]}).available[0].visual;
const server=createServer(async(req,res)=>{
 if(req.url==='/mcp-app-host.js'){res.setHeader('Content-Type','text/javascript');return res.end('')}
 if(req.url==='/chat.js'){res.setHeader('Content-Type','text/javascript');return res.end(js)}
 if(req.url==='/research-registry.js'){res.setHeader('Content-Type','text/javascript');return res.end(registry)}
 if(req.url==='/threads'){res.setHeader('Content-Type','application/json');return res.end('{"threads":[],"errors":[]}')}
 if(req.url==='/ask'){for await(const _ of req){}res.writeHead(200,{'Content-Type':'application/x-ndjson'});for(const [id,item] of [['overview',visual],['candles',candles]]){const patches=[],specs=[...visualSpecStream(item,p=>patches.push(p))];for(const [i,spec] of specs.entries())res.write(JSON.stringify({type:'ui_spec',stream_id:id,partial:i<specs.length-1,spec,patch:patches[i]})+'\n')}return res.end(JSON.stringify({type:'done'})+'\n')}
 res.setHeader('Content-Type','text/html');res.end(html);
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try{
 browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
 const page=await browser.newPage({viewport:{width:390,height:844}});page.setDefaultTimeout(7000);
 await page.goto(`http://127.0.0.1:${server.address().port}/`);await page.getByLabel('Research question').fill('Show history');await page.getByRole('button',{name:'Send'}).click();
 const chart=page.locator('.kind-scatter');await chart.waitFor();await chart.getByLabel(/1970-01-01T00:05:00.000Z/).waitFor();
 assert.equal(await chart.locator('circle.plot-point').count(),3);assert.equal(await chart.locator('polyline.plot-line, line.plot-trend').count(),0);
 assert.match(await page.locator('.research-finding').first().innerText(),/minutes elapsed since/);assert.match(await chart.innerText(),/Ironflow HIP-4 · #10/);assert.match(await chart.innerText(),/Publication times are not verified/);
 const candleChart=page.locator('.kind-candlestick');await candleChart.getByLabel(/1970-01-01T00:05:00.000Z/).waitFor();const xs=await candleChart.locator('rect[role="button"]').evaluateAll(nodes=>nodes.map(node=>Number(node.getAttribute('x'))));assert.equal(xs.length,3);assert.ok(Math.abs((xs[2]-xs[1])/(xs[1]-xs[0])-3)<.01,'candle spacing preserves the three-minute gap');assert.equal(await candleChart.locator('polyline').count(),0,'gaps are not interpolated');
 await page.evaluate(()=>{const target=document.createElement('div');target.id='long-candles';document.querySelector('#messages').append(target);const elements={root:{type:'VisualCard',props:{kind:'candlestick',title:'Candle history',source:'Fixture',unit:'USDC'},children:[]}};for(let i=0;i<300;i++){const id=`r${i}`;elements[id]={type:'VisualRow',props:{label:`Minute ${i}`,at:60*(i+1),open:.2,high:.4,low:.1,close:.3}};elements.root.children.push(id)}window.renderResearchRegistry(target,{root:'root',elements})});
 const long=page.locator('#long-candles');await long.getByLabel('History range').waitFor();assert.equal(await long.locator('rect[role="button"]').count(),100,'latest candles are readable initially');assert.match(await long.innerText(),/100 of 300 observations/);await long.getByLabel('History range').selectOption('all');assert.equal(await long.locator('rect[role="button"]').count(),300,'history control can show all returned candles');
 assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth),true,'chart does not widen mobile page');
 console.log('HIP-4 browser overview: all observations, no gap interpolation, provenance and mobile width passed');
} finally{await browser?.close();await new Promise(resolve=>server.close(resolve))}
