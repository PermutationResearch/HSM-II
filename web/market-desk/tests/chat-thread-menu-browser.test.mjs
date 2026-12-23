// The sidebar's chat menu and the prompt copy button (2026-11-09). Right-click a chat: rename it in place, pin it to the
// top, delete it after a confirmation; the server gets each change and a reload keeps the server's titles and pins.
// Hovering a prompt shows a copy button under it that puts the prompt on the clipboard. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const ids=['c407a306-cb3d-4726-bc7c-6572bb8b37cf','0c0e51f9-d566-4b3a-baac-b14896529e07','33ded6b0-38a4-43d5-85a4-3af752bf3b6e'];
const store=new Map(ids.map((id,i)=>[id,{id,title:['BTC funding question','Unemployment markets','Renderer catalog lookup'][i],turns:[{question:['What is BTC funding?','Top unemployment markets','Which renderer draws a book?'][i],events:[{type:'answer',text:`Answer ${i}.`}]}]}]));
const posts=[];
const server=createServer(async(req,res)=>{
  const json=v=>{res.setHeader('content-type','application/json');res.end(JSON.stringify(v))};
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads')return json({threads:[...store.values()],errors:[]});
  if(['/thread-rename','/thread-pin','/thread-delete'].includes(req.url)){let b='';for await(const c of req)b+=c;const body=JSON.parse(b),t=store.get(body.thread_id);posts.push([req.url,body]);if(!t){res.statusCode=400;return json({error:'Conversation not found'})}
    if(req.url==='/thread-rename'){t.title=body.title;t.renamed=true}else if(req.url==='/thread-pin'){if(body.pinned)t.pinned=true;else delete t.pinned}else store.delete(body.thread_id);return json({})}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const context=await browser.newContext({viewport:{width:1100,height:900}});await context.grantPermissions(['clipboard-read','clipboard-write'],{origin:`http://127.0.0.1:${server.address().port}`});
  const page=await context.newPage();page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const titles=()=>page.locator('#threads .thread').evaluateAll(es=>es.map(e=>(e.classList.contains('pinned')?'pinned:':'')+e.textContent));
  await page.locator('#threads .thread',{hasText:'Unemployment markets'}).waitFor();
  // Rename in place.
  await page.locator('#threads .thread',{hasText:'BTC funding question'}).click({button:'right'});
  assert.equal(await page.getByRole('menu').count(),1,'right-click opens the chat menu');
  assert.deepEqual(await page.getByRole('menuitem').allInnerTexts(),['Rename','Pin to top','Copy as Markdown','Delete'],'the menu offers rename, pin, copy and delete');
  await page.getByRole('menuitem',{name:'Rename'}).click();
  const input=page.getByRole('textbox',{name:'Chat name'});assert.equal(await input.inputValue(),'BTC funding question','rename starts from the current title');
  await input.fill('  Perp   funding  ');await input.press('Enter');
  await page.locator('#threads .thread',{hasText:'Perp funding'}).waitFor();
  assert.deepEqual(posts.at(-1),['/thread-rename',{thread_id:ids[0],title:'Perp funding'}],'the server receives the trimmed title');
  // Escape cancels a rename.
  await page.locator('#threads .thread',{hasText:'Perp funding'}).click({button:'right'});await page.getByRole('menuitem',{name:'Rename'}).click();
  await page.getByRole('textbox',{name:'Chat name'}).fill('Discarded');await page.getByRole('textbox',{name:'Chat name'}).press('Escape');
  assert.equal(await page.locator('#threads .thread',{hasText:'Discarded'}).count(),0,'Escape keeps the old title');
  // Pin from the row's ⋯ button and keyboard navigation in the menu.
  const row=page.locator('#threads .thread-row',{hasText:'Renderer catalog lookup'});await row.hover();await row.getByRole('button',{name:'More actions'}).click();
  await page.keyboard.press('ArrowDown');assert.equal(await page.evaluate(()=>document.activeElement.textContent),'Pin to top','arrow keys move through the menu');
  await page.keyboard.press('Enter');
  assert.equal((await titles())[0],'pinned:Renderer catalog lookup','a pinned chat moves to the top');
  assert.deepEqual(posts.at(-1),['/thread-pin',{thread_id:ids[2],pinned:true}],'the server records the pin');
  await page.keyboard.press('Escape');
  // Delete asks first; Cancel keeps the chat.
  await page.locator('#threads .thread',{hasText:'Unemployment markets'}).click({button:'right'});await page.getByRole('menuitem',{name:'Delete'}).click();
  const dialog=page.getByRole('dialog',{name:'Delete chat'});assert.ok(await dialog.isVisible(),'delete asks for confirmation');
  await dialog.getByRole('button',{name:'Cancel'}).click();assert.equal(await page.locator('#threads .thread',{hasText:'Unemployment markets'}).count(),1,'Cancel keeps the chat');
  await page.locator('#threads .thread',{hasText:'Unemployment markets'}).click({button:'right'});await page.getByRole('menuitem',{name:'Delete'}).click();await page.getByRole('dialog',{name:'Delete chat'}).getByRole('button',{name:'Delete'}).click();
  await page.locator('#threads .thread',{hasText:'Unemployment markets'}).waitFor({state:'detached'});
  assert.deepEqual(posts.at(-1),['/thread-delete',{thread_id:ids[1]}],'the server is asked to delete it');
  // A fresh browser keeps the server's titles and pins.
  const fresh=await browser.newPage({viewport:{width:1100,height:900}});await fresh.goto(`http://127.0.0.1:${server.address().port}/`);await fresh.locator('#threads .thread',{hasText:'Perp funding'}).waitFor();
  assert.deepEqual(await fresh.locator('#threads .thread').evaluateAll(es=>es.map(e=>(e.classList.contains('pinned')?'pinned:':'')+e.textContent)),['pinned:Renderer catalog lookup','Perp funding'],'titles, pins and deletions come back from the server');
  await fresh.close();
  // The prompt copy button shows on hover and copies the prompt.
  await page.locator('#threads .thread',{hasText:'Perp funding'}).click();
  const copy=page.getByRole('button',{name:'Copy prompt'});assert.equal(await copy.evaluate(e=>getComputedStyle(e.parentElement).opacity),'0','the copy button is hidden until the prompt is hovered');
  await page.locator('.user-turn .user').hover();await page.waitForTimeout(200);assert.equal(await copy.evaluate(e=>getComputedStyle(e.parentElement).opacity),'1','hovering the prompt shows the copy button');
  await copy.click();assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),'What is BTC funding?','the prompt is on the clipboard');
  assert.equal(await page.getByRole('button',{name:'Copied'}).count(),1,'the button confirms the copy');
  // Copy as Markdown.
  await page.locator('#threads .thread',{hasText:'Perp funding'}).click({button:'right'});await page.getByRole('menuitem',{name:'Copy as Markdown'}).click();
  assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),'# Perp funding\n\n## What is BTC funding?\n\nAnswer 0.\n','the chat is copied as Markdown');
}finally{await browser?.close();server.close()}
