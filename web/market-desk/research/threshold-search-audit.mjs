// Reconstruct the optimizer's bounded seeded draws without changing its calculation fingerprint.
import {featureKey} from './common-engine.mjs';

const key=spec=>JSON.stringify(spec.map(({id,op,q})=>({id,op,q})).sort((a,b)=>a.id<b.id?-1:a.id>b.id?1:a.op<b.op?-1:a.op>b.op?1:a.q-b.q));
export function auditThresholdSearch(result){
 const {features,seed,trials}=result?.settings||{};
 if(!Array.isArray(features)||features.length<1||features.length>64||features.some(feature=>typeof featureKey(feature)!=='string'||!featureKey(feature))||new Set(features.map(featureKey)).size!==features.length||!Number.isSafeInteger(seed)||!Number.isSafeInteger(trials)||trials<1||trials>200||!Number.isSafeInteger(result.eligible_candidates)||result.eligible_candidates<0||result.eligible_candidates>trials||!Array.isArray(result.candidates)||result.candidates.length>10)throw Error('Invalid saved threshold search settings');
 let state=seed>>>0;const random=()=>{state=(Math.imul(state,1664525)+1013904223)>>>0;return state/4294967296;};
 const counts=new Map(),draws=[];
 for(let i=0;i<trials;i++){
  const pool=[...features],count=pool.length>1&&random()<.5?2:1,spec=[];
  for(let j=0;j<count;j++){const feature=pool.splice(Math.floor(random()*pool.length),1)[0];spec.push({id:featureKey(feature),op:random()<.5?'>':'<=',q:[.2,.35,.5,.65,.8][Math.floor(random()*5)]});}
  const identity=key(spec);counts.set(identity,(counts.get(identity)||0)+1);draws.push({draw:i+1,spec,identity});
 }
 const ranks=new Map();for(const [index,candidate] of result.candidates.entries()){
  if(!Array.isArray(candidate.search_spec)||!candidate.search_spec.length)throw Error('Saved ranked search specification is unavailable');
  const identity=key(candidate.search_spec);if(!counts.has(identity))throw Error('Saved ranked search specification not found among reconstructed draws');
  const matches=ranks.get(identity)||[];matches.push(index+1);if(matches.length>counts.get(identity))throw Error('Saved ranks exceed reconstructed draws');ranks.set(identity,matches);
 }
 return {schema:'research-threshold-search-audit/v1',trials,eligible_candidates:result.eligible_candidates,unique_specs:counts.size,duplicate_draws:trials-counts.size,draws:draws.map(({draw,spec,identity})=>({draw,spec,occurrences:counts.get(identity),retained_ranks:ranks.get(identity)||[]})),note:'Reconstructed seeded specifications; ranks identify matching specifications, not individual duplicate draws. Eligibility and scores of unretained draws are unavailable. Duplicate counts are not a statistical significance or multiple-testing correction.'};
}
