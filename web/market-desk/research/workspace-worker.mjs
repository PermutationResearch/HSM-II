// Run potentially expensive private research off the MCP process event loop.
import { parentPort, workerData } from 'node:worker_threads';
import { loadDataset } from './common-data.mjs';
import { checkData, scoreRule, sensitivity, optimize } from './common-engine.mjs';
import { checkResearchData } from './data-check.mjs';
import { compareSensitivity } from './sensitivity-compare.mjs';
import { lookbackSensitivity } from './lookback-sensitivity.mjs';
import { labelStats } from './label-stats.mjs';
import { featureRelationship, relationshipObservations } from './feature-relationship.mjs';
import { optimizeForest } from './forest-engine.mjs';
import { scoreForestPath } from './forest-path-score.mjs';
import { forestHeuristics } from './forest-heuristics.mjs';
import { thresholdFoldEvidence, thresholdFoldObservations } from './threshold-fold-evidence.mjs';
import { replayTrenchesPortfolio } from './trenches-portfolio.mjs';
import { listObservationEvidence, observationEvidence } from './observation-evidence.mjs';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
function engineFingerprint() {
  const hash=createHash('sha256');
  for(const file of ['workspace-worker.mjs','common-engine.mjs','trenches-portfolio.mjs']) hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');
  return {sha256:hash.digest('hex'),node:process.version};
}
// The mapping from a product's source to research rows lives in versioned code: these files' hash names it.
function mappingFingerprint(){const hash=createHash('sha256');for(const file of ['common-data.mjs','common-engine.mjs'])hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');return {sha256:hash.digest('hex'),files:['common-data.mjs','common-engine.mjs'],node:process.version};}
function forestFingerprint() {
  const hash=createHash('sha256');
  for(const file of ['forest-engine.mjs','common-engine.mjs','label-stats.mjs']) hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');
  return {sha256:hash.digest('hex'),node:process.version};
}
function thresholdFingerprint() {
  const hash=createHash('sha256');
  for(const file of ['common-engine.mjs']) hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');
  return {sha256:hash.digest('hex'),node:process.version};
}
function lookbackFingerprint(){const hash=createHash('sha256');for(const file of ['lookback-sensitivity.mjs','common-engine.mjs','label-stats.mjs'])hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');return {sha256:hash.digest('hex'),node:process.version};}
function relationshipFingerprint(){const hash=createHash('sha256');for(const file of ['feature-relationship.mjs','common-engine.mjs'])hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');return {sha256:hash.digest('hex'),node:process.version};}
function labelFingerprint(){const hash=createHash('sha256');for(const file of ['label-stats.mjs','common-engine.mjs'])hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');return {sha256:hash.digest('hex'),node:process.version};}
function thresholdFoldFingerprint(){const hash=createHash('sha256');for(const file of ['threshold-fold-evidence.mjs','common-engine.mjs'])hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');return {sha256:hash.digest('hex'),node:process.version};}
function pathScoreFingerprint() {
  const hash=createHash('sha256');
  for(const file of ['forest-path-score.mjs','forest-heuristics.mjs','common-engine.mjs','label-stats.mjs']) hash.update(file).update('\0').update(readFileSync(new URL(file,import.meta.url))).update('\0');
  return {sha256:hash.digest('hex'),node:process.version};
}
try {
  const {product,action,request,paths}=workerData,dataset=workerData.dataset || loadDataset(product,request.source,paths);
  const comparing=action==='compare'||action==='compare_capture';
  const result=comparing?{schema:'research-comparison/v1',product,check:checkData(dataset,request.features,request.evaluated_at),alternatives:request.alternatives.map(({name,rule})=>({name,score:scoreRule(dataset,{features:request.features,train_start:request.train_start,split:request.split,holdout_end:request.holdout_end,embargo_seconds:request.embargo_seconds,evaluated_at:request.evaluated_at,rule})})),note:'Same dataset and split; exploratory outcomes are not independent forward results or portfolio performance.'}
    :action==='forest_heuristics'?forestHeuristics(dataset,request.settings,request.paths,request.options)
    :action==='forest_path_score'?scoreForestPath(dataset,request.settings,request.rule)
    :action==='threshold_fold_evidence'?thresholdFoldEvidence(dataset,request.result)
    :action==='threshold_fold_observations'?thresholdFoldObservations(dataset,request.result,request)
    :action==='relationship_observations'?relationshipObservations(dataset,request.settings,request)
    :action==='observation'?observationEvidence(dataset,request)
    :action==='observations'?listObservationEvidence(dataset,request)
    :action==='features'?{product,features:dataset.features,outcome:dataset.outcome,costs:dataset.costs,provenance:dataset.provenance}
    :action==='check'?checkResearchData(dataset,request.features,request.evaluated_at)
    :(action==='lookback_sensitivity'||action==='lookback_capture')?lookbackSensitivity(dataset,request):action==='sensitivity_compare'?compareSensitivity(dataset,request):(action==='labels'||action==='label_capture')?labelStats(dataset,request):(action==='relationship'||action==='relationship_capture')?featureRelationship(dataset,request):action==='score'?scoreRule(dataset,request):action==='sensitivity'?sensitivity(dataset,request):(action==='forest'||action==='forest_capture')?optimizeForest(dataset,request):optimize(dataset,request);
  if (comparing && product==='trenches') result.portfolio=replayTrenchesPortfolio(dataset,request);
  const out=action==='compare_capture'?{result,dataset,engine:engineFingerprint()}:action==='forest_capture'?{result,dataset,engine:forestFingerprint()}:action==='threshold_capture'?{result,dataset,engine:thresholdFingerprint()}:action==='relationship_capture'?{result,dataset,engine:relationshipFingerprint()}:action==='label_capture'?{result,dataset,engine:labelFingerprint()}:action==='lookback_capture'?{result,dataset,engine:lookbackFingerprint()}:['threshold_fold_evidence','threshold_fold_observations'].includes(action)?{result,engine:thresholdFoldFingerprint()}:(action==='forest_path_score'||action==='forest_heuristics')?{result,engine:forestFingerprint(),scoring_engine:pathScoreFingerprint()}:result;parentPort.postMessage({ok:true,result:workerData.pin?{result:out,dataset,mapping:mappingFingerprint()}:out});
} catch(error) {parentPort.postMessage({ok:false,error:String(error.message).slice(0,1000)});}
