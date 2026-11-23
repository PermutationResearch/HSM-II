// Real client + native EventSource + SQLite write notifications. No model or public API calls.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFileSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {createWorkspaceEvents} from '../research/workspace-events.mjs';
import {chromium,launchOptions} from './playwright-env.mjs';
const html=readFileSync(new URL('../../research/ui/local-workspace.html',import.meta.url));
const chat=readFileSync(process.env.RESEARCH_UI_TEST_SCRIPT||new URL('../../research/ui/chat-workspace.js',import.meta.url));
const registry=readFileSync(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url));
const home=mkdtempSync(join(tmpdir(),'workspace-events-browser-')),db=new DatabaseSync(join(home,'watches.sqlite')),cards=new DatabaseSync(join(home,'research-cards.sqlite'));
db.exec('PRAGMA journal_mode=WAL; CREATE TABLE counts(n INTEGER); INSERT INTO counts VALUES(1)');
cards.exec('CREATE TABLE cards(id TEXT,version INTEGER); INSERT INTO cards VALUES(\'interval-a\',1),(\'interval-b\',1),(\'on-open\',1),(\'frozen\',1)');
const policies={'interval-a':'interval','interval-b':'interval','on-open':'on_open',frozen:'frozen'},renderCalls=[];let deskReads=0,connections=0;
const deskState=()=>({active_watches:db.prepare('SELECT n FROM counts').get().n,unseen_alerts:1});
const events=createWorkspaceEvents({home,deskState,cards:()=>({cards:cards.prepare('SELECT * FROM cards').all()})});
const payload=id=>{const version=cards.prepare('SELECT version FROM cards WHERE id=?').get(id).version;return {kind:'research_card',card:{id,title:id,version,source:'macro_board',source_label:'Fixture',refresh:{policy:policies[id],minutes:5},status:policies[id]==='frozen'?'frozen':'live',rendered_at:Math.floor(Date.now()/1000),age_seconds:0},visual:{kind:'bar',title:id,rows:[{label:'Version',value:version}]}}};
const server=createServer(async(req,res)=>{
 if(req.url==='/chat.js'){res.setHeader('Content-Type','text/javascript');return res.end(chat)}
 if(req.url==='/research-registry.js'){res.setHeader('Content-Type','text/javascript');return res.end(registry)}
 if(req.url==='/mcp-app-host.js'){res.setHeader('Content-Type','text/javascript');return res.end('')}
 if(req.url==='/workspace-events'){connections++;return events.connect(req,res)}
 if(req.url==='/desk-state'){deskReads++;res.setHeader('Content-Type','application/json');return res.end(JSON.stringify(deskState()))}
 if(req.url==='/threads'){res.setHeader('Content-Type','application/json');return res.end(JSON.stringify({threads:[{id:'d407a306-cb3d-4726-bc7c-6572bb8b37cf',title:'Event fixture',turns:[{question:'Saved cards',events:Object.keys(policies).map(id=>({type:'evidence',name:'create_card',data:payload(id)}))}]}],errors:[]}))}
 if(req.url==='/card-render'){let body='';for await(const chunk of req)body+=chunk;const id=JSON.parse(body).card_id;renderCalls.push(id);res.setHeader('Content-Type','application/json');return res.end(JSON.stringify(payload(id)))}
 res.setHeader('Content-Type','text/html');res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
 browser=await chromium.launch(launchOptions({headless:true}));const page=await browser.newPage();page.setDefaultTimeout(8000);await page.clock.install();const errors=[];page.on('pageerror',e=>errors.push(e.message));await page.goto(`http://127.0.0.1:${server.address().port}/`);
 await page.getByRole('button',{name:'Desk: 1 watch, 1 alert',exact:true}).waitFor();if(await page.getByRole('button',{name:'Show sidebar',exact:true}).isVisible())await page.getByRole('button',{name:'Show sidebar',exact:true}).click();await page.getByRole('button',{name:'Event fixture',exact:true}).click();await page.locator('.research-card').nth(3).waitFor();assert.equal(connections,1);assert.equal(deskReads,2,'initial read plus a snapshot after the stream opens');
 db.exec('UPDATE counts SET n=2');await page.getByRole('button',{name:'Desk: 2 watches, 1 alert',exact:true}).waitFor();assert.equal(deskReads,3);
 cards.exec("UPDATE cards SET version=2 WHERE id='interval-a'");await page.locator('.research-card[data-card-id="interval-a"]').getByText(/v2$/).waitFor();assert.deepEqual(renderCalls,['interval-a'],'only the changed card refetches');
 cards.exec("UPDATE cards SET version=2 WHERE id='frozen'");
 // Break a real connection; changes made while disconnected must be reconciled on reconnect.
 events.close();db.exec('UPDATE counts SET n=3');cards.exec("UPDATE cards SET version=3 WHERE id='on-open'");await page.getByRole('button',{name:'Desk: 3 watches, 1 alert',exact:true}).waitFor();await page.locator('.research-card[data-card-id="on-open"]').getByText(/v3$/).waitFor();assert.equal(connections,2);assert.equal(renderCalls.filter(id=>id==='frozen').length,0,'frozen evidence is never refetched');
 const readsBeforeClock=deskReads,callsBeforeClock=renderCalls.length;await page.clock.fastForward(60_000);assert.equal(deskReads,readsBeforeClock,'the old minute poll is gone');assert.equal(renderCalls.length,callsBeforeClock);
 await page.clock.fastForward(4*60_000);await page.waitForFunction(n=>document.querySelectorAll('.research-card[data-status="live"]').length===n,3);await page.waitForTimeout(100);assert.deepEqual(renderCalls.slice(callsBeforeClock).sort(),['interval-a','interval-b'],'one shared clock refreshes due interval cards only');assert.equal(deskReads,readsBeforeClock);assert.deepEqual(errors,[]);
 await page.getByRole('button',{name:'New chat',exact:true}).click();cards.exec("UPDATE cards SET version=4 WHERE id='interval-a'");const beforeHidden=renderCalls.length;await page.clock.fastForward(5*60_000);await page.waitForTimeout(100);assert.equal(renderCalls.length,beforeHidden,'off-screen cards do not refetch');
 console.log('workspace events browser: immediate desk/card invalidation, reconnect, frozen evidence and shared refresh passed');
}finally{await browser?.close();events.close();await new Promise(r=>server.close(r));db.close();cards.close();rmSync(home,{recursive:true,force:true})}
