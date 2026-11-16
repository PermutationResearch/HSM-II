const finite=n=>typeof n==='number'&&Number.isFinite(n)?n:null;
const range=values=>values.length?{from:Math.min(...values),to:Math.max(...values)}:{from:null,to:null};

// This describes the retained calculation. It does not certify strategy performance from a sample mean.
export function researchReporting(result,snapshot,request){
 const dataset=snapshot.dataset,coverage=result.coverage||result.check?.coverage||{},evaluated=finite(request.evaluated_at),rows=dataset.rows||[];
 const times=rows.map(r=>r.at).filter(n=>Number.isFinite(n)&&(evaluated===null||n<=evaluated));
 const costs=result.costs||dataset.costs||null;
 const samples={observations:finite(coverage.input)??rows.length,outcomes_known:finite(coverage.outcome_eligible),feature_complete:finite(coverage.joint?.feature_complete),duplicates:coverage.duplicate_entity_timestamps||null};
 return {schema:'research-report/v1',product:snapshot.product,snapshot_id:snapshot.id,source_sha256:dataset.provenance?.sha256||null,mapping_sha256:snapshot.engine?.sha256||null,
  evaluated_at:evaluated,outcome_known_cutoff:samples.outcomes_known===null?null:evaluated,observation_window:range(times),source_selection:snapshot.source??null,
  outcome:result.outcome||dataset.outcome||null,samples,costs:costs?{status:'source_description',description:costs.description??null,source:costs.source??null}:{status:'unavailable',description:null,source:null},
  exclusions:coverage.exclusion_reasons||coverage.excluded||null,feature_coverage:coverage.features||null,
  splits:{train_start:finite(request.train_start),split:finite(request.split),holdout_end:finite(request.holdout_end),embargo_seconds:finite(request.embargo_seconds)},
  regimes:{count:null,status:'not_measured'},performance:{qualified:false,reasons:['Descriptive research; independent forward strategy validation is not recorded.','The supplied cost description does not establish complete execution economics.',...(samples.outcomes_known!==null&&samples.outcomes_known<=10?['At most ten known outcomes; insufficient for a strategy-performance claim.']:[])]},
  note:'Counts are observations, not independent trades. A retained snapshot establishes the evidence boundary, not profitability or a leakage-free model pretraining history.'};
}

// A producer-side guard; it never changes the independent correctness grader or its expected answers.
// Current workspace studies are descriptive. Denials and technical alpha-intercept labels remain readable.
export const workspaceResearchRead=r=>r.tool==='research_workspace'||(r.tool==='zoom_evidence'&&r.payload?.kind==='evidence_zoom'&&r.payload.tool==='research_workspace');

export function screenResearchClaims(text,reads){
 if(!reads.some(workspaceResearchRead))return {text,withheld:0};
 let withheld=0;
 const output=String(text).split(/(\n+|(?<=[.!?;])\s+|\s+but\s+)/i).map(part=>{
  if(!part.trim())return part;
  const plain=part.replace(/[*_`]/g,'');
  const unsupported=[...plain.matchAll(/\b(?:alpha|edge|outperform(?:ance|s|ed|ing)?)\b/gi)].some(m=>{
   const before=plain.slice(0,m.index),after=plain.slice(m.index+m[0].length);
   if(/^alpha$/i.test(m[0])&&/^\s+(?:coefficient|intercept|parameter)\b/i.test(after))return false;
   if(/^edge$/i.test(m[0])&&/^\s+of\b/i.test(after))return false;
   const denied=/(?:\bnot|\bno|\bwithout)\s+(?:(?:a|an|the|evidence|proof|of|for|any|strategy|predictive|trading|economic|attributable|causal|net|independent|validated|proven|demonstrated|established|establish|demonstrate|prove|indicate|support)\s+){0,8}$/i.test(before)
    ||/^\s+(?:is\s+)?(?:unavailable|unproven|not\s+(?:yet\s+)?(?:established|demonstrated|proven|validated|measured))\b/i.test(after);
   return !denied;
  });
  if(!unsupported)return part;
  withheld++;return 'A strategy-performance statement was withheld: the retained study supports descriptive research only.';
 }).join('');
 return {text:output,withheld};
}

// Add current code-generated reporting beside a reopened frozen value; never rewrite that value or its handle.
export function withRetainedResearchReporting(tools,{evidence,snapshot}){
 return tools.map(tool=>tool.name!=='zoom_evidence'?tool:{...tool,handler:async args=>{
  const result=await tool.handler(args);if(result?.kind!=='evidence_zoom'||result.tool!=='research_workspace')return result;
  const retained=evidence.get(args.evidence_id),payload=retained.payload;
  if(payload?.research_report?.schema==='research-report/v1')return {...result,research_report:payload.research_report};
  if(!payload?.snapshot?.id)return result;const saved=snapshot(payload.snapshot.id);if(!saved)return result;
  let request;try{request=JSON.parse(retained.args.request_json||'{}')}catch{return result;}
  return {...result,research_report:researchReporting(payload,saved,request)};
 }});
}
