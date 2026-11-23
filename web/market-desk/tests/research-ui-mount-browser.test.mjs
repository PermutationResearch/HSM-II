// research-ui mount API: a host page draws a research payload into its own element without the chat, adds a renderer
// for a new kind, and gets a clear error for an unknown kind or a duplicate. Fixture server; real client and registry.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:900,height:900}});page.setDefaultTimeout(8000);await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const r=await page.evaluate(()=>{
    const host=document.createElement('div');host.id='host';document.body.append(host);
    const out={kinds:researchUI.kinds().length,version:researchUI.version};
    researchUI.mount(host,{kind:'perp_open_interest',venue:'hyperliquid',symbol:'BTC',observed_at:1794136000,open_interest:42035.1,open_interest_usd:3189497488,mark_price:75877,note:'One side.'});
    out.mounted=host.querySelector('h3').textContent;out.line=host.querySelector('.book-top').textContent;
    researchUI.mount(host,{kind:'perp_open_interest',venue:'backpack',symbol:'BTC_USDC_PERP',observed_at:1794136000,open_interest:519.1,note:'n'});
    out.remounted=host.querySelectorAll('h3').length;
    researchUI.register('note_card',d=>{const p=document.createElement('p');p.textContent=d.text;return p});
    out.custom=researchUI.render({kind:'note_card',text:'hello'}).textContent;
    const err=f=>{try{f();return null}catch(e){return e.message}};
    out.unknown=err(()=>researchUI.render({kind:'nope'}));
    out.duplicate=err(()=>researchUI.register('perp_trades',()=>null));
    out.badName=err(()=>researchUI.register('Bad Kind',()=>null));
    out.frozen=err(()=>{'use strict';researchUI.render=null})!==null||researchUI.render!==null;
    return out;
  });
  assert.ok(r.kinds>=66,`${r.kinds} kinds`);
  assert.equal(r.version,1);
  assert.equal(r.mounted,'Hyperliquid · BTC open interest');
  assert.match(r.line,/42,035\.1 BTC · \$3\.19B at mark/);
  assert.equal(r.remounted,1,'mount replaces what was there');
  assert.equal(r.custom,'hello');
  assert.equal(r.unknown,'No research renderer for nope');
  assert.equal(r.duplicate,'perp_trades already has a renderer');
  assert.equal(r.badName,'kind must be a snake_case name');
  assert.ok(r.frozen,'the API object cannot be replaced');
  console.log('research-ui mount: ok');
}finally{await browser?.close();server.close()}
