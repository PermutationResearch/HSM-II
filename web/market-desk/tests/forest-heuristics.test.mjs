import {test} from 'node:test';
import assert from 'node:assert/strict';
import {forestHeuristics} from '../research/forest-heuristics.mjs';

test('rank paths on training, fold training overlaps, and preserve holdout evidence',()=>{
 const row=(at,x,outcome)=>({entity:'asset',at,facts:{x:{value:x,available_at:at,source:'fixture'}},outcome:{value:outcome,end_at:at+1,available_at:at+1}});
 const dataset={product:'fixture',features:[{id:'x'}],rows:[row(10,2,.2),row(20,4,-.1),row(31,2,-.2),row(33,4,.9)],outcome:{unit:'change'},costs:{description:'none'},provenance:{source:'fixture'}};
 const settings={features:[{id:'x'}],holdout_start:30,evaluated_at:100,task:'classification',target:{op:'>',threshold:0}};
 const path=(op,value)=>({conditions:[{id:'x',op,value}],prediction:.5,bootstrap_samples:10});
 const result=forestHeuristics(dataset,settings,[path('<=',3),path('<=',3),path('>',3)],{min_samples:1,overlap:.8});
 assert.equal(result.schema,'research-forest-heuristics/v1');assert.equal(result.rules.length,2);
 assert.equal(result.rules[0].path_index,0,'training positive rate determines ordering despite worse holdout');
 assert.deepEqual(result.rules[0].duplicates,[{path_index:1,training_overlap:1}]);
 assert.equal(result.rules[0].holdout.positive_rate,0);assert.equal(result.rules[1].holdout.positive_rate,1);
 assert.equal(forestHeuristics(dataset,settings,[path('<=',3),path('>',3)],{min_samples:2,overlap:.8}).rules.length,0);
 const many=Array.from({length:12},(_,i)=>path(i===11?'>':'<=',3));
 const expanded=forestHeuristics(dataset,settings,many,{min_samples:1,overlap:.8});
 assert.equal(expanded.total_paths,12);
 assert.ok(expanded.rules.some(rule=>rule.path_index===11),'a later distinct path remains available for review');
});

test('training overlap remains exact across multiple bitset words',()=>{
 const row=(at,x)=>({entity:'asset',at,facts:{x:{value:x,available_at:at,source:'fixture'}},outcome:{value:1,end_at:at+1,available_at:at+1}});
 const dataset={product:'fixture',features:[{id:'x'}],rows:Array.from({length:64},(_,i)=>row(10+i*2,i)),outcome:{unit:'change'},costs:{description:'none'},provenance:{source:'fixture'}};
 const settings={features:[{id:'x'}],holdout_start:200,evaluated_at:300};
 const paths=[{conditions:[{id:'x',op:'<=',value:47}]},{conditions:[{id:'x',op:'>',value:15}]}];
 const result=forestHeuristics(dataset,settings,paths,{min_samples:1,overlap:.5});
 assert.equal(result.rules.length,1);
 assert.deepEqual(result.rules[0].duplicates,[{path_index:1,training_overlap:.5}]);
 assert.equal(forestHeuristics(dataset,settings,paths,{min_samples:1,overlap:.51}).rules.length,2);
});
