// Pasting an image into the research chat (2026-11-11): a pasted image shows as a thumbnail that can be removed, an
// image alone can be sent, and the request carries it as base64 with its type; the question then shows the thumbnail.
// Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const asked=[];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){let b='';for await(const c of req)b+=c;asked.push(JSON.parse(b));res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'answer',text:'The chart is red on the left.'},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
const paste=page=>page.evaluate(async()=>{const c=document.createElement('canvas');c.width=40;c.height=20;const g=c.getContext('2d');g.fillStyle='#f00';g.fillRect(0,0,20,20);g.fillStyle='#00f';g.fillRect(20,0,20,20);
  const blob=await new Promise(r=>c.toBlob(r,'image/png')),dt=new DataTransfer();dt.items.add(new File([blob],'chart.png',{type:'image/png'}));
  document.querySelector('#question').dispatchEvent(new ClipboardEvent('paste',{clipboardData:dt,bubbles:true,cancelable:true}))});
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:900}});page.setDefaultTimeout(8000);const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await paste(page);await page.locator('#image-strip .image-chip').waitFor();
  assert.equal(await page.locator('#image-strip .image-chip').count(),1,'the pasted image shows as a thumbnail');
  await page.getByRole('button',{name:'Remove chart.png'}).click();
  assert.equal(await page.locator('#image-strip .image-chip').count(),0,'Remove takes it off');
  assert.equal(await page.getByRole('button',{name:'Send'}).isDisabled(),true,'nothing to send');
  await paste(page);await page.locator('#image-strip .image-chip').waitFor();
  assert.equal(await page.getByRole('button',{name:'Send'}).isDisabled(),false,'an image alone can be sent');
  await page.getByRole('button',{name:'Send'}).click();await page.getByText('The chart is red on the left.').waitFor();
  const body=asked.at(-1);
  assert.equal(body.images?.length,1);
  assert.deepEqual([body.images[0].name,body.images[0].media_type,/^[A-Za-z0-9+/]+=*$/.test(body.images[0].data)],['chart.png','image/png',true]);
  assert.match(body.question,/attached image/,'an image without words gets a question');
  assert.equal(await page.locator('.turn-images img').count(),1,'the question shows its thumbnail');
  assert.equal(await page.locator('#image-strip .image-chip').count(),0,'the composer is cleared after sending');
  assert.deepEqual(errors,[]);
  console.log('image paste browser: ok');
}finally{await browser?.close();server.close()}
