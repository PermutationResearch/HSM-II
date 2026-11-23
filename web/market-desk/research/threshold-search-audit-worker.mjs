import {parentPort,workerData} from 'node:worker_threads';
import {auditThresholdFolds} from './threshold-search-fold-audit.mjs';
try{parentPort.postMessage({result:auditThresholdFolds(workerData.dataset,workerData.result)});}catch(error){parentPort.postMessage({error:String(error.message).slice(0,1000)});}
