import {Worker} from 'node:worker_threads';
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
let active=0;
export function thresholdSearchAuditEngine(){const hash=createHash('sha256');for(const file of ['threshold-search-audit.mjs','threshold-search-fold-audit.mjs','common-engine.mjs'])hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');return {sha256:hash.digest('hex'),node:process.version};}
export function runThresholdSearchAudit(dataset,result){
 if(active>=2)throw Error('Search audit workers are busy; try again later');active++;
 return new Promise((resolve,reject)=>{let worker,timer,settled=false;const finish=(error,value)=>{if(settled)return;settled=true;clearTimeout(timer);active--;error?reject(error):resolve(value);};
  try{worker=new Worker(new URL('./threshold-search-audit-worker.mjs',import.meta.url),{workerData:{dataset,result},execArgv:[]});timer=setTimeout(()=>{worker.terminate();finish(new Error('Search audit exceeded 60 seconds'));},60000);timer.unref();worker.once('message',message=>message.error?finish(new Error(message.error)):finish(null,message.result));worker.once('error',error=>finish(error));worker.once('exit',code=>{if(!settled)finish(new Error(`Search audit worker exited ${code}`));});}catch(error){finish(error);}
 });
}
