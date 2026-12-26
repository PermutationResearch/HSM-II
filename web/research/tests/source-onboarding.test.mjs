import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,readFileSync,writeFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {newSource,checkSource} from '../scripts/source.mjs';
import {readManifests,renderIndex} from '../scripts/build-source-index.mjs';
import {SOURCE_FACTORIES} from '../sources/index.mjs';
import {groupOf} from '../core/tool-map.mjs';
import {sourceTools} from '../core/source-tools.mjs';
import '../sources/meteora/contract.test.mjs';

test('new source is disabled, cannot overwrite a folder, and cannot pass with placeholder tests',async()=>{
  const dir=mkdtempSync(join(tmpdir(),'research-source-'));
  try{
    const folder=newSource('example',{dir,provider:'https://api.example.com',group:'onchain'});
    const m=readManifests(dir)[0];assert.equal(m.enabled,false);assert.equal(renderIndex([m]).includes('get_example_data'),false);
    assert.throws(()=>newSource('example',{dir,provider:'https://api.example.com'}),/exists/);
    await assert.rejects(checkSource('example',{dir}),/tests failed/);
    writeFileSync(join(folder,'contract.test.mjs'), `
      import test from 'node:test';
      import {writeFileSync} from 'node:fs';
      test('executes the adapter contract', () => writeFileSync(new URL('./ran', import.meta.url), 'yes'));
    `);
    assert.equal((await checkSource('example',{dir})).enabled, false);
    assert.equal(readFileSync(join(folder,'ran'),'utf8'), 'yes');
    assert.equal(JSON.parse(readFileSync(join(folder,'manifest.json'))).enabled,false);
    assert.throws(()=>newSource('../escape',{dir,provider:'https://api.example.com'}));
    assert.throws(()=>newSource('secret',{dir,provider:'https://user:pass@api.example.com'}));
  }finally{rmSync(dir,{recursive:true,force:true})}
});
test('tool names, labels, groups, schemas and annotations are checked before registration',async()=>{
  const dir=mkdtempSync(join(tmpdir(),'research-source-'));
  try{
    const folder=newSource('example',{dir,provider:'https://api.example.com'}),path=join(folder,'manifest.json'),m=JSON.parse(readFileSync(path));
    assert.deepEqual((await checkSource('example',{dir,runTests:false})).tools,['get_example_data']);
    m.tools[0].group='nonexistent';writeFileSync(path,JSON.stringify(m));await assert.rejects(checkSource('example',{dir,runTests:false}),/existing group/);
    m.tools[0].group='onchain';m.tools[0].name='mismatched';writeFileSync(path,JSON.stringify(m));await assert.rejects(checkSource('example',{dir,runTests:false}),/exactly match/);
  }finally{rmSync(dir,{recursive:true,force:true})}
});
test('Meteora registration reaches shared source tools and permissions without host-specific wiring',async()=>{
  assert.ok(SOURCE_FACTORIES.length);assert.equal(groupOf('search_meteora_pools'),'onchain');
  const tools=sourceTools({}),names=tools.map(t=>t.name);assert.equal(names.filter(n=>n==='search_meteora_pools').length,1);assert.ok(names.includes('get_meteora_dlmm_pool'));
  assert.equal((await checkSource('meteora',{runTests:false})).enabled,true);
});

test('plain-language desk turn reaches the injected adapter and its evidence reopens without fetching again',async()=>{
  const {createResearchDesk}=await import('../core/index.mjs');
  const {createEvidenceStore}=await import('../core/evidence-store.mjs');
  const {createVisualTool}=await import('../core/json-runtime/visual-catalog.mjs');
  const home=mkdtempSync(join(tmpdir(),'meteora-desk-'));let fetches=0,calls=0,desk;
  const address='5rCf1DM8LjKTw4YqhnoLcngyZYeNnQqztScTogYHAS6';
  try{
    desk=createResearchDesk({home,fetchImpl:async url=>{fetches++;assert.equal(new URL(url).hostname,'dlmm.datapi.meteora.ag');return Response.json({total:2,pages:1,current_page:1,page_size:10,data:[{address,name:'SOL-USDC',tvl:1234,volume:{'24h':5678},fees:{'24h':9}},{address:'11111111111111111111111111111111',name:'SOL-USDC',tvl:1200,volume:{'24h':5000},fees:{'24h':8}}]})}});
    await desk.ask('Research Meteora SOL-USDC pools and retain the evidence.',{modelCall:async()=>++calls===1?{tool_calls:[{function:{name:'search_meteora_pools',arguments:{query:'SOL-USDC'}}}]}:{content:'The public pool data is retained. Its source quote time is unavailable.'}});
    const refs=desk.desk.evidence.list();assert.equal(refs.length,1);assert.equal(refs[0].tool,'search_meteora_pools');const id=refs[0].id;
    desk.close();desk=null;
    const reopened=createEvidenceStore({home});try{assert.equal(reopened.get(id).payload.rows[0].tvl,1234);const view=await createVisualTool({evidence:reopened}).handler({evidence_id:id,measure:'__table'});assert.equal(view.kind,'data_grid');assert.equal(fetches,1)}finally{reopened.close()}
  }finally{desk?.close();rmSync(home,{recursive:true,force:true})}
});
