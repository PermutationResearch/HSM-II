import {test} from 'node:test';
import assert from 'node:assert/strict';
import {checkResearchData} from '../research/data-check.mjs';
import {presentationHints} from '../../research/core/presentation-hints.mjs';
import {validateVisual} from '../../research/core/json-runtime/visual-catalog.mjs';

test('joint coverage excludes missing, late and immature inputs without inventing a shared history',()=>{
 const fact=(value,available_at)=>({value,available_at,source:'fixture'});
 const row=(at,x,y,outcomeAvailable)=>({entity:'asset',at,facts:{x,y},outcome:{value:.1,end_at:at+1,available_at:outcomeAvailable}});
 const dataset={product:'fixture',features:[{id:'x'},{id:'y'}],rows:[row(1,fact(1,1),null,2),row(2,null,fact(1,2),3),row(3,fact(1,3),fact(1,3),10),row(4,fact(1,4),fact(1,4),5),row(5,fact(1,5),fact(1,6),7),row(6,null,null,7)],outcome:{unit:'change'},costs:{description:'none'},provenance:{source_schema:'fixture'}};
 const result=checkResearchData(dataset,[{id:'x'},{id:'y'}],8);
 assert.equal(result.coverage.features.y.late,1);
 assert.equal(result.coverage.outcome_eligible,5);
 assert.deepEqual(result.coverage.joint,{feature_complete:2,complete_with_outcomes:1,first_at:3,last_at:4});
 assert.deepEqual(result.coverage.feature_impact,[{feature:'y',missing_observations:3,exclusive_loss_observations:2,exclusive_loss_mature_outcomes:2,first_available_at:2,last_available_at:4},{feature:'x',missing_observations:2,exclusive_loss_observations:1,exclusive_loss_mature_outcomes:1,first_available_at:1,last_available_at:5}]);
});

test('data check distinguishes absent, invalid and not-yet-available records',()=>{
 const fact={value:1,available_at:1,source:'fixture'},outcome=(value,end_at,available_at)=>({value,end_at,available_at});
 const row=(at,entity,result)=>({at,entity,facts:{x:fact},outcome:result});
 const dataset={product:'fixture',features:[{id:'x'}],rows:[row(null,'a',null),row(20,'a',null),row(1,'',null),row(1,'a',null),row(2,'a',outcome(1,2,3)),row(3,'a',outcome(1,4,12)),row(4,'a',outcome(1,5,6))],outcome:{unit:'change'},costs:{},provenance:{}};
 const check=checkResearchData(dataset,[{id:'x'}],10),coverage=check.coverage;
 assert.deepEqual(coverage.exclusion_reasons,{missing_time:1,future_time:1,missing_entity:1,missing_outcome:1,invalid_outcome_timing:1,pending_outcome:1});
 assert.equal(coverage.excluded.invalid_time,3);assert.equal(coverage.excluded.missing_outcome,3);assert.equal(coverage.outcome_eligible,1);
 const visual=presentationHints('research_workspace',check).available.find(item=>item.visual.title==='Excluded observations')?.visual;assert.ok(validateVisual(visual));assert.equal(visual.grid.records.find(row=>row.reason==='Pending outcome').count,1);
});

test('data check reports ambiguous entity timestamps without counting future or unrelated rows',()=>{
 const fact={value:1,available_at:1,source:'fixture'},row=(entity,at)=>({entity,at,facts:{x:fact},outcome:{value:.1,end_at:at+1,available_at:at+1}});
 const dataset={product:'fixture',features:[{id:'x'}],rows:[row('a',1),row('a',1),row('a',1),row('b',1),row('a',2),row('a',2),row('b',20),row('b',20)],outcome:{unit:'change'},costs:{description:'none'},provenance:{}};
 const result=checkResearchData(dataset,[{id:'x'}],10);assert.deepEqual(result.coverage.duplicate_entity_timestamps,{groups:2,observations:5,excess_observations:3,entities:1});
 assert.match(result.coverage.duplicate_note,/not excluded/i);
 const visual=presentationHints('research_workspace',result).available.find(item=>item.visual.title==='Duplicate observation times')?.visual;assert.ok(validateVisual(visual));assert.equal(visual.grid.records.find(row=>row.measure==='Affected observations').count,5);
});

test('HIP-4 continuity reports absent recorded minutes and irregular intervals without changing transforms',()=>{
 const row=at=>({entity:'#10',at,facts:{x:{value:at,available_at:at,source:'fixture'}},outcome:{value:.1,end_at:at+60,available_at:at+60}});
 const dataset={product:'ironflow_hip4',features:[{id:'x'}],rows:[60,120,120,300,390,900].map(row),outcome:{unit:'change'},costs:{description:'none'},provenance:{source_schema:'ironflow-hyperliquid-outcomes/fills'}};
 const result=checkResearchData(dataset,[{id:'x',transform:'sma',window:2}],400),c=result.coverage.continuity;
 assert.deepEqual({cadence:c.cadence_seconds,unique:c.unique_times,gaps:c.gap_intervals,missing:c.minutes_without_bucket,irregular:c.irregular_intervals,longest:c.longest_interval_seconds},{cadence:60,unique:4,gaps:1,missing:2,irregular:1,longest:180});
 assert.match(c.note,/observation/i);const visual=presentationHints('research_workspace',result).available.find(item=>item.visual.title==='Recorded minute continuity')?.visual;assert.ok(validateVisual(visual));assert.equal(visual.grid.records.find(row=>row.measure==='Minutes without a recorded bucket').count,2);
});

test('HIP-4 rolling-window coverage reports elapsed time across missing and late inputs',()=>{
 const row=(at,value,available_at=at)=>({entity:'#10',at,facts:{x:{value,available_at,source:'fixture'}},outcome:{value:.1,end_at:at+60,available_at:at+60}});
 const dataset={product:'ironflow_hip4',features:[{id:'x'}],rows:[row(60,1),row(120,2),row(180,3,240),row(300,4),row(360,5),row(900,6)],outcome:{unit:'change'},costs:{description:'none'},provenance:{source_schema:'ironflow-hyperliquid-outcomes/fills'}};
 const result=checkResearchData(dataset,[{id:'x',key:'average',transform:'sma',window:2},{id:'x',key:'change',transform:'delta',window:2}],400),windows=result.coverage.rolling_window_spans;
 assert.deepEqual(windows.map(({feature,observations,complete_windows,nominal_seconds,stretched_windows,longest_seconds})=>({feature,observations,complete_windows,nominal_seconds,stretched_windows,longest_seconds})),[{feature:'average',observations:2,complete_windows:3,nominal_seconds:60,stretched_windows:1,longest_seconds:180},{feature:'change',observations:3,complete_windows:2,nominal_seconds:120,stretched_windows:2,longest_seconds:240}]);
 const visual=presentationHints('research_workspace',result).available.find(item=>item.visual.title==='Rolling-window elapsed time')?.visual;assert.ok(validateVisual(visual));assert.equal(visual.grid.records[0].stretched,1);
 const duplicate=structuredClone(dataset);duplicate.rows.push(structuredClone(dataset.rows[0]));const unavailable=checkResearchData(duplicate,[{id:'x',transform:'sma',window:2}],400).coverage.rolling_window_spans;assert.equal(unavailable,null,'duplicates must not produce a misleading elapsed-time report');
});
