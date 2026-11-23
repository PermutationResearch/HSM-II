import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const js=await readFile(process.env.RESEARCH_CHAT_SCRIPT||new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const id='c407a306-cb3d-4726-bc7c-6572bb8b37cf';let request;
const server=createServer(async(req,res)=>{
 if(req.url==='/chat.js'){res.setHeader('Content-Type','text/javascript');return res.end(js)}
 if(req.url==='/threads'){res.setHeader('Content-Type','application/json');return res.end(JSON.stringify({threads:[{id,title:'Saved research',turns:[]}],errors:[]}))}
 if(req.url==='/compact-context'){let body='';for await(const chunk of req)body+=chunk;request=JSON.parse(body);res.setHeader('Content-Type','application/json');return res.end(JSON.stringify({before_bytes:1000,after_bytes:500,provider_compacted:false}))}
 res.writeHead(200,{'Content-Type':'text/html'}).end(html);
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try {
 browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
 const page=await browser.newPage();await page.goto(`http://127.0.0.1:${server.address().port}/`);
 await page.getByRole('button',{name:'Saved research'}).click();
 await page.getByLabel('Research tools').click();await page.getByRole('button',{name:'Compact context'}).click();
 await page.getByRole('status').filter({hasText:'1,000 → 500 bytes'}).waitFor({timeout:3000});
 assert.equal(request.thread_id,id);
} finally {await browser?.close();await new Promise(resolve=>server.close(resolve));}
