import assert from 'node:assert/strict';
import {mkdtempSync,mkdirSync,writeFileSync,readFileSync,rmSync,readdirSync} from 'node:fs';
import {tmpdir} from 'node:os';import {join} from 'node:path';
import {refreshPinechartStudy} from '../research/pinechart-study.mjs';
const dir=mkdtempSync(join(tmpdir(),'pine-study-')),project=join(dir,'pine'),paperDir=join(dir,'paper'),output=join(dir,'research','study.json');
try {
 mkdirSync(join(project,'scripts'),{recursive:true});writeFileSync(join(project,'scripts','hip4-regime-study.ts'),'');mkdirSync(join(paperDir,'hip4-recordings'),{recursive:true});
 const rec=(id,source)=>writeFileSync(join(paperDir,'hip4-recordings',`${id}.jsonl`),JSON.stringify({type:'start',source})+'\n');rec(1,'legacy');rec(2,'pinechart-local-receipt/v1');
 const appended=join(paperDir,'hip4-recordings','3.jsonl');writeFileSync(appended,JSON.stringify({type:'start',source:'legacy'})+'\n'+JSON.stringify({type:'book',time:1})+'\n'+JSON.stringify({type:'start',source:'pinechart-local-receipt/v1',time:2,market:{id:3,expiry:10000000}})+'\n'+JSON.stringify({type:'book',time:3})+'\n');
 const runner=(_node,_args,opts)=>{const names=readdirSync(join(opts.env.PINECHART_PAPER_DIR,'hip4-recordings'));assert.deepEqual(names,['2.jsonl','3.jsonl'],'marked sections are sent to replay');const lines=readFileSync(join(opts.env.PINECHART_PAPER_DIR,'hip4-recordings','3.jsonl'),'utf8').trim().split('\n').map(JSON.parse);assert.deepEqual(lines.map(x=>x.time),[2,3],'unmarked history is excluded before replay');return {status:0,stdout:JSON.stringify({schema:'hip4-regime-study/v1',rows:[],errors:[]})};};
 assert.equal(refreshPinechartStudy({project,paperDir,output,freeBytes:()=>1}).status,'paused_low_disk');
 const result=refreshPinechartStudy({project,paperDir,output,run:runner,freeBytes:()=>1e12});assert.equal(result.recordings,2);assert.equal(JSON.parse(readFileSync(output)).source_recordings,2);
 const partialRunner=()=>({status:0,stdout:JSON.stringify({schema:'hip4-regime-study/v1',rows:[{marketId:2}],errors:[{file:'3.jsonl',reason:'insufficient initial book observations'}]})});
 const partial=refreshPinechartStudy({project,paperDir,output,run:partialRunner,freeBytes:()=>1e12,now:()=>1000});assert.equal(partial.status,'partial_pending');assert.equal(partial.pending_recordings,1);assert.equal(JSON.parse(readFileSync(output)).rows[0].marketId,2,'completed row survives another recording warming up');assert.equal(JSON.parse(readFileSync(output)).errors.length,1,'pending coverage remains explicit');
 const previous=readFileSync(output,'utf8');
 assert.equal(refreshPinechartStudy({project,paperDir,output,run:partialRunner,freeBytes:()=>1e12,now:()=>400000}).status,'incomplete','an old error is not treated as warmup');assert.equal(readFileSync(output,'utf8'),previous,'unexpected incomplete study does not replace accepted results');
 rmSync(join(paperDir,'hip4-recordings','2.jsonl'));rmSync(appended);const noMarked=refreshPinechartStudy({project,paperDir,output,run:runner,freeBytes:()=>1e12});assert.equal(noMarked.status,'no_receipt_marked_recordings');assert.equal(noMarked.unmarked_recordings,1);assert.equal(readFileSync(output,'utf8'),previous,'a missing receipt-marked source preserves the accepted study');rec(2,'pinechart-local-receipt/v1');writeFileSync(appended,JSON.stringify({type:'start',source:'pinechart-local-receipt/v1',time:2,market:{id:3,expiry:10000000}})+'\n'+JSON.stringify({type:'book',time:3})+'\n');
 const broken=()=>({status:0,stdout:JSON.stringify({schema:'hip4-regime-study/v1',rows:[],errors:[{file:'2.jsonl',reason:'invalid recording'}]})});
 assert.equal(refreshPinechartStudy({project,paperDir,output,run:broken,freeBytes:()=>1e12}).status,'incomplete');
 assert.equal(readFileSync(output,'utf8'),previous,'an incomplete refresh retains the previous accepted study');
 assert.equal(refreshPinechartStudy({project,paperDir,output,run:runner,maxBytes:1,freeBytes:()=>1e12}).status,'paused_size_limit');
 writeFileSync(output,JSON.stringify({owned:'other'}));assert.throws(()=>refreshPinechartStudy({project,paperDir,output,run:runner,freeBytes:()=>1e12}),/not owned/);assert.equal(JSON.parse(readFileSync(output)).owned,'other');
 console.log('Pinechart study collector: provenance filtering, size guard and output ownership passed');
}finally{rmSync(dir,{recursive:true,force:true});}
