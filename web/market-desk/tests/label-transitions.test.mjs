import assert from 'node:assert/strict';
import { labelStats } from '../research/label-stats.mjs';

const at=1_577_836_800;
const row=(entity,offset,value)=>({entity,at:at+offset,facts:{x:{value:1,available_at:at+offset,source:'fixture'}},outcome:{value,end_at:at+offset+1,available_at:at+offset+1}});
const dataset={product:'test',features:[{id:'x'}],outcome:{unit:'pct'},costs:{description:'none'},rows:[
  row('A',0,1),row('A',10,2),row('A',20,-1),row('A',30,-1),row('A',40,1),
  row('B',0,-1),row('B',10,1),row('B',10,-1),row('B',20,1),
]};
const result=labelStats(dataset,{features:[{id:'x'}],split:at+100,evaluated_at:at+200});
assert.equal(result.train.label_all.transitions.flips,2,'transitions count changes within an unambiguous entity sequence');
assert.equal(result.train.label_all.transitions.longest_positive_run_observations,2);
assert.equal(result.train.label_all.transitions.longest_negative_run_observations,2);
assert.equal(result.train.label_all.transitions.ambiguous_observations,2,'duplicate entity timestamps break sequences');
assert.equal(result.holdout.label_all.transitions.flips,0);
const missingOutcome=row('C',10,1);missingOutcome.outcome.value=null;
const missingFeature=row('D',10,1);missingFeature.facts.x.value=null;
const interrupted={...dataset,rows:[row('C',0,1),missingOutcome,row('C',20,1),row('D',0,1),missingFeature,row('D',20,1)]};
const diagnostics=labelStats(interrupted,{features:[{id:'x'}],split:at+100,evaluated_at:at+200});
assert.equal(diagnostics.train.label_all.transitions.longest_positive_run_observations,3,'the all-outcome sequence retains feature-missing observations');
assert.equal(diagnostics.train.label_all.transitions.adjacent_pairs,2,'missing outcomes break an all-outcome sequence');
assert.equal(diagnostics.train.label_feature_complete.transitions.adjacent_pairs,0,'missing outcomes and features break feature-complete sequences');
assert.equal(diagnostics.train.label_feature_complete.transitions.longest_positive_run_observations,1);
const tiedMissing=row('E',10,1);tiedMissing.outcome.value=null;
const tied={...dataset,rows:[row('E',0,1),row('E',10,1),tiedMissing,row('E',20,1)]};
const tieDiagnostics=labelStats(tied,{features:[{id:'x'}],split:at+100,evaluated_at:at+200});
assert.equal(tieDiagnostics.train.label_all.transitions.adjacent_pairs,0,'an excluded duplicate still breaks an ambiguous timestamp');
assert.equal(tieDiagnostics.train.label_all.transitions.ambiguous_observations,1,'the eligible observation at an ambiguous time is reported');
const zones={kind:'time_zones',entity:'A',intervals:[{start:at,end:at+20},{start:at+40,end:at+41}]};
const marked=labelStats(dataset,{features:[{id:'x'}],split:at+25,evaluated_at:at+200,target:zones});
assert.equal(marked.train.label_all.samples,3,'only the selected entity contributes');assert.equal(marked.train.label_all.positive_count,2,'interval start is inclusive and end is exclusive');assert.equal(marked.holdout.label_all.positive_count,1);assert.equal(marked.train.marked_outcomes.samples,2);assert.equal(marked.train.unmarked_outcomes.samples,1);assert.match(marked.note,/retrospective/i);
assert.throws(()=>labelStats(dataset,{features:[{id:'x'}],split:at+25,evaluated_at:at+200,target:{...zones,entity:'unknown'}}),/entity/i);
assert.throws(()=>labelStats(dataset,{features:[{id:'x'}],split:at+25,evaluated_at:at+200,target:{...zones,intervals:[{start:at,end:at+20},{start:at+10,end:at+30}]}}),/interval/i);
assert.throws(()=>labelStats(dataset,{features:[{id:'x'}],split:at+25,evaluated_at:at+200,target:{...zones,intervals:[{start:at,end:at+201}]}}),/interval/i);
