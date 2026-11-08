import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8'),chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8'),registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const hash='a'.repeat(64),thread='49e85248-1950-46f7-8f2f-6603bdbe129f',rule=(id)=>({id,name:`Rule ${id}`,retired:false,frozen_at:1700000000,monitor_from:1700000000,rule:[{id:'midpoint',op:'>',value:.5}]}),first={product:'pinechart_shadow_history',offset:0,limit:1,total_signals:2,next_offset:1,source_sha256:hash,signals:[rule('one')]},second={...first,offset:1,next_offset:null,signals:[rule('two')]};
let requests=0,posted;const server=createServer(async(req,res)=>{
 if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
 if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end(JSON.stringify({threads:[{id:thread,title:'Catalog',turns:[{question:'Saved rules',events:[{type:'evidence',name:'list_workspace_signals',data:first}]}]}],errors:[]}))}
 if(req.url==='/workspace-signal-page'){let body='';for await(const chunk of req)body+=chunk;posted=JSON.parse(body);res.setHeader('content-type','application/json');if(++requests===1){res.statusCode=400;return res.end(JSON.stringify({error:'Catalog changed; restart pagination'}))}return res.end(JSON.stringify({...second,journaled:true}))}
 res.setHeader('content-type','text/html');res.end(html);
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try{
 browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});const page=await browser.newPage({viewport:{width:390,height:844}});page.setDefaultTimeout(5000);await page.goto(`http://127.0.0.1:${server.address().port}/`);if(await page.getByRole('button',{name:'Show sidebar'}).isVisible())await page.getByRole('button',{name:'Show sidebar'}).click();await page.getByRole('button',{name:'Catalog',exact:true}).click();
 await page.getByText('Rule one').waitFor();await page.getByRole('button',{name:'Next catalog page'}).click();await page.getByText('Catalog changed; restart pagination').waitFor();assert.equal(await page.getByRole('button',{name:'Next catalog page'}).isEnabled(),true);
 await page.getByRole('button',{name:'Next catalog page'}).click();await page.getByText('Rule two').waitFor();await page.getByText('Catalog page saved in this conversation.').waitFor();assert.deepEqual(posted,{thread_id:thread,product:first.product,offset:1,limit:1,expected_source_sha256:hash});assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
 console.log('workspace catalog: paging, changed snapshot and mobile presentation passed');
}finally{await browser?.close();await new Promise(resolve=>server.close(resolve))}
