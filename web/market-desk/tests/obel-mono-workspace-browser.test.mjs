// Obel Mono (2026-11-08): the workspace serves the bundled font from its own origin (its CSP allows nothing else),
// the page sets tool calls, steps, code and receipts in it with ss01 masking on, and keeps it off the rest of the chat.
// ss01 must redraw a key-shaped string (masking) and leave ordinary text alone.
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync,readFileSync,writeFileSync,chmodSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createHash} from 'node:crypto';
import {chromium,launchOptions} from './playwright-env.mjs';

const fontFile=readFileSync(new URL('../../research/ui/fonts/ObelMono-VF.woff2',import.meta.url));
const home=mkdtempSync(join(tmpdir(),'obel-mono-')),provider=join(home,'provider');let child,browser;
try{
  writeFileSync(provider,"#!/usr/bin/env node\nsetInterval(()=>{},1000);\n");chmodSync(provider,0o700);
  child=spawn(process.execPath,['research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,MARKET_DESK_HOME:home,MARKET_DESK_RESEARCH_STORE:join(home,'harness.sqlite'),RESEARCH_WORKSPACE_PORT:'0',RESEARCH_CODEX_BIN:provider,RESEARCH_CLAUDE_BIN:provider,RESEARCH_GROK_BIN:'/nonexistent/grok',RESEARCH_DREAM:'0',RESEARCH_FLOW_SCREENER:'0',RESEARCH_WARM_KALSHI:'0',IRONFLOW_HIP4_RESEARCH_DATASET:''},stdio:['ignore','pipe','pipe']});
  const url=await new Promise((resolve,reject)=>{let out='';const t=setTimeout(()=>reject(Error(`workspace did not start: ${out}`)),20000);child.stdout.on('data',d=>{out+=d;const m=/Research workspace: (\S+)/.exec(out);if(m){clearTimeout(t);resolve(m[1])}});child.once('exit',code=>reject(Error(`workspace exited ${code}: ${out}`)))});

  const font=await fetch(new URL('fonts/ObelMono-VF.woff2',url));
  assert.equal(font.status,200,'the workspace serves the bundled font');
  assert.equal(font.headers.get('content-type'),'font/woff2');
  const bytes=Buffer.from(await font.arrayBuffer());
  assert.equal(createHash('sha256').update(bytes).digest('hex'),createHash('sha256').update(fontFile).digest('hex'),'the served bytes are the bundled file');

  browser=await chromium.launch(launchOptions());
  const page=await browser.newPage({viewport:{width:1000,height:900}});page.setDefaultTimeout(8000);
  const blocked=[];page.on('console',m=>{if(/Content Security Policy|Failed to load resource/i.test(m.text()))blocked.push(m.text())});
  await page.goto(url);
  const key='sk-ant-api03-Qx7vN2mP9kR4tL8wZ3yB6cF1hJ5dG0sA2eU7iO4nT9qW-EXAMPLEAA',plain='Finding saved comparisons';
  const state=await page.evaluate(async({key,plain})=>{
    const box=document.querySelector('#messages'),add=(tag,cls,text)=>{const n=document.createElement(tag);n.className=cls;n.textContent=text;box.append(n);return n};
    add('div','step',plain);add('pre','code-result',key).id='masked';add('pre','code-result',key).id='unmasked';add('pre','code-result',plain).id='plain-on';add('pre','code-result',plain).id='plain-off';add('p','answer-text','An ordinary answer line.').id='prose';
    for(const id of ['unmasked','plain-off'])document.getElementById(id).style.fontFeatureSettings='normal';
    const loaded=await document.fonts.load('12px "Obel Mono"');const css=sel=>getComputedStyle(document.querySelector(sel));
    return {loaded:loaded.length,check:document.fonts.check('12px "Obel Mono"'),step:css('.step').fontFamily,stepFeatures:css('.step').fontFeatureSettings,code:css('#masked').fontFamily,prose:css('#prose').fontFamily};
  },{key,plain});
  assert.ok(state.loaded>0&&state.check,`Obel Mono loads from the workspace origin (${blocked.join(' | ')})`);
  assert.match(state.step,/^"Obel Mono"/,'tool-call steps are set in Obel Mono');
  assert.equal(state.stepFeatures,'"ss01"','masking (ss01) is on');
  assert.match(state.code,/^"Obel Mono"/,'code results are set in Obel Mono');
  assert.doesNotMatch(state.prose,/Obel/,'ordinary chat text keeps the system font');
  const shot=id=>page.locator(`#${id}`).screenshot();
  assert.notDeepEqual(await shot('masked'),await shot('unmasked'),'ss01 redraws a key-shaped string');
  assert.deepEqual(await shot('plain-on'),await shot('plain-off'),'ss01 leaves ordinary text as it is');
  console.log('obel mono workspace test passed');
}finally{await browser?.close();if(child&&child.exitCode===null){child.kill('SIGTERM');await Promise.race([once(child,'exit'),new Promise(r=>setTimeout(r,5000))]);if(child.exitCode===null)child.kill('SIGKILL')}rmSync(home,{recursive:true,force:true})}
