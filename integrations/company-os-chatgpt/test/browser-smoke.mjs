import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
const { chromium } = await import(process.env.COMPANY_OS_PLAYWRIGHT_MODULE || 'playwright');
const html = await readFile(new URL('../dist/app.html', import.meta.url), 'utf8');
const envelope = { presentation: { summary: 'One open task' }, outcome: { state: 'succeeded' }, data: { tasks: [{ title: '<img src=x onerror=alert(1)>', state: 'open' }] } };
const overview = { content: [], structuredContent: { company_id: 'fixture-company', sections: { tasks: { structuredContent: envelope } } } };
const host = `<!doctype html><iframe src="/app"></iframe><script>
const overview=${JSON.stringify(overview)};
window.addEventListener('message', e => {
 const m=e.data;
 if(m.method==='ui/initialize') {
  e.source.postMessage({jsonrpc:'2.0',id:m.id,result:{protocolVersion:'2026-01-26',hostInfo:{name:'fixture-host',version:'1'},hostCapabilities:{serverTools:{}},hostContext:{theme:'light'}}},'*');
 }
 if(m.method==='ui/notifications/initialized') e.source.postMessage({jsonrpc:'2.0',method:'ui/notifications/tool-result',params:overview},'*');
 if(m.method==='tools/call') e.source.postMessage({jsonrpc:'2.0',id:m.id,result:m.params.name==='company_os_run_story'?{content:[],structuredContent:{presentation:{summary:'Run evidence loaded'},outcome:{state:'succeeded'},data:{run_id:m.params.arguments.run_id}}}:overview},'*');
});</script>`;
const server = createServer((req, res) => { res.setHeader('Content-Type','text/html'); res.end(req.url === '/app' ? html : host); });
await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
let browser;
try {
 browser = await chromium.launch({headless:true, ...(process.env.COMPANY_OS_BROWSER_EXECUTABLE ? { executablePath: process.env.COMPANY_OS_BROWSER_EXECUTABLE } : {})});
 const page = await browser.newPage();
 await page.goto(`http://127.0.0.1:${server.address().port}`);
 const frame = page.frameLocator('iframe');
 await frame.getByRole('heading',{name:'Work & Evidence',exact:true}).waitFor();
 assert.equal(await frame.locator('img').count(),0,'Company content must remain text, never executable markup');
 await frame.getByLabel('Run ID').fill('11111111-1111-4111-8111-111111111111');
 await frame.getByRole('button',{name:'Inspect run evidence'}).click();
 await frame.getByText('Run evidence loaded',{exact:true}).waitFor();
 await frame.getByRole('button',{name:'Refresh company work'}).click();
 await frame.getByRole('heading',{name:'Work & Evidence',exact:true}).waitFor();
 console.log('Browser smoke passed: initial host result, safe text rendering, run inspection, refresh.');
} finally { await browser?.close(); await new Promise(resolve => server.close(resolve)); }
