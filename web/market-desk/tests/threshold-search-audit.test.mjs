import {test} from 'node:test';
import assert from 'node:assert/strict';
import {auditThresholdSearch} from '../research/threshold-search-audit.mjs';
import {auditThresholdFolds} from '../research/threshold-search-fold-audit.mjs';
import {normalizeDataset,optimize} from '../research/common-engine.mjs';
import {runAgentTurn} from '../../research/core/local-research-agent.mjs';

test('audit reconstructs seeded draws, including duplicates, without inventing scores',()=>{
 const result={settings:{features:[{id:'price'}],seed:1,trials:20},eligible_candidates:12,candidates:[]},audit=auditThresholdSearch(result);
 assert.equal(audit.draws.length,20);assert.equal(audit.unique_specs+audit.duplicate_draws,20);assert.ok(audit.duplicate_draws>0);assert.equal(audit.eligible_candidates,12);assert.ok(audit.draws.every(row=>!('score' in row)));assert.match(audit.note,/not.*significance/i);
 const ranked=audit.draws[0].spec;assert.equal(auditThresholdSearch({...result,candidates:[{search_spec:ranked}]}).draws[0].retained_ranks[0],1);
 assert.throws(()=>auditThresholdSearch({...result,candidates:[{search_spec:[{id:'unknown',op:'>',q:.2}]}]}),/not found/i);
});

test('chat streams the complete audit as a table while keeping model context bounded',async()=>{
 const draws=Array.from({length:200},(_,i)=>({draw:i+1,spec:[{id:'x',op:'>',q:.5}],occurrences:200,eligible:true,fold_mean:.2,rank:i+1,folds:Array.from({length:10},()=>({validation:{samples:20,mean:.2},details:'x'.repeat(100)}))}));
 const payload={schema:'research-threshold-search-audit/v1',experiment_id:'fixture',product:'thelma',snapshot_sha256:'a'.repeat(64),trials:200,unique_specs:1,duplicate_draws:199,eligible_candidates:200,draws,outcome:{unit:'percentage_points'},costs:{description:'Fixture costs'},note:'Validation only; not independent forward evidence.'},events=[];let turn=0;
 const tool={name:'audit_threshold_search',inputSchema:{type:'object'},handler:()=>payload};await runAgentTurn({question:'Show the search audit',tools:[tool],emit:event=>events.push(event),modelCall:async({messages})=>{if(turn++===0)return {tool_calls:[{function:{name:tool.name,arguments:{}}}]};const envelope=JSON.parse(messages.at(-1).content);assert.equal(envelope.trials,200);assert.ok(envelope.model_context_truncated);assert.ok(envelope.evidence_id);assert.ok(envelope.draws.length<=3);return {content:'The validation search audit is shown.'}}});
 const visuals=events.filter(event=>event.type==='ui_spec'&&!event.partial);assert.equal(visuals.length,1);assert.equal(visuals[0].spec.elements.root.props.grid.records.length,200);assert.equal(visuals[0].spec.elements.root.props.title,'Threshold search coverage');assert.equal(events.some(event=>event.type==='evidence'&&event.name===tool.name),false,'the complete audit is not dumped as a raw chat card');
});

test('fold reconstruction retains rejected draws and refuses changed saved scores',()=>{
 const base=1700000000,iso=at=>new Date(at*1000).toISOString(),decisions=Array.from({length:30},(_,i)=>{const at=base+i*100;return {symbol:'X',decision_at:iso(at),factors:{x:{value:i%4,available_at:iso(at),source:'fixture'}},outcome:{return_pct:i%3,benchmark_return_pct:0,horizon_end:iso(at+20),observed_at:iso(at+20),benchmark_observed_at:iso(at+20)}};}),dataset=normalizeDataset('thelma',{decisions}),settings={features:[{id:'x'}],folds:[{start:base+1000,end:base+2000}],holdout_start:base+2000,evaluated_at:base+4000,seed:1,trials:20,min_samples:50};
 const result=optimize(dataset,settings),audit=auditThresholdFolds(dataset,result);assert.equal(result.eligible_candidates,0);assert.equal(audit.draws.length,20);assert.ok(audit.draws.every(draw=>draw.eligible===false&&draw.rank===null&&draw.fold_mean===null));
 const eligible=optimize(dataset,{...settings,min_samples:1});const changed=structuredClone(eligible);changed.candidates[0].folds[0].validation.mean+=1;assert.throws(()=>auditThresholdFolds(dataset,changed),/differ from saved ranks/);
});
