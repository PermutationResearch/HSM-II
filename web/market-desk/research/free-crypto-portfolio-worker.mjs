import {parentPort,workerData} from 'node:worker_threads';
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import {replayFreeCryptoPortfolio} from './free-crypto-portfolio.mjs';
try{
 const hash=createHash('sha256');for(const file of ['free-crypto-portfolio.mjs','common-engine.mjs'])hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');
 const {action,request,dataset}=workerData;
 let result;
 if(action==='daily_portfolio_costs'){
  const {fee_bps:fees,...settings}=request;
  if(!Array.isArray(fees)||fees.length<2||fees.length>8||new Set(fees).size!==fees.length||fees.some(fee=>!Number.isFinite(fee)||fee<0||fee>1000))throw Error('Provide two to eight unique fees between 0 and 1000 bps');
  const runs=fees.map(fee_bps=>replayFreeCryptoPortfolio(dataset,{...settings,fee_bps})),first=runs[0];
  result={schema:'free-crypto-portfolio-costs/v1',entity:first.entity,initial_cash_usd:first.initial_cash_usd,periods:first.periods,starts_at:first.starts_at,ends_at:first.ends_at,rows:runs.map(run=>({fee_bps:run.fee_bps,strategies:run.strategies})),note:`Same retained holdout and rule for every fee; no fee is selected. ${first.note}`};
 }else result=replayFreeCryptoPortfolio(dataset,request);
 parentPort.postMessage({ok:true,result:{result,engine:{sha256:hash.digest('hex'),node:process.version}}});
}catch(error){parentPort.postMessage({ok:false,error:String(error.message).slice(0,1000)});}
