import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {visualSpecStream} from '../../research/core/json-runtime/visual-catalog.mjs';
import {researchMarketPulse} from '../research/market-pulse.mjs';
import {presentationHints} from '../../research/core/presentation-hints.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const visual=(kind,title,extra)=>({kind,title,source:'Contract fixture',unit:'units',...extra});
const specs=[
  visual('treemap','Fixture treemap',{rows:[{group:'Venue',label:'A',value:3},{group:'Venue',label:'B',value:2}]}),
  visual('time_series','Fixture recorded prices',{rows:[{label:'Start',at:100,value:2},{label:'End',at:500,value:4}]}),
  visual('stacked_area','Fixture stacked area',{rows:[{label:'T1',at:100,group:'A',value:2},{label:'T1',at:100,group:'B',value:3},{label:'T2',at:200,group:'A',value:4},{label:'T2',at:200,group:'B',value:0}]}),
  visual('area','Fixture area',{rows:[{label:'Start',at:100,value:2},{label:'Middle',at:200,value:4},{label:'End',at:500,value:3}]}),
  visual('scatter','Fixture scatter',{rows:[{label:'A',x:1,y:2},{label:'B',x:2,y:3}]}),
  visual('time_series','Fixture paired equity',{series_names:['Rule','Buy and hold'],rows:[{label:'Day 1',at:1700000000,value:100,after:100},{label:'Day 2',at:1700086400,value:102,after:110}]}),
  visual('waterfall','Fixture waterfall',{rows:[{label:'Start',value:10},{label:'Fees',value:-1}]}),
  visual('heatmap','Fixture heatmap',{rows:[{group:'Mon',label:'AM',value:4},{group:'Mon',label:'PM',value:2}]}),
  visual('histogram','Fixture histogram',{rows:[{label:'0–100 ms',value:2},{label:'100–200 ms',value:3}]}),
  visual('table','Fixture table',{rows:[{label:'Revenue',before:10,after:12}]}),
  visual('cost_simulator','Fixture simulator',{inputs:{users:200,active_pct:20,ram_gb:8,disk_gb:50,price:39,host_cost:302,host_ram:200,storage_per_gb:.035,fixed_cost:750}}),
  visual('scatter_3d','Fixture 3D scatter',{rows:[{label:'A',x:1,y:3,z:2},{label:'B',x:2,y:4,z:3},{label:'C',x:4,y:2,z:5}]}),
];
const pulse=researchMarketPulse([{product:'trenches',status:'ok',checked_at:2000,report:{signals:[{id:'nvda',name:'NVDA rule',status:'observed',calculation_version:'matched',latest:{entity:'NVDA',at:1995,firing:true},observation_freshness:{status:'stale'}}]}},{product:'polymarket',status:'ok',checked_at:2000,report:{errors:[]}}],2000,[{id:'watch',name:'Outcome watch',active:true,token_id:'123',threshold:.5,op:'>',latest:{observed_at:1995,midpoint:.7,firing:true}}]);
specs.push(presentationHints('research_market_pulse',pulse).available[0].visual);
specs.push(presentationHints('list_workspace_signals',{product:'pinechart_shadow_history',signals:[{id:'fixture-one',name:'Midpoint rule',retired:false,frozen_at:1700000000,monitor_from:1700001000,rule:[{id:'midpoint',op:'>',value:.5}]},{id:'fixture-two',name:'Retired rule',retired:true,frozen_at:1700000000,monitor_from:1700000000,rule:[{id:'spread',op:'<=',value:.1}]}]}).available[0].visual);
specs.push(presentationHints('audit_threshold_search',{schema:'research-threshold-search-audit/v1',experiment_id:'fixture',snapshot_sha256:'a'.repeat(64),trials:2,unique_specs:2,duplicate_draws:0,eligible_candidates:1,outcome:{unit:'percentage_points'},costs:{description:'Fixture costs'},note:'Validation only; not independent forward evidence.',draws:[{draw:1,spec:[{id:'spread',op:'>',q:.5}],occurrences:1,eligible:true,fold_mean:.2,rank:1},{draw:2,spec:[{id:'midpoint',op:'<=',q:.8}],occurrences:1,eligible:false,fold_mean:null,rank:null}]}).available[0].visual);
const report={title:'Fixture PDF report',illustrative:true,sections:[{heading:'Evidence',body:'Fixture text.'}],sources:['Contract fixture']};
const events=[{type:'book',data:{symbol:'BTC_USDC',best_bid:99,best_ask:101,observed_at:1700000000,note:'Fixture snapshot'}},{type:'macro',data:{quotes:[{label:'BTC',price:100,change_pct:2}],observed_at:1700000000,note:'Fixture snapshot'}},...specs.map((input,index)=>({type:'ui_spec',stream_id:`fixture-${index}`,spec:[...visualSpecStream(input)].at(-1)})),{type:'pdf_report',data:report},{type:'answer',text:'Fixture research complete.'}];
events.unshift({type:'monitor',data:[{product:'trenches',status:'observation_stale',checked_at:1700000200,report:{signals:[{name:'NVDA rule',latest:{entity:'NVDA',at:1700000100,firing:true},observation_freshness:{status:'stale'},firing_change:true,firing_change_window:{entity:'NVDA',previous_at:1700000000,observed_at:1700000100}}]}},{product:'thelma_pipeline',status:'ok',checked_at:1794089046,report:{status:'ok',filename:'pipeline-postmarket-20261106T221308Z.log'}},{product:'thelma_pipeline',status:'failed',checked_at:1794089046,report:{status:'failed',failure:'missing_python_dependency',missing_module:'yaml',filename:'pipeline-postmarket-20261106T221308Z.log'}}]});
events.unshift({type:'evidence',name:'review_workspace_catalog',data:{product:'trenches',signals:[{name:'NVDA rule',status:'observed',latest:{entity:'NVDA',at:1700000100,firing:true},observation_freshness:{status:'stale'},firing_change:true,firing_change_window:{entity:'NVDA',previous_at:1700000000,observed_at:1700000100}}]}});
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end(JSON.stringify({threads:[{id:'49e85248-1950-46f7-8f2f-6603bdbe129f',title:'Saved contract fixture',turns:[{question:'Fixture question',events}]}],errors:[]}))}
  if(req.url==='/ask'){for await(const _ of req){}res.writeHead(200,{'content-type':'application/x-ndjson'});res.write(JSON.stringify({type:'answer_preview',text:'Reading fixture evidence'})+'\n');res.write(JSON.stringify({type:'visual_preview',data:visual('scatter','Fixture preview',{rows:[{label:'A',x:1,y:2}]})})+'\n');setTimeout(()=>res.end([{type:'preview_clear'},...events,{type:'done'}].map(item=>JSON.stringify(item)).join('\n')+'\n'),800);return}
  if(req.url==='/pdf-report'){res.writeHead(503);return res.end('Fixture PDF unavailable')}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',args:['--disk-cache-size=1','--media-cache-size=1']});
  const page=await browser.newPage({viewport:{width:390,height:844}});page.setDefaultTimeout(8000);await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Show fixture evidence');await page.getByRole('button',{name:'Send'}).click();
  await page.getByLabel('Draft answer').waitFor();await page.getByLabel('Draft answer').getByText('Reading fixture evidence').waitFor();assert.match(await page.getByLabel('Draft answer').innerText(),/Reading fixture evidence/,'the draft shows the preview once revealed (letter by letter, 2026-11-12)');await page.getByRole('heading',{name:'Fixture preview'}).waitFor();
  await page.getByText('Fixture research complete.').waitFor();assert.equal(await page.getByLabel('Draft answer').count(),0);assert.equal(await page.getByRole('heading',{name:'Fixture preview'}).count(),0);
  assert.equal(await page.getByText(/NVDA rule · Last eligible observation.*NVDA.*stale/).count(),1);assert.equal(await page.getByText(/Endpoint states differ.*NVDA.*Intermediate changes may be missed/).count(),2);assert.match(await page.locator('.kind-data_grid').filter({has:page.getByRole('heading',{name:'Forward signal review'})}).innerText(),/NVDA/);
  assert.equal(await page.getByText(/Latest recorded THELMA pipeline run started at .* and completed/).count(),1);
  assert.equal(await page.getByText(/Latest recorded THELMA pipeline run started at .* and failed: a missing Python dependency \(yaml\)/).count(),1);
  const pulseCard=page.locator('.kind-data_grid').filter({has:page.getByRole('heading',{name:'Monitored signal pulse'})});assert.match(await pulseCard.innerText(),/NVDA/);assert.match(await pulseCard.innerText(),/unknown/i);assert.match(await pulseCard.innerText(),/stale/i);assert.match(await pulseCard.innerText(),/Midpoint > 0\.5/);assert.match(await pulseCard.innerText(),/0\.7/);
  const catalog=page.locator('.kind-data_grid').filter({has:page.getByRole('heading',{name:'Saved research rules'})});assert.match(await catalog.innerText(),/Midpoint rule/);assert.match(await catalog.innerText(),/midpoint > 0\.5/);assert.match(await catalog.innerText(),/Retired/);assert.match(await catalog.innerText(),/2023-11-14T22:30:00.000Z/);
  const audit=page.locator('.kind-data_grid').filter({has:page.getByRole('heading',{name:'Threshold search coverage'})});assert.match(await audit.innerText(),/spread > training quantile 0\.5/);assert.match(await audit.innerText(),/Validation mean/);assert.match(await audit.innerText(),/not independent forward evidence/i);
  for(const title of ['Backpack · BTC_USDC','Macro board',...specs.map(item=>item.title),'Fixture PDF report'])assert.equal(await page.getByRole('heading',{name:title,exact:true}).count(),1,`${title} renders in the conversation`);
  assert.match(await page.getByRole('article').filter({has:page.getByRole('heading',{name:'Backpack · BTC_USDC'})}).innerText(),/Best bid 99.*Best ask 101/);assert.match(await page.locator('.macro-card').innerText(),/BTC[\s\S]*100[\s\S]*\+2%/);
  const scatter=page.locator('.kind-scatter_3d'),before=await scatter.locator('circle').first().getAttribute('cx');await scatter.getByLabel('Rotate 3D chart').press('ArrowRight');assert.notEqual(await scatter.locator('circle').first().getAttribute('cx'),before,'3D fixture responds to keyboard rotation');
  const paired=page.getByRole('article').filter({has:page.getByRole('heading',{name:'Fixture paired equity'})});assert.equal(await paired.locator('polyline').count(),2,'both series render on the same axes');assert.equal(await paired.getByRole('button',{name:'Area',exact:true}).count(),0,'paired comparisons retain both series');assert.match(await paired.innerText(),/Rule/);assert.match(await paired.innerText(),/Buy and hold/);assert.equal(await paired.getByRole('button',{name:/Day 2 · Buy and hold: 110/}).count(),1,'benchmark value is available to assistive technology');
  const series=page.getByRole('article').filter({has:page.getByRole('heading',{name:'Fixture recorded prices'})});await series.getByRole('button',{name:'Area',exact:true}).click();assert.equal(await series.locator('.plot-area').count(),1,'area mode draws one zero-baseline fill');assert.match(await series.innerText(),/zero baseline/i);assert.match(await series.innerText(),/Contract fixture/);await series.getByRole('button',{name:'Line',exact:true}).click();assert.equal(await series.locator('.plot-area').count(),0,'line mode has no zero-baseline fill');assert.equal(await series.getByRole('button',{name:/End: 4/}).count(),1);
  const stacked=page.locator('.kind-stacked_area');assert.equal(await stacked.locator('polygon').count(),2);await stacked.getByRole('button',{name:/T2 · B: 0/}).focus();assert.match(await stacked.innerText(),/T2 · B: 0/);
  const area=page.locator('.kind-area');assert.equal(await area.locator('polygon').count(),1,'area fill is rendered once');const positions=await area.locator('.plot-point').evaluateAll(nodes=>nodes.map(node=>Number(node.getAttribute('cx'))));assert.ok(positions[1]-positions[0]<(positions[2]-positions[1]),'timestamps control horizontal spacing');await area.getByRole('button',{name:/Middle: 4/}).focus();assert.match(await area.innerText(),/Middle: 4/);
  const pdf=page.locator('.pdf-report-card');assert.match(await pdf.innerText(),/Illustrative report/);await pdf.getByText('Read report text').click();assert.match(await pdf.innerText(),/Fixture text/);assert.ok(await page.getByRole('button',{name:'Download PDF'}).count());
  assert.ok(await series.locator('.chart-end').isVisible(),'the default rich style tags the newest value');
  await page.locator('details.workspace-menu > summary').click();await page.locator('#chart-style').click();
  assert.equal(await page.evaluate(()=>document.documentElement.dataset.chartStyle),'plain');assert.match(await page.locator('#chart-style-state').innerText(),/Plain/);
  assert.equal(await series.locator('.chart-end').isVisible(),false,'plain style hides the rich layer');assert.equal(await page.locator('.chart-rich:visible').count(),0,'no rich mark is visible in plain style');
  await page.locator('#chart-style').click();assert.equal(await page.evaluate(()=>document.documentElement.dataset.chartStyle),'rich');await page.keyboard.press('Escape');
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),'contract fixtures fit the mobile viewport');
  await page.setViewportSize({width:1280,height:800});assert.match(await catalog.innerText(),/midpoint > 0\.5/);assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),'catalog fits the desktop viewport');
  const context=await browser.newContext({viewport:{width:390,height:844}}),restored=await context.newPage();restored.setDefaultTimeout(8000);await restored.goto(`http://127.0.0.1:${server.address().port}/`);if(await restored.getByRole('button',{name:'Show sidebar'}).isVisible())await restored.getByRole('button',{name:'Show sidebar'}).click();await restored.getByRole('button',{name:'Saved contract fixture'}).click();for(const title of ['Backpack · BTC_USDC','Macro board',...specs.map(item=>item.title),'Fixture PDF report'])assert.equal(await restored.getByRole('heading',{name:title,exact:true}).count(),1,`${title} restores without local storage`);await context.close();
  console.log('research visual contracts: cards, previews, mobile and fresh-context restoration passed');
}finally{await browser?.close();await new Promise(resolve=>server.close(resolve))}
