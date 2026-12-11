import 'node:test'; // Declares the runner these top-level asserts run under, for scripts/ci-suite-inventory.mjs.
import assert from 'node:assert/strict';
import {comparisonSpecStream} from '../core/json-runtime/comparison-specstream.mjs';
import test from 'node:test';

test('streams validated comparison results and rejects invalid statistics', () => {
const score=(mean,samples)=>({holdout:{mean,samples,eligible:4},baseline:{holdout:{mean:-.312}},outcome:{unit:'modeled_return_pct'}});
const input={question:'NVDA comparison',product:'trenches',request:{split:1700000000,holdout_end:1700100000},result:{check:{costs:{description:'Fees modeled.'}},note:'Exploratory.',alternatives:[{name:'below',score:score(.065,3)},{name:'above',score:score(-1.442,1)}]}};
const states=[...comparisonSpecStream(input)];
assert.ok(states.length>=4,'the comparison arrives in incremental states');
const counts=states.map(s=>s.elements?.root?.children?.length||0);
assert.ok(counts.includes(1)&&counts.includes(2),'each rule arrives separately');
const last=states.at(-1);assert.equal(last.elements[last.elements.root.children[1]].props.score.holdout.mean,-1.442,'the signed value is preserved');
const snapshot={schema:'research-dataset/v1',sha256:'a'.repeat(64),engine:{sha256:'b'.repeat(64),node:'v24'}};const withSnapshot=[...comparisonSpecStream({...input,snapshot})].at(-1);assert.deepEqual(withSnapshot.elements.root.props.snapshot,snapshot,'saved snapshot metadata reaches the streamed visual');
const withCoverage=structuredClone(input);withCoverage.result.check={provenance:{sha256:'c'.repeat(64),source_schema:'ironflow-hyperliquid-outcomes/fills',revision:'d'.repeat(40),attribution:'Ironflow',historical_availability:'Original publication is not verified.'},coverage:{input:687,outcome_eligible:269,excluded:{missing_outcome:418}},source_coverage:{market_id:209770,minute_buckets:687,ambiguous_closes:216},costs:{description:'No fees.'}};
const evidenceState=[...comparisonSpecStream(withCoverage)].at(-1).elements.root.props.check;assert.equal(evidenceState.provenance.historical_availability,'Original publication is not verified.');assert.equal(evidenceState.provenance.attribution,'Ironflow');assert.equal(evidenceState.coverage.outcome_eligible,269);assert.equal(evidenceState.source_coverage.ambiguous_closes,216);
const shadow=structuredClone(input);shadow.product='pinechart_shadow_history';shadow.result.check.source_coverage={markets:['#10','#11'],connections:3,sampled_observations:12,adjacent_pairs:8,files_available:5,files_processed:4,truncated:true};
assert.deepEqual([...comparisonSpecStream(shadow)].at(-1).elements.root.props.check.source_coverage,shadow.result.check.source_coverage,'shadow history coverage survives streaming');
const singleShadow=structuredClone(input);singleShadow.product='pinechart_shadow';singleShadow.result.check.source_coverage={market:{coin:'#42',target:50000,expiry:1700100000},connection_started_at:1700000000,connection_status:'disconnected',sampled_observations:12,adjacent_pairs:8,malformed_lines:2};
assert.deepEqual([...comparisonSpecStream(singleShadow)].at(-1).elements.root.props.check.source_coverage,singleShadow.result.check.source_coverage,'single shadow market and connection evidence survives streaming');
const crossover=structuredClone(input);crossover.result.alternatives[0].score.rule=[{id:'fast',op:'>',right_id:'slow'}];
const crossoverState=[...comparisonSpecStream(crossover)].at(-1);assert.equal(crossoverState.elements['rule-0'].props.score.rule[0].right_id,'slow','feature comparison survives visual streaming');
const withStats=structuredClone(input);Object.assign(withStats.result.alternatives[0].score.holdout,{median:0.04,positive_rate:0.75});
const statsState=[...comparisonSpecStream(withStats)].at(-1);assert.equal(statsState.elements['rule-0'].props.score.holdout.median,0.04,'holdout median reaches Outcomes');assert.equal(statsState.elements['rule-0'].props.score.holdout.positive_rate,0.75,'holdout positive rate reaches Outcomes');
withStats.result.alternatives[0].score.holdout.median=null;assert.equal([...comparisonSpecStream(withStats)].at(-1).elements['rule-0'].props.score.holdout.median,null,'missing median is not converted to zero');
withStats.result.alternatives[0].score.holdout.positive_rate=Infinity;assert.throws(()=>[...comparisonSpecStream(withStats)],/Invalid/,'non-finite rates are refused');
assert.throws(()=>[...comparisonSpecStream({...input,result:{...input.result,alternatives:[{name:'bad',score:score(Infinity,1)}]}})],/Invalid/,'non-finite data is refused');
console.log('json-render SpecStream: validated incremental comparison states passed');
});
