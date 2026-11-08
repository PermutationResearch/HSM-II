import {studyPolymarketThreshold} from './polymarket-threshold-study.mjs';

export function sweepPolymarketThresholds(history,{token_id,split,op,thresholds}) {
 if(!Array.isArray(thresholds)||thresholds.length<2||thresholds.length>20||thresholds.some(value=>typeof value!=='number'||!Number.isFinite(value)||value<0||value>1)||new Set(thresholds).size!==thresholds.length)throw Error('Provide 2–20 unique thresholds between 0 and 1');
 const studies=thresholds.map(threshold=>studyPolymarketThreshold(history,{token_id,split,op,threshold}));
 const first=studies[0];return {schema:'polymarket-threshold-sweep/v1',token_id,source:first.source,source_sha256:first.source_sha256,observed_at:first.observed_at,interval:first.interval,split,op,unit:first.unit,coverage:first.coverage,excluded:first.excluded,rows:studies.map(({threshold,train,holdout})=>({threshold,train,holdout})),costs:first.costs,note:'Exploratory sensitivity sweep; selecting from these results introduces multiple-testing bias. Holdout results are not independent after inspection. Retrospective provider prices are not executable fills or verified point-in-time data.'};
}
