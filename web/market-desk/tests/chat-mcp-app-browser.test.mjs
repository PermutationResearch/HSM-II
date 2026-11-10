import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {researchResources} from '../research-mcp.mjs';
const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const script=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const host=await readFile(new URL('../../research/ui/mcp-app-host.bundle.js',import.meta.url),'utf8');
const resource=researchResources()[0];let calls=0;
const result={products:[{product:'trenches',status:'observation_stale',checked_at:1,stale:false,report:{signals:[{name:'Test signal',status:'observed',latest:{entity:'NVDA',at:1700000100,firing:true},observation_freshness:{status:'stale'},firing_change:true,firing_change_window:{entity:'NVDA',previous_at:1700000000,observed_at:1700000100},forward:{samples:0}}]}}],signals:[],comparisons:[],as_of:1};
const server=createServer(async(req,res)=>{
 if(req.url==='/chat.js'){res.setHeader('Content-Type','text/javascript');return res.end(script)}
 if(req.url==='/mcp-app-host.js'){res.setHeader('Content-Type','text/javascript');return res.end(host)}
 if(req.url==='/threads'){res.setHeader('Content-Type','application/json');return res.end('{"threads":[],"errors":[]}')}
 if(req.url==='/mcp-app-resource'){res.setHeader('Content-Type','application/json');return res.end(JSON.stringify({uri:resource.uri,mimeType:resource.mimeType,text:await resource.read()}))}
 if(req.url==='/mcp-app-tool'){calls++;res.setHeader('Content-Type','application/json');return res.end(JSON.stringify({content:[{type:'text',text:'ok'}],structuredContent:result,isError:false}))}
 if(req.url==='/ask'){for await(const _ of req){}res.setHeader('Content-Type','application/x-ndjson');return res.end(JSON.stringify({type:'mcp_app',resource_uri:resource.uri,arguments:{},data:result})+'\n'+JSON.stringify({type:'done'})+'\n')}
 res.setHeader('Content-Type','text/html');return res.end(html);
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try{browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});const page=await browser.newPage();await page.goto(`http://127.0.0.1:${server.address().port}/`);await page.getByLabel('Research question').fill('Open research workspace');await page.getByRole('button',{name:'Send'}).click();const frame=page.frameLocator('iframe[title="Research workspace MCP app"]');await frame.getByText('Connected',{exact:true}).waitFor({timeout:10000});await frame.getByText('Robinhood Trenches',{exact:true}).first().waitFor({timeout:10000});assert.equal(await frame.locator('#ask').isVisible(),false,'the ask box is hidden where the host cannot take a message from the app');await frame.locator('#strategy-map .path').first().waitFor({timeout:10000});assert.match(await frame.locator('#strategy-map .path').first().innerText(),/Test signal\s*→\s*Firing\s*→/,'evidence paths read as one text line per signal');assert.equal(await frame.locator('#strategy-map svg').count(),0,'no fixed-width boxes that clip in a narrow host');await frame.getByText('Entity: NVDA',{exact:true}).waitFor();await frame.getByText(/Endpoint states differ.*NVDA/).waitFor();assert.equal(await frame.getByText('Observation stale',{exact:true}).count(),1);await Promise.all([page.waitForResponse(r=>r.url().endsWith('/mcp-app-tool')),frame.getByRole('button',{name:'Refresh'}).click()]);assert.ok(calls>0,'app calls its MCP server through the host');assert.equal(await page.locator('iframe[title="Research workspace MCP app"]').getAttribute('sandbox'),'allow-scripts');console.log('MCP app host: real SDK handshake, tool result, read-only refresh and sandbox passed')}
finally{await browser?.close();await new Promise(resolve=>server.close(resolve))}
