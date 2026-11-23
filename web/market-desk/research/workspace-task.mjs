import { Worker } from 'node:worker_threads';
let active=0;
export function runWorkspaceTask(product,action,request,paths,dataset=null,{pin=false}={}) {
  if(product==='ironflow_hip4'&&dataset&&(typeof dataset.provenance?.coin!=='string'||!/^#[0-9]+$/.test(dataset.provenance.coin)||dataset.source_coverage?.coin!==dataset.provenance.coin||!Array.isArray(dataset.rows)||dataset.rows.some(row=>row.entity!==dataset.provenance.coin)))throw new Error('Ironflow snapshot lacks a verified single-contract identity; rebuild the study from the source shard');
  if(active>=2)throw new Error('Research workers are busy; try again when a job finishes');
  active++;
  return new Promise((resolve,reject)=>{
    let worker,settled=false,timer;
    const finish=(error,value)=>{if(settled)return;settled=true;clearTimeout(timer);active--;if(error)reject(error);else resolve(value);};
    try {
      worker=new Worker(new URL(['daily_portfolio','daily_portfolio_costs'].includes(action)?'./free-crypto-portfolio-worker.mjs':'./workspace-worker.mjs',import.meta.url),{workerData:{product,action,request,paths,dataset,pin},execArgv:[]});
      timer=setTimeout(()=>{worker.terminate();finish(new Error('Research worker exceeded 60 seconds'));},60000);timer.unref();
      worker.once('message',message=>{if(message.ok)finish(null,message.result);else finish(new Error(message.error));});
      worker.once('error',error=>finish(error));worker.once('exit',code=>{if(!settled)finish(new Error(`Research worker exited ${code}`));});
    } catch(error) {finish(error);}
  });
}
