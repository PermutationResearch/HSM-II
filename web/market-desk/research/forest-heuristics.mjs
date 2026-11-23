import {prepareForestPathScorer} from './forest-path-score.mjs';

function popcount(value){value=value-((value>>>1)&0x55555555);value=(value&0x33333333)+((value>>>2)&0x33333333);return Math.imul((value+(value>>>4))&0x0f0f0f0f,0x01010101)>>>24;}

// Training overlap and ranking never inspect holdout values.
export function forestHeuristics(dataset,settings,paths,{min_samples=5,overlap=.8}={}) {
  if(!Array.isArray(paths)||paths.length>512||!Number.isSafeInteger(min_samples)||min_samples<1||min_samples>1000||!Number.isFinite(overlap)||overlap<=0||overlap>1) throw new Error('Provide up to 512 paths, 1–1000 minimum samples and overlap in (0, 1]');
  const scorer=prepareForestPathScorer(dataset,settings),rows=scorer.train;
  const ranked=paths.map((path,path_index)=>{
    const score=scorer.score(path.conditions);
    const selected=new Uint32Array(Math.ceil(rows.length/32));rows.forEach((row,i)=>{if(path.conditions.every(c=>c.op==='>'?row.values[c.id]>c.value:row.values[c.id]<=c.value))selected[i>>>5]|=1<<(i&31)});
    const rank=settings.task==='classification'?score.train.positive_rate:score.train.mean_outcome;
    return {path_index,rule:path.conditions,bootstrap_prediction:path.prediction,bootstrap_samples:path.bootstrap_samples,train:score.train,holdout:score.holdout,rank,selected};
  }).filter(row=>row.train.samples>=min_samples&&Number.isFinite(row.rank)).sort((a,b)=>b.rank-a.rank||b.train.samples-a.train.samples||a.path_index-b.path_index);
  const rules=[];
  for(const row of ranked){let duplicate=null;for(const prior of rules){let intersection=0;for(let i=0;i<row.selected.length;i++)intersection+=popcount(row.selected[i]&prior.selected[i]);const union=row.train.samples+prior.train.samples-intersection;const similarity=union?intersection/union:0;if(similarity>=overlap){duplicate={prior,similarity};break}}
    if(duplicate)duplicate.prior.duplicates.push({path_index:row.path_index,training_overlap:duplicate.similarity});else rules.push({...row,duplicates:[]});
  }
  return {schema:'research-forest-heuristics/v1',product:dataset.product,ranking:settings.task==='classification'?'training target-positive rate':'training mean outcome',min_training_samples:min_samples,overlap_threshold:overlap,total_paths:paths.length,eligible_paths:ranked.length,rules:rules.map(({selected,rank,...row})=>row),outcome:dataset.outcome,costs:dataset.costs,provenance:dataset.provenance,note:(settings.target?.kind==='time_zones'?'Retrospective time-zone labels may use hindsight. ':'')+'Only the saved forest’s returned tree paths are included. Ranking and Jaccard overlap use training observations only. Holdout results are exploratory; selecting a rule using them requires a fresh independent test. Tree paths are not forest predictions or portfolio returns.'};
}
