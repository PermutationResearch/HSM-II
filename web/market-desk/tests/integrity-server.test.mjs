import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { CaptureStore } from '../capture-store.mjs';
import { TRANSFER_TOPIC, V2_SWAP_TOPIC } from '../swap-legs.mjs';
const dir = mkdtempSync(join(tmpdir(), 'integrity-server-'));
const hex = n => `0x${n.toString(16)}`;
const addr = n => '0x' + n.toString(16).padStart(40,'0');
let fork = 0;
const hash = n => '0x' + (n + (n < 1000 ? fork : 0)).toString(16).padStart(64,'0');
const word = n => BigInt(n).toString(16).padStart(64,'0');
const token = addr(1), wallet = addr(2), pool = addr(3), fake = addr(4);
const quote = '0x5fc5360d0400a0fd4f2af552add042d716f1d168';
const factory = '0x8bceaa40b9acdfaedf85adf4ff01f5ad6517937f';
const now = Math.floor(Date.now()/1000);
const header = n => ({ number: hex(n), hash: hash(n), parentHash: hash(n-1), timestamp: hex(now - 110 + n), transactions: n === 100 || n === 101 ? [{ hash: hash(n+1000), from: wallet }] : [] });
const transfer = (n,i,asset,from,to,amount) => ({ address:asset, blockNumber:hex(n), blockHash:hash(n), transactionHash:hash(n+1000), logIndex:hex(i), topics:[TRANSFER_TOPIC,'0x'+from.slice(2).padStart(64,'0'),'0x'+to.slice(2).padStart(64,'0')], data:'0x'+word(amount) });
const swap = (n,address=pool) => ({ address, blockNumber:hex(n), blockHash:hash(n), transactionHash:hash(n+1000), logIndex:'0x2', topics:[V2_SWAP_TOPIC,'0x'+wallet.slice(2).padStart(64,'0'),'0x'+wallet.slice(2).padStart(64,'0')], data:'0x'+(n===100 ? [0,fork?80000000:100000000,100,0] : [100,0,0,120000000]).map(word).join('') });
const logs = n => n===100 ? [transfer(n,0,quote,wallet,pool,fork?80000000:100000000),transfer(n,1,token,pool,wallet,100),swap(n)] : n===101 ? [transfer(n,0,token,wallet,pool,100),transfer(n,1,quote,pool,wallet,120000000),swap(n)] : n===102 ? [swap(n,fake)] : [];
const textWord = value => '0x' + Buffer.from(value).toString('hex').padEnd(64,'0');
let pinFailures = 0;
function answer({method,params}) {
  if(method==='eth_chainId') return hex(4663);
  if(method==='eth_blockNumber') return hex(104);
  if(method==='eth_getBlockByNumber') return header(['safe','finalized'].includes(params[0])?102:params[0]==='latest'?104:Number(params[0]));
  if(method==='eth_getLogs') return logs(params[0].blockHash?Number(BigInt(params[0].blockHash))-fork:params[0].fromBlock?Number(params[0].fromBlock):104);
  if(method==='eth_call') {
    if(params[1]==='latest') pinFailures++;
    const {to,data}=params[0];
    if(data==='0xc45a0155') return '0x'+(to===fake?addr(9):factory).slice(2).padStart(64,'0');
    if(data==='0x0dfe1681') return '0x'+token.slice(2).padStart(64,'0');
    if(data==='0xd21220a7') return '0x'+quote.slice(2).padStart(64,'0');
    if(data.startsWith('0xe6a43905')) return '0x'+pool.slice(2).padStart(64,'0');
    if(data==='0x313ce567') return '0x'+word(to===quote?6:0);
    if(data==='0x95d89b41') return textWord(to===quote?'USDG':'TEST');
    if(data==='0x06fdde03') return textWord(to===quote?'Global Dollar':'Test Asset');
    return '0x';
  }
  throw new Error('unexpected RPC '+method);
}
const rpcServer = createServer(async (req,res)=> { let data=''; for await(const chunk of req)data+=chunk; try {const body=JSON.parse(data); const one=r=>({jsonrpc:'2.0',id:r.id,result:answer(r)});res.setHeader('content-type','application/json');res.end(JSON.stringify(Array.isArray(body)?body.map(one):one(body)));}catch(e){res.end(JSON.stringify({error:{message:e.message}}));} });
await new Promise(resolve=>rpcServer.listen(0,'127.0.0.1',resolve));
const base='http://127.0.0.1:8141';
let child, output='';
// A busy machine can start the capture writer's thread well after the page
// answers. Offline, this holds the thread until the test has seen that window.
const writerGate = join(dir,'writer-may-start');
const heldWriter = `data:text/javascript,${encodeURIComponent(`import {isMainThread,workerData} from 'node:worker_threads'; import {existsSync} from 'node:fs'; if(!isMainThread && workerData?.statsEveryMs) while(!existsSync(${JSON.stringify(writerGate)})) await new Promise(resolve=>setTimeout(resolve,20));`)}`;
const start = (offline=false) => {
 child=spawn(process.execPath,['server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,...(offline?{NODE_OPTIONS:`${process.env.NODE_OPTIONS ?? ''} --import ${heldWriter}`}:{}),PORT:'8141',RPC_HTTP_URL:`http://127.0.0.1:${rpcServer.address().port}`,RPC_WS_URL:'',RPC_DISABLED:offline?'1':'0',DEMO_MODE:'0',ORACLE_ENABLED:'0',LOG_STREAM:'0',HEAD_TRACKER:'0',HISTORY_PREFER_SAFE:'1',HISTORY_START_BLOCK:'100',HISTORY_POLL_MS:'1000',HISTORY_BATCH_BLOCKS:'3',STATE_PATH:join(dir,'state.json'),CAPTURE_DB_PATH:join(dir,'capture.sqlite'),ISSUER_REGISTRY_PATH:'',MIN_RPC_INTERVAL_MS:'50'},stdio:['ignore','pipe','pipe']});
 child.stdout.on('data',b=>output+=b); child.stderr.on('data',b=>output+=b);
};
const until = async predicate => {for(let i=0;i<150;i++){try{const r=await fetch(base+'/api/dashboard');if(r.ok){const value=await r.json();if(predicate(value))return value;}}catch{} await new Promise(r=>setTimeout(r,100));}throw new Error(output);};
const stop=async()=>{if(!child || child.exitCode!==null)return;child.kill('SIGTERM');await new Promise((resolve,reject)=>{const timeout=setTimeout(()=>{child.kill('SIGKILL');reject(new Error('shutdown did not drain'));},15000);child.once('exit',code=>{clearTimeout(timeout);assert.equal(code,0,output);resolve();});});};
try{
 start();
 const first=await until(value=>value.status.coverage_dimensions.history.complete && value.closed.length===1);
 assert.equal(first.overview.realized_pnl,20,'observed buy100/sell120 produces matched20');
 assert.equal(first.tape.length,2,'unsupported factory produces no tape fill');
 assert.equal(first.status.datasets.analytics,'observed-history');
 assert.equal(first.status.coverage_dimensions.history.from_block,100);
 assert.equal(first.status.coverage_dimensions.history.to_block,102);
 assert.equal(first.status.coverage_dimensions.catalog.state,'limited');
 assert.equal(pinFailures,0,'related token reads never use latest');
 assert.equal(first.traders[0].net_pnl,null,'no invented full wallet P/L');
 fork = 10000;
 const replaced = await until(value=>value.overview.realized_pnl===40 && value.status.coverage_dimensions.history.complete);
 assert.ok(replaced.tape.every(fill=>fill.block_hash===hash(fill.block)), 'reorg removes old fork fills');
 await stop();
 const store = new CaptureStore({ path:join(dir,'capture.sqlite'), chainId:4663, retentionBlocks:0 });
 store.setMetadata('decoder_version','force-replay-before-restart');
 store.close();
 start(true);
 const early=await until(value=>value.closed.length===1);
 assert.ok(early.status.capture.pending, 'before the writer is ready the count is announced as pending');
 assert.equal(early.status.capture.full_logs_blocks,undefined,'an uncounted total is absent, never a number');
 writeFileSync(writerGate,'');
 const restored=await until(value=>value.closed.length===1 && !value.status.capture.pending);
 assert.ok(restored.status.pool_registry.metadataRecords >= 1, 'pool metadata survives restart');
 assert.equal(restored.overview.realized_pnl,40,'accounting survives offline restart');
 assert.equal(restored.status.capture.full_logs_blocks>=3,true,'full-log coverage survives restart');
 await stop();
 console.log('integrity-server: authenticated pools, pinned metadata, resumable durable range, FIFO accounting, reorg and decoder-upgrade restart passed');
}finally{writeFileSync(writerGate,'');await stop();await new Promise(r=>rpcServer.close(r));rmSync(dir,{recursive:true,force:true});}
