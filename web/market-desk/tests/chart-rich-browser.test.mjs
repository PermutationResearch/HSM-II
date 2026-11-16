// The rich chart layer on price-like data: labels sit beside the data, never across the line, and a zero baseline is
// drawn only where zero is near the data. Rendered through the real registry bundle and workspace stylesheet.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
// A USD/JPY-shaped series: up to 160.2, a dip to 153.4, back to 158.4.
const yen=Array.from({length:60},(_,i)=>({label:new Date(Date.UTC(2026,7,8+i)).toISOString().slice(0,10),at:Date.UTC(2026,7,8+i)/1000,value:+(i<12?157+i*.27:i<24?160.2-(i-11)*.52:153.4+(i-23)*.14).toFixed(2)}));
const counts=Array.from({length:30},(_,i)=>({label:`Day ${i+1}`,value:i*3}));
const server=createServer((req,res)=>{
  if(req.url==='/research-registry.js'){res.setHeader('Content-Type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('Content-Type','text/javascript');return res.end('')}
  if(req.url==='/chat.js'){res.setHeader('Content-Type','text/javascript');return res.end(chat)}
  if(req.url==='/threads')return res.end('{"threads":[]}');
  res.setHeader('Content-Type','text/html');res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:900,height:1200}});page.setDefaultTimeout(8000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  // This test exercises the opt-in rich layer; the workspace default is plain.
  await page.evaluate(()=>{document.documentElement.dataset.chartStyle='rich'});
  await page.evaluate(({yen,counts})=>{for(const [id,kind,title,rows] of [['line','time_series','Yen line',yen],['area','area','Yen area',yen],['counts','time_series','Count line',counts]]){const target=document.createElement('div');target.id=id;document.querySelector('#messages').append(target);const elements={root:{type:'VisualCard',props:{kind,title,source:'Fixture',unit:''},children:[]}};rows.forEach((row,i)=>{elements[`r${i}`]={type:'VisualRow',props:row};elements.root.children.push(`r${i}`)});window.renderResearchRegistry(target,{root:'root',elements})}},{yen,counts});
  const line=page.locator('#line');await line.locator('.chart-callout.low').waitFor();
  const geometry=await line.evaluate(node=>[...node.querySelectorAll('.chart-callout')].map(g=>({tone:g.classList.contains('low')?'low':'high',point:Number(g.querySelector('circle').getAttribute('cy')),top:Number(g.querySelector('rect').getAttribute('y')),height:Number(g.querySelector('rect').getAttribute('height')),text:g.textContent})));
  const low=geometry.find(g=>g.tone==='low'),high=geometry.find(g=>g.tone==='high');
  assert.ok(low.top>low.point,`the low label sits below its point (label top ${low.top}, point ${low.point})`);
  assert.ok(high.top+high.height<high.point,'the high label sits above its point');
  const vals=yen.map(r=>r.value),min=Math.min(...vals),max=Math.max(...vals),hiDay=new Date(yen[vals.indexOf(max)].at*1000).toLocaleDateString('en-US',{month:'short',day:'numeric',timeZone:'UTC'});
  assert.equal(low.text,`Low ${+min.toPrecision(4)} · ${((min/max-1)*100).toFixed(1)}%`,'four significant figures');assert.equal(high.text,`High ${+max.toPrecision(4)} · ${hiDay}`);
  assert.equal(low.height,19,'labels are one line');
  assert.equal(await line.getByRole('group',{name:'Chart style'}).count(),0,'no line/area switch when zero is far from the data');
  // Crosshair: the pointer anywhere over the plot picks the nearest observation; the tags and the headline follow it.
  const box=await line.locator('svg[role=img]').boundingBox(),toClient=(vx,vy)=>[box.x+vx*box.width/640,box.y+vy*box.height/270];
  await page.mouse.move(...toClient(75+480*(30/59)+3,120));
  await line.locator('.chart-cross').waitFor();
  const tags=await line.locator('.chart-cross .cross-tag-text').allTextContents();
  assert.deepEqual(tags,[String(yen[30].value),yen[30].label],'price and date tags show the nearest observation');
  assert.match(await line.locator('.chart-hero').innerText(),new RegExp(`^${String(yen[30].value).replace('.','\\.')}[\\s\\S]*on ${yen[30].label}`),'the headline follows the crosshair');
  const dot=await line.locator('.chart-cross .cross-dot').evaluate(n=>({cx:Number(n.getAttribute('cx')),cy:Number(n.getAttribute('cy'))}));
  const pointAt=await line.locator('.plot-point').nth(30).evaluate(n=>({cx:Number(n.getAttribute('cx')),cy:Number(n.getAttribute('cy'))}));
  assert.deepEqual(dot,pointAt,'the marker sits on the line at that observation');
  await page.mouse.move(5,5);
  assert.equal(await line.locator('.chart-cross').count(),0,'leaving the chart clears the crosshair');
  assert.match(await line.locator('.chart-hero').innerText(),new RegExp(`^${String(yen.at(-1).value).replace('.','\\.')}`),'the headline returns to the latest value');
  const area=page.locator('#area');
  assert.match(await area.innerText(),/The fill starts at the chart floor; the axis does not start at zero\./);
  const ticks=await area.locator('.plot-label').evaluateAll(nodes=>nodes.map(n=>Number(n.textContent.replaceAll(',',''))).filter(Number.isFinite));
  assert.ok(Math.min(...ticks)>100,`the area axis stays near the data, not at zero (lowest tick ${Math.min(...ticks)})`);
  const counts_=page.locator('#counts');
  assert.equal(await counts_.getByRole('group',{name:'Chart style'}).count(),1,'the switch stays where zero is part of the data');
  await counts_.getByRole('button',{name:'Area',exact:true}).click();
  const countTicks=await counts_.locator('.plot-label').evaluateAll(nodes=>nodes.map(n=>Number(n.textContent.replaceAll(',',''))).filter(Number.isFinite));
  assert.equal(Math.min(...countTicks),0,'a zero-baseline area starts at zero, with no negative padding');
  // Vertical bars fade along their length: up from the zero line for gains, down from it for losses.
  await page.evaluate(()=>{const target=document.createElement('div');target.id='bars';document.querySelector('#messages').append(target);const rows=[['$0 AI',12.1],['$5 AI',7.1],['$20 AI',-7.9],['$50 AI',-37.9]];const elements={root:{type:'VisualCard',props:{kind:'bar',title:'Monthly contribution',source:'Fixture',unit:'USD',orientation:'vertical'},children:[]}};rows.forEach(([label,value],i)=>{elements[`b${i}`]={type:'VisualRow',props:{label,value}};elements.root.children.push(`b${i}`)});window.renderResearchRegistry(target,{root:'root',elements})});
  await page.locator('#bars .catalog-bar-fill').nth(3).waitFor();
  await page.locator('#bars').getByRole('button',{name:'Source'}).click();
  const svgSource=await page.locator('#bars pre').innerText();
  assert.match(svgSource,/^<svg xmlns/,'the Source view is a standalone SVG');
  assert.match(svgSource,/Monthly contribution/,'the SVG names the chart');
  assert.equal(await page.locator('#bars').getByRole('button',{name:'Copy'}).count(),1,'Copy is offered beside Source');
  const fills=await page.locator('#bars .catalog-bar-fill').evaluateAll(nodes=>nodes.map(n=>({negative:n.classList.contains('negative'),image:getComputedStyle(n).backgroundImage})));
  assert.equal(fills.length,4,'four vertical bars');
  for(const f of fills)assert.match(f.image,f.negative?/^linear-gradient\((180deg, )?rgb/:/^linear-gradient\(0deg/,`${f.negative?'a loss fades downward':'a gain fades upward'} (${f.image.slice(0,40)})`);
  console.log('rich charts: label placement, floor areas and zero baselines passed');
}finally{await browser?.close();await new Promise(r=>server.close(r))}
