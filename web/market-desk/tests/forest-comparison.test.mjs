import {test} from 'node:test';
import assert from 'node:assert/strict';
import {compareForestExperiments} from '../research/forest-comparison.mjs';

test('forest comparison refuses different evidence, windows, labels and calculation versions',()=>{
  const base={product:'pinechart',question:'Model',result:{status:'exploratory',settings:{features:[{id:'midpoint'}],folds:[{start:2,end:3}],holdout_start:3,evaluated_at:5,task:'classification',target:{op:'>',threshold:0},seed:1,trees:4},outcome:{unit:'price_change'},costs:{description:'none'},selection:{config:{depth:2},fold_brier:.2,train:{samples:8},holdout:{samples:4,brier:.3,baseline_brier:.4}}}};
  const records=new Map([['a',{...structuredClone(base),id:'a'}],['b',{...structuredClone(base),id:'b'}]]);
  const snapshots=new Map([['a',{sha256:'a',engine:{sha256:'e',node:'v'}}],['b',{sha256:'a',engine:{sha256:'e',node:'v'}}]]);
  const jobs={getForestExperiment:id=>records.get(id),getForestExperimentSnapshot:id=>snapshots.get(id)};
  assert.equal(compareForestExperiments(jobs,['a','b']).experiments.length,2);
  assert.throws(()=>compareForestExperiments(jobs,['a','a']),/distinct/);
  for(const [change,restore] of [
    [()=>snapshots.get('b').sha256='b',()=>snapshots.get('b').sha256='a'],
    [()=>snapshots.get('b').engine.sha256='other',()=>snapshots.get('b').engine.sha256='e'],
    [()=>records.get('b').result.settings.holdout_start=4,()=>records.get('b').result.settings.holdout_start=3],
    [()=>records.get('b').result.settings.train_start=1,()=>delete records.get('b').result.settings.train_start],
    [()=>records.get('b').result.settings.holdout_end=4,()=>delete records.get('b').result.settings.holdout_end],
    [()=>records.get('b').result.settings.embargo_seconds=1,()=>delete records.get('b').result.settings.embargo_seconds],
    [()=>records.get('b').result.settings.features=[{id:'spread'}],()=>records.get('b').result.settings.features=[{id:'midpoint'}]],
    [()=>records.get('b').result.settings.target.threshold=1,()=>records.get('b').result.settings.target.threshold=0],
  ]) {change();assert.throws(()=>compareForestExperiments(jobs,['a','b']),/same snapshot/);restore()}
  records.get('b').result.status='insufficient_data';assert.throws(()=>compareForestExperiments(jobs,['a','b']),/complete result/);
});
