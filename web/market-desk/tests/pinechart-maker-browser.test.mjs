import assert from 'node:assert/strict';
import {mkdtempSync,rmSync,writeFileSync,chmodSync} from 'node:fs';
import {tmpdir,homedir} from 'node:os';
import {join} from 'node:path';
import {createHash} from 'node:crypto';
import {gzipSync} from 'node:zlib';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const home=mkdtempSync(join(tmpdir(),'maker-browser-'));let child,browser;
try {
 const market={id:1,coin:'#10',target:100,title:'Fixture',expiry:1200000,quoteToken:'USDC'};
 const events=[{type:'start',time:1000,market,source:'0xArchive',archiveTradeClassification:'direction-v1'},{type:'book',time:10000,market,book:{bid:.4,ask:.6,timestamp:10000}},{type:'book',time:30000,market,book:{bid:.45,ask:.55,timestamp:30000}},{type:'settlement',time:1200001,market,fraction:1}];
 const recording=join(home,'classified-1.jsonl.gz'),bytes=gzipSync(events.map(JSON.stringify).join('\n')+'\n');writeFileSync(recording,bytes);
 const hash=createHash('sha256').update(bytes).digest('hex'),args={id:'1',expected_file_sha256:hash,scenarios_json:JSON.stringify([{name:'Fixture policy',latencyMs:100,fillFraction:.25,feeBps:10}])};
 const question='Replay the maker fixture',bin=join(home,'codex-fixture');
 writeFileSync(bin,`#!/usr/bin/env node
let buffer='';process.stdin.on('data',chunk=>{buffer+=chunk;let i;while((i=buffer.indexOf('\\n'))>=0){const m=JSON.parse(buffer.slice(0,i));buffer=buffer.slice(i+1);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'fixture'}}}));if(m.id===3){const hasTool=m.params.input[0].text.includes('\\"role\\":\\"tool\\"');const response=hasTool?{content:'The simulated replay is complete.',tool_calls:[]}:{content:'',tool_calls:[{name:'replay_pinechart_maker',arguments_json:${JSON.stringify(JSON.stringify(args))}}]};console.log(JSON.stringify({method:'item/agentMessage/delta',params:{delta:JSON.stringify(response)}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'completed'}}}));}}});
`);chmodSync(bin,0o700);
 child=spawn(process.execPath,['research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,RESEARCH_CODEX_BIN:bin,MARKET_DESK_HOME:home,MARKET_DESK_RESEARCH_STORE:join(home,'harness.sqlite'),PINECHART_MAKER_RECORDINGS:home,PINECHART_RESEARCH_PROJECT:process.env.PINECHART_RESEARCH_PROJECT||join(homedir(),'pinechart'),RESEARCH_WORKSPACE_PORT:'0',IRONFLOW_HIP4_RESEARCH_DATASET:''},stdio:['ignore','pipe','pipe']});
 const url=await new Promise((resolve,reject)=>{let out='',errors='';const timer=setTimeout(()=>reject(Error(`Server did not start: ${errors}`)),15000);child.on('error',reject);child.stderr.on('data',chunk=>{errors+=chunk});child.stdout.on('data',chunk=>{out+=chunk;const match=out.match(/Research workspace: (http:\/\/[^\s]+)/);if(match){clearTimeout(timer);resolve(match[1])}});child.on('exit',code=>{clearTimeout(timer);reject(Error(`Server exited ${code}: ${errors}`))})});
 const thread='a1504cdd-152e-4544-90ef-fad4f0fc516a',turn=await fetch(new URL('ask',url),{method:'POST',headers:{origin:new URL(url).origin,'content-type':'application/json'},body:JSON.stringify({thread_id:thread,question,provider:'codex'})});
 const output=(await turn.text()).split('\n').filter(Boolean).map(JSON.parse);assert.ok(output.some(event=>event.type==='done'),'chat turn completes');assert.ok(output.some(event=>event.type==='ui_spec'&&event.spec?.elements?.root?.props?.title==='Pinechart modeled maker scenarios'),'turn streams the replay table');
 rmSync(recording);
 browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',args:['--disk-cache-size=1']});
 const context=await browser.newContext({viewport:{width:390,height:844}}),page=await context.newPage();await page.goto(url);await page.locator('#show-sidebar').click();await page.getByRole('button',{name:question,exact:true}).click();
 await page.getByText('Pinechart modeled maker scenarios',{exact:true}).waitFor({timeout:10000});assert.ok(await page.getByText('Fixture policy',{exact:true}).count(),'the saved scenario is visible');assert.ok(await page.getByText(/not observed fills or portfolio returns/i).count(),'the simulated nature is visible');
 const grid=page.locator('.research-grid-wrap');assert.equal(await grid.count(),1);assert.equal(await grid.evaluate(node=>node.scrollWidth<=node.clientWidth),true,'the mobile table itself does not need horizontal scrolling');
 for(const label of ['Quote · latency · fill · fee','Modeled fees','Settled P&L','Hold pairs baseline','No-trade baseline','Settlement','Largest book gap (ms)','Recorded warnings'])assert.equal(await grid.locator(`td[data-label="${label}"]`).count(),1,`${label} remains identified on mobile`);
 assert.match(await grid.locator('td[data-label="Quote · latency · fill · fee"]').innerText(),/midpoint/);
 assert.equal(await grid.locator('td[data-label="Settlement"]').innerText(),'settled');assert.equal(await grid.locator('td[data-label="Hold pairs baseline"]').innerText(),'-0.02');
 assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth),true,'mobile conversation does not overflow horizontally');await context.close();
 console.log('Pinechart maker browser: streamed result restored without source recording');
} finally {await browser?.close();if(child){child.kill('SIGTERM');if(child.exitCode===null)await once(child,'exit')}rmSync(home,{recursive:true,force:true})}
