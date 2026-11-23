// Saved conversations with one unreadable file (live, 2026-11-13): a conversation store left empty by a disk I/O error
// made /threads report one error, and the client threw before drawing the list, so all 230 conversations vanished from
// the sidebar. The list now draws and the notice still says some could not be read. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium,launchOptions} from './playwright-env.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const threads={threads:[{id:'11111111-1111-4111-8111-111111111111',title:'How much of NVDA is the market',updated_at:1794500000,turns:[{question:'How much of NVDA is the market',events:[{type:'answer',text:'Mostly value.'}]}]},{id:'22222222-2222-4222-8222-222222222222',title:'Fundamentals as of June',updated_at:1794400000,turns:[{question:'Fundamentals as of June',events:[{type:'answer',text:'Filed in May.'}]}]}],errors:['6a8a9311-5bcb-4d7d-8b38-02f92ebad058.sqlite']};
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'||req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end(JSON.stringify(threads))}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch(launchOptions({headless:true}));
  const page=await browser.newPage({viewport:{width:1200,height:800}});const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.locator('#threads').getByText('How much of NVDA is the market').waitFor({timeout:8000});
  assert.equal(await page.locator('#threads .thread').count(),2,'both readable conversations are listed');
  assert.match(await page.locator('#composer-hint').innerText(),/Some saved conversations could not be read/);
  assert.deepEqual(errors,[]);
  console.log('thread list with errors browser: ok');
}finally{await browser?.close();server.close()}
