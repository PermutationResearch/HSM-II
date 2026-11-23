import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {createChatMemory} from '../research/chat-memory.mjs';

const home=mkdtempSync(join(tmpdir(),'research-compact-integration-'));
const id='c407a306-cb3d-4726-bc7c-6572bb8b37cf';
const modelCall=async()=>({content:'Short summary.'});
let child,browser;
async function start(){
 child=spawn(process.execPath,[process.env.RESEARCH_SERVER_SCRIPT||'research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,MARKET_DESK_HOME:home,MARKET_DESK_RESEARCH_STORE:join(home,'fixture.sqlite'),IRONFLOW_HIP4_RESEARCH_DATASET:''},stdio:['ignore','pipe','pipe']});
 let output='';
 for await(const chunk of child.stdout){output+=chunk;const url=output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0];if(url)return url;}
 throw Error('Workspace exited before becoming ready');
}
async function stop(){if(!child||child.exitCode!==null)return;child.kill('SIGTERM');await once(child,'exit');child=null;}
try {
 let store=createChatMemory({home,modelCall}),memory=store.open(id);
 memory.append(Array.from({length:8},(_,i)=>({kind:i%2?'talk':'user',text:`Message ${i}: ${'detail '.repeat(50)}`})));
 await memory.idle();const before=memory.snapshot().view.bytes;store.close();
 const url=await start();browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
 const page=await browser.newPage();await page.goto(url);
 await page.getByRole('button',{name:/Message 0:/}).click();await page.getByLabel('Research tools').click();
 const response=page.waitForResponse(r=>r.url()===url+'compact-context');await page.getByRole('button',{name:'Compact context'}).click();
 const reply=await response;assert.equal(reply.status(),200,await reply.text());const result=await reply.json();
 assert.equal(result.before_bytes,before);assert.ok(result.after_bytes<before);assert.equal(result.provider_compacted,false);
 await page.getByRole('status').filter({hasText:'Original messages retained.'}).waitFor();
 await browser.close();browser=null;await stop();
 await start();await stop();
 store=createChatMemory({home,modelCall});memory=store.open(id);assert.equal(memory.snapshot().view.bytes,result.after_bytes);assert.match(store.readMessage(id,{message_id:0}).text,/Message 0/);store.close();
} finally {await browser?.close();await stop();rmSync(home,{recursive:true,force:true});}
