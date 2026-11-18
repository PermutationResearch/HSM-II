import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const js=await readFile(process.env.RESEARCH_CHAT_SCRIPT||new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
let disconnected=false;
const server=createServer(async(req,res)=>{
 if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(js)}
 if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
 if(req.url==='/ask'){for await(const _ of req){}res.writeHead(200,{'content-type':'application/x-ndjson'});res.write('{"type":"step","text":"Checking"}\n');res.on('close',()=>{disconnected=true});return}
 res.setHeader('content-type','text/html');res.end(html);
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try{
 browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});const page=await browser.newPage();await page.goto(`http://127.0.0.1:${server.address().port}/`);
 await page.getByLabel('Research question').fill('Inspect the book');await page.getByRole('button',{name:'Send'}).click();await page.getByText('Checking',{exact:true}).waitFor();
 await page.getByRole('button',{name:'Stop research'}).click();await page.getByText('Stopped watching this turn.',{exact:true}).waitFor({timeout:3000});
 await assertEventually(()=>disconnected);assert.equal(await page.getByRole('button',{name:'Send'}).isVisible(),true);
}finally{await browser?.close();await new Promise(resolve=>server.close(resolve));}
async function assertEventually(check){for(let i=0;i<30;i++){if(check())return;await new Promise(resolve=>setTimeout(resolve,50))}assert.fail('server did not observe disconnect')}
