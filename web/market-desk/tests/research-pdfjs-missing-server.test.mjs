// The PDF preview fetches pdf.js from the workspace server, which reads it from the console's pdfjs-dist install.
// A checkout without that install must answer the preview with an error and keep serving, not exit on ENOENT.
import assert from 'node:assert/strict';
import test from 'node:test';
import {mkdtemp,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {spawn} from 'node:child_process';

// Preloaded into the server: any read under pdfjs-dist fails as it does when the package is not installed,
// so the test means the same thing on a checkout that has pdfjs-dist.
const missingPdfjs=`import fs from 'node:fs';import {syncBuiltinESMExports} from 'node:module';
const read=fs.readFileSync;
fs.readFileSync=function(path,...rest){if(String(path instanceof URL?path.pathname:path).includes('/pdfjs-dist/')){const e=Error('ENOENT: no such file or directory, open '+path);e.code='ENOENT';throw e;}return read.call(this,path,...rest);};
syncBuiltinESMExports();`;

test('a missing pdf.js file gets an error response and the server keeps answering',async()=>{
  const dir=await mkdtemp(join(tmpdir(),'research-pdfjs-missing-'));let child;
  try{
    child=spawn(process.execPath,['--import','data:text/javascript,'+encodeURIComponent(missingPdfjs),process.env.RESEARCH_SERVER_SCRIPT||new URL('../research/local-workspace-server.mjs',import.meta.url).pathname],{cwd:process.cwd(),env:{...process.env,MARKET_DESK_HOME:dir,PINECHART_PAPER_DIR:dir,MARKET_DESK_STORE:join(dir,'harness.sqlite'),RESEARCH_WORKSPACE_PORT:'0',RESEARCH_FLOW_SCREENER:'0'},stdio:['ignore','pipe','pipe']});
    let stderr='';child.stderr.on('data',chunk=>{stderr+=chunk;});
    const url=await new Promise((resolve,reject)=>{let text='';const timer=setTimeout(()=>reject(Error('Server did not start')),15000);child.on('error',reject);child.stdout.on('data',chunk=>{text+=chunk;const m=text.match(/Research workspace: (http:\/\/[^\s]+)/);if(m){clearTimeout(timer);resolve(m[1]);}});child.on('exit',code=>reject(Error(`Server exited ${code}: ${stderr.slice(-500)}`)));});
    for(const file of ['pdfjs.mjs','pdf.worker.mjs']){
      const res=await fetch(new URL(file,url)).catch(e=>{throw Error(`${file}: no response (${e.cause?.code||e.message}); server stderr: ${stderr.slice(-500)}`);});
      assert.equal(res.status,503,`${file} should answer 503 when pdf.js is not installed`);
      assert.match(res.headers.get('content-type')||'',/^text\/plain/,`${file} error should be plain text`);
      assert.match(await res.text(),/pdf\.js/i,`${file} error should name pdf.js`);
    }
    const page=await fetch(url).catch(e=>{throw Error(`workspace page: no response after the pdf.js requests (${e.cause?.code||e.message}); server stderr: ${stderr.slice(-500)}`);});
    assert.equal(page.status,200,'the workspace page should still be served after the pdf.js requests');
    assert.equal(child.exitCode,null,'the server process should still be running');
  }finally{
    if(child&&child.exitCode===null&&!child.killed){child.kill('SIGTERM');await new Promise(r=>child.once('exit',r));}
    await rm(dir,{recursive:true,force:true});
  }
});
