import assert from 'node:assert/strict';
import {createServer} from 'node:http';
const rpcServer=createServer(async(req,res)=>{let data='';for await(const b of req)data+=b;const requests=JSON.parse(data);res.setHeader('content-type','application/json');res.end(JSON.stringify(requests.map(r=>r.params[0].data==='0x06fdde03'?{id:r.id,error:{code:3,message:'execution reverted'}}:{id:r.id,result:r.params[0].data==='0x313ce567'?'0x06':'0x'+Buffer.from('TOKEN').toString('hex').padEnd(64,'0')}).reverse()));});
await new Promise(r=>rpcServer.listen(0,'127.0.0.1',r));
process.env.RPC_DISABLED='1';process.env.CAPTURE_DB_PATH='';process.env.ISSUER_REGISTRY_PATH='';process.env.RPC_HTTP_URL=`http://127.0.0.1:${rpcServer.address().port}`;
const {resolveTokenMetadataBatch,rpcBatch}=await import('../server.mjs');
try {
const token='0x'+'1'.repeat(40);
const values=await resolveTokenMetadataBatch([token],{number:'0x64',hash:'0x'+'2'.repeat(64)});
assert.equal(values.get(token).decimals,6,'optional name failure must not discard valid decimals');
assert.equal(values.get(token).symbol,'TOKEN');
assert.equal(values.get(token).resolved,true);
await assert.rejects(()=>rpcBatch([{method:'eth_call',params:[{to:token,data:'0x06fdde03'},'0x64']}]),/reverted/,'strict batch calls still fail closed');
console.log('metadata-batch: independent optional failures preserve decimals, strict reads reject');
} finally {await new Promise(r=>rpcServer.close(r));}
