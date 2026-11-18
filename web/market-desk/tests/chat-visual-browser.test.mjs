import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const js=await readFile(process.env.RESEARCH_CHAT_SCRIPT||new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
let leaks=0;
const server=createServer(async(req,res)=>{
 if(req.url==='/leak'){leaks++;res.end('no');return;}
 if(req.url==='/chat.js'){res.setHeader('Content-Type','text/javascript');res.end(js);return;}
 if(req.url.startsWith('/task-events?id=task_00000000000f')){res.writeHead(200,{'Content-Type':'application/x-ndjson'});res.write(JSON.stringify({id:'task_00000000000f',kind:'tool',tool:'get_book',status:'running',progress:'Reading the book',started_at:Date.now()-2000})+'\n');await new Promise(r=>setTimeout(r,400));res.end(JSON.stringify({id:'task_00000000000f',kind:'tool',tool:'get_book',status:'done',ms:1200})+'\n');return;}
 if(req.url==='/ask'){for await(const _ of req){}res.writeHead(200,{'Content-Type':'application/x-ndjson'});res.write(JSON.stringify({type:'answer_preview',text:'**Bold** start of the draft.\n\n- one\n- two'})+'\n');await new Promise(r=>setTimeout(r,1500));res.end(JSON.stringify({type:'html_render',data:{title:'Evidence chart',html:'<h2>Observed result</h2><p>Source: fixture</p><button id="toggle">Show detail</button><p id="detail" hidden>Interactive detail</p><script>document.querySelector("#toggle").onclick=()=>document.querySelector("#detail").hidden=false;fetch("/leak").catch(()=>{})</script><img src="/leak" onerror="fetch(\"/leak\")"><a href="https://invalid.example">External</a>',note:'Verify source'}})+'\n'+JSON.stringify({type:'evidence',name:'start_async_task',data:{kind:'async_task',task:{id:'task_a2f9770edd70',kind:'agent',tool:'agent',name:'funding compare',status:'running',progress:'Reading funding',started_at:Date.now()-5000}}})+'\n'+JSON.stringify({type:'task_update',data:{id:'task_a2f9770edd70',kind:'agent',status:'done',ms:52900,result:'**BTC** ran above ETH (get_funding: mean).'}})+'\n'+JSON.stringify({type:'evidence',name:'start_async_task',data:{kind:'async_task',task:{id:'task_00000000000f',kind:'tool',tool:'get_book',status:'running',started_at:Date.now()}}})+'\n'+JSON.stringify({type:'evidence',name:'check_async_task',data:{kind:'agent_answer',brief:'Compare BTC funding.',answer:'**BTC** pays 0.0000125 (get_funding: current.rate) an hour.\n\nSign positive.',sources:[{tool:'get_funding'}],task:{id:'task_5b1c0e9a2d7f'}}})+'\n'+JSON.stringify({type:'answer',text:'**Evidence**\n\n- Source is available\n\n1. First step\n2. Second step'})+'\n'+JSON.stringify({type:'done'})+'\n');return;}
 res.writeHead(200,{'Content-Type':'text/html','Content-Security-Policy':"default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'"});res.end(html);
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try{
 browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
 const page=await browser.newPage({viewport:{width:1200,height:850}});await page.goto(`http://127.0.0.1:${server.address().port}/`);
 await page.getByRole('button',{name:'Research provider: Codex'}).click();await page.locator('#provider-options').getByRole('option',{name:'Claude'}).click();
 assert.equal(await page.getByRole('button',{name:'Research provider: Claude'}).count(),1,'provider selection updates the trigger');
 assert.equal(await page.locator('#research-provider').inputValue(),'claude','provider selection updates the actual model');
 await page.getByRole('button',{name:'Research provider: Claude'}).click();await page.locator('#provider-options').getByRole('option',{name:'Codex'}).click();
 assert.equal(await page.getByRole('button',{name:'Send'}).isDisabled(),true,'empty question cannot be submitted');
 const composer=page.getByLabel('Research question');await composer.fill('First line');await composer.press('Shift+Enter');await composer.pressSequentially('Second line');
 assert.equal(await composer.inputValue(),'First line\nSecond line','Shift+Enter inserts a new line');await composer.fill('');
 await page.getByLabel('Research tools').click();assert.equal(await page.getByRole('button',{name:/Visual examples/}).count(),1,'visual gallery remains discoverable');
 await page.getByRole('button',{name:/Stream inspector/}).click();assert.equal(await page.getByText('Inspector on',{exact:true}).isVisible(),true,'diagnostic state stays visible');await page.keyboard.press('Escape');
 await page.getByRole('button',{name:'Hide sidebar'}).click();
 assert.equal(await page.getByRole('button',{name:'Show sidebar'}).isVisible(),true,'collapsed navigation has a visible restore control');
 await page.getByRole('button',{name:'Show sidebar'}).click();
 const separator=page.getByRole('separator',{name:'Resize sidebar'});await separator.focus();await page.keyboard.press('ArrowRight');
 assert.equal(await separator.getAttribute('aria-valuenow'),'282','keyboard resizing adjusts navigation width');
 await page.reload();assert.equal(await separator.getAttribute('aria-valuenow'),'282','preferred sidebar width persists');
 let boundary=await separator.boundingBox();await page.mouse.move(boundary.x+5,boundary.y+80);await page.mouse.down();await page.mouse.move(boundary.x-110,boundary.y+80,{steps:5});await page.mouse.up();
 assert.equal(await page.getByRole('button',{name:'Hide sidebar'}).isVisible(),true,'ordinary resizing does not collapse navigation');
 boundary=await separator.boundingBox();await page.mouse.move(boundary.x+5,boundary.y+80);await page.mouse.down();await page.mouse.move(70,boundary.y+80,{steps:5});
 /* 2026-11-09: past half the minimum the sidebar now collapses with a 0.2 s animation (owner asked for a smooth collapse), so the width is read after it. */await page.waitForTimeout(300);assert.ok(await page.locator('#research-sidebar').evaluate(e=>e.getBoundingClientRect().width)<120,'past the collapse threshold the sidebar closes while the pointer is still down');await page.mouse.up();
 assert.equal(await page.getByRole('button',{name:'Show sidebar'}).isVisible(),true,'dragging past the collapse threshold closes the sidebar');
 await page.getByRole('button',{name:'Show sidebar'}).click();assert.equal(await separator.getAttribute('aria-valuenow'),'220','drag collapse preserves the previous width');
 await page.setViewportSize({width:390,height:800});await page.getByRole('button',{name:'Show sidebar'}).click();
 await page.getByRole('button',{name:'Hide sidebar'}).waitFor({state:'visible',timeout:3000});assert.equal(await page.getByRole('button',{name:'Hide sidebar'}).isVisible(),true,'mobile navigation opens');await page.keyboard.press('Escape');
 await page.getByRole('button',{name:'Hide sidebar'}).waitFor({state:'hidden'});
 await page.setViewportSize({width:1100,height:850});
 await page.getByLabel('Research question').fill('Draw the evidence');await page.getByRole('button',{name:'Send'}).click();
 const draft=page.locator('.answer[data-streaming]');await draft.waitFor({timeout:3000});
 assert.equal(await draft.locator('strong').innerText(),'Bold','the draft renders markdown as it streams');
 await draft.locator('ul li').nth(1).waitFor();assert.deepEqual(await draft.locator('ul li').allInnerTexts(),['one','two'],'a list block streams as a list (revealed letter by letter, 2026-11-12)');
 assert.ok(!(await draft.innerText()).includes('**'),'no raw markers in the draft');
 const frame=page.frameLocator('iframe[title="Evidence chart"]');await frame.getByRole('heading',{name:'Observed result'}).waitFor({timeout:3000});
 await page.waitForFunction(()=>parseFloat(document.querySelector('iframe[title="Evidence chart"]')?.style.height||'999')<200,null,{timeout:3000});
 assert.equal(await frame.getByText('Source: fixture').count(),1,'source is visible within the visual');
 await frame.getByRole('button',{name:'Show detail'}).click();
 assert.equal(await frame.getByText('Interactive detail').isVisible(),true,'self-contained visual interactions work inside the frame');
 assert.equal(await frame.locator('img[src]').count(),0,'non-data image sources are removed');
 assert.equal(await frame.locator('a[href]').count(),0,'external links are removed');
 assert.equal(leaks,0,'the visual does not contact the host');
 assert.equal(await page.getByRole('button',{name:'Expand visual'}).count(),1,'visual has an expand control');
 assert.equal(await page.locator('.answer strong').innerText(),'Evidence','assistant reply formats bold text');
 assert.equal(await page.locator('.answer ul li').innerText(),'Source is available','assistant reply formats lists');
 assert.deepEqual(await page.locator('.answer ol li').allInnerTexts(),['First step','Second step'],'a numbered list renders as an ordered list, not one paragraph');
 const agentRow=page.locator('.task-row[data-task-id="task_a2f9770edd70"]');await page.waitForFunction(()=>document.querySelector('.task-row[data-task-id="task_a2f9770edd70"]')?.dataset.status==='done',null,{timeout:3000});
 assert.deepEqual([await agentRow.getAttribute('data-status'),await agentRow.locator('.task-title').innerText(),await agentRow.locator('.task-line').innerText(),await agentRow.locator('.task-state').innerText(),await agentRow.locator('.task-elapsed').innerText()],['done','funding compare','BTC ran above ETH.','','53s'],'a task_update settles the subagent row: its result as one plain line, no status label, elapsed frozen');
 const toolRow=page.locator('.task-row[data-task-id="task_00000000000f"]');await page.waitForFunction(()=>document.querySelector('.task-row[data-task-id="task_00000000000f"]')?.dataset.status==='done',null,{timeout:3000});
 assert.deepEqual([await toolRow.locator('.task-title').innerText(),await toolRow.locator('.task-elapsed').innerText()],['Get book','1s'],'a task the turn no longer streams follows the task-events stream to its end');
 assert.notEqual(await toolRow.locator('.task-line').innerText(),'Reading the book','a finished row drops its live progress');
 const agentCard=page.locator('section,article,div').filter({hasText:'Subagent answer'}).filter({hasText:'Sign positive'}).last(),agentText=await agentCard.innerText();
 assert.ok(!agentText.includes('**')&&!agentText.includes('(get_funding:'),`a subagent answer renders like a main answer, with no raw markers: ${agentText}`);
 assert.equal(await agentCard.locator('.cited[data-tool="get_funding"]').count(),1,'its figure is a citation');
 assert.equal(await agentCard.locator('strong',{hasText:'BTC'}).count(),1,'its bold renders');
 await page.getByRole('button',{name:'Zoom in visual'}).click({timeout:3000});
 assert.equal(await page.locator('iframe[title="Evidence chart"]').evaluate(f=>f.style.zoom),'1.1','visual zooms on request');
 await page.getByRole('button',{name:'Switch to light theme'}).click();
 await frame.locator('html[data-theme="light"]').waitFor({timeout:3000});
 assert.equal(await frame.locator('html').evaluate(n=>getComputedStyle(n).getPropertyValue('--background').trim()),'#fff','the embedded visual receives the selected theme');
 console.log('chat visual browser: inline output, source, sandbox and expand control passed');
}finally{await browser?.close();await new Promise(resolve=>server.close(resolve));}
