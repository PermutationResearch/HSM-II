import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {writeOfficialFixture} from './official-fixture.mjs';
const dir=mkdtempSync(join(tmpdir(),'issuer-collision-'));
const real='0x'+'1'.repeat(40),fake='0x'+'2'.repeat(40);
writeOfficialFixture(join(dir,'official.json'),[{address:real,symbol:'AMC'}]);
Object.assign(process.env,{RPC_DISABLED:'1',DEMO_MODE:'0',CAPTURE_DB_PATH:'',ISSUER_REGISTRY_PATH:'',OFFICIAL_STOCK_CACHE_PATH:'',OFFICIAL_STOCK_SEED_PATH:join(dir,'official.json')});
try {
 const {rebuildDerivedState,dashboardPayload,rememberMetadata}=await import('../server.mjs');
 rememberMetadata(fake,{resolved:true,symbol:'AMC',name:'AMC • Robinhood Token',decimals:18,issuer:true});
 const fill={id:'fake-fill',token:fake,symbol:'AMC',name:'AMC • Robinhood Token',issuer:true,is_stock:1,flags:['ISSUER'],block:100,ts:Math.floor(Date.now()/1000),side:'buy',usd:1,price:1};
 rebuildDerivedState([fill]);
 const collision=dashboardPayload().status.symbols.collisions.find(row=>row.key==='amc');
 assert.ok(collision,'rebuild must retain an untraded official counterpart to an observed copycat');
 assert.equal(collision.tokens.find(row=>row.address===fake).issuer,false,'copied name/legacy metadata cannot authenticate a collision entry');
 assert.equal(fill.is_stock,0,'legacy stock flag is removed for an unauthenticated token');
 assert.equal(fill.issuer,false,'tape issuer status is recomputed from official identity');
 assert.equal(fill.flags.includes('ISSUER'),false,'obsolete tape issuer flag is removed');
 assert.equal(fill.shadows_issuer,true);
 const officialFill={...fill,id:'official-fill',token:real,flags:[]};
 rebuildDerivedState([officialFill]);
 assert.equal(officialFill.is_stock,1,'official stock admission also drives the local tape stock filter');
 console.log('issuer collisions: untraded official peers survive rebuild; legacy tape issuer flags rejected');
} finally {rmSync(dir,{recursive:true,force:true});}
