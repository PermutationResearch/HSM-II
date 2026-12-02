import test from 'node:test';
import assert from 'node:assert/strict';
import {categoryDomain,dataViewModel,formatVisualValue} from '../ui/composer-data-model.mjs';

test('funding values preserve the host-normalized percentage and explicit payment interval',()=>{
 const visual={kind:'funding',title:'BTC funding · every 1 hour',unit:'%',series:[{id:'funding',label:'Hourly funding',rows:[{time:100,value:0.00125},{time:200,value:-0.0005}]}],summary:[{id:'current',label:'Last hourly payment',value:0.00125,unit:'%',suffix:'Every 1 hour'}]};
 const model=dataViewModel(visual);
 assert.equal(model.mode,'time-series');assert.equal(model.series[0].rows[0].value,0.00125);
 assert.equal(formatVisualValue(model.summary[0].value,model.summary[0].unit),'0.00125%');assert.equal(model.summary[0].suffix,'Every 1 hour');
 assert.equal(formatVisualValue(-0.0005,'%'),'-0.0005%');
});

test('prediction cents and a genuine zero outcome price are not scaled again or dropped',()=>{
 const model=dataViewModel({kind:'prediction',title:'Outcome price',unit:'¢',bounds:[0,100],series:[{id:'yes',label:'Yes',rows:[{time:0,value:0},{time:1,value:42.5}]}]});
 assert.equal(model.mode,'time-series');assert.deepEqual(model.bounds,[0,100]);assert.deepEqual(model.series[0].rows,[{time:0,value:0},{time:1,value:42.5}]);
 assert.equal(formatVisualValue(0,'¢'),'0¢');assert.equal(formatVisualValue(model.summary[0].value,'¢'),'42.5¢');
});

test('multiple funding or prediction series keep their actual units unless performance comparison is explicit',()=>{
 for(const [kind,unit,first,second] of [['funding','%',0.001,-0.002],['prediction','¢',23,68]]){
  const visual={kind,unit,series:[{id:'a',label:'First source',rows:[{time:1,value:first},{time:2,value:second}]},{id:'b',label:'Second source',rows:[{time:1,value:second},{time:2,value:first}]}]};
  const model=dataViewModel(visual);
  assert.equal(model.comparison,false,`${kind} is a value comparison, not rebased performance`);assert.equal(model.unit,unit);
  assert.deepEqual(model.series.map(entry=>entry.rows.map(row=>row.value)),[[first,second],[second,first]]);
  assert.equal(dataViewModel({...visual,comparison:'true'}).comparison,false,'a truthy value does not opt into performance rebasing');
  assert.equal(dataViewModel({...visual,comparison:true}).comparison,true,'only an explicit backend declaration permits performance comparison');
 }
});

test('source-provided close series stay chronological and retain all bounded valid points',()=>{
 const rows=Array.from({length:999},(_,index)=>({time:1000-index,value:index===0?0:index}));
 const model=dataViewModel({title:'Daily close',unit:'USD',series:[{id:'close',label:'Close',rows:[...rows,{time:1001,value:null},{time:NaN,value:2}]}]});
 assert.equal(model.series[0].rows.length,1000);assert.equal(model.series[0].rows[0].time,2);assert.equal(model.series[0].rows.at(-1).time,1001);assert.equal(model.series[0].rows.at(-1).value,null);
 assert.equal(model.summary[0].value,0,'the latest measured zero remains a real observation before the missing endpoint');
 assert.equal(rows[0].time,1000,'normalization does not mutate the retained payload');
});

test('missing values with valid source timestamps remain graph breaks rather than implied measurements',()=>{
 const model=dataViewModel({title:'Observed funding',unit:'%',series:[{id:'funding',rows:[{time:1,value:0.01},{time:2,value:null},{time:3,value:0.02}]}]});
 assert.equal(model.mode,'time-series');assert.deepEqual(model.series[0].rows,[{time:1,value:0.01},{time:2,value:null},{time:3,value:0.02}]);
 const one=dataViewModel({unit:'%',series:[{rows:[{time:1,value:null},{time:2,value:0},{time:3,value:null}]}]});
 assert.equal(one.mode,'summary','missing time markers do not turn one measurement into a history');assert.equal(one.summary[0].value,0);
});

test('real category comparisons retain negative values and use one zero baseline',()=>{
 const model=dataViewModel({kind:'comparison',title:'Venue funding',unit:'%',categories:[{id:'a',label:'Venue A · 1 hour',value:-0.01},{id:'b',label:'Venue B · 1 hour',value:0.02},{id:'c',label:'Venue C · 1 hour',value:0}]});
 assert.equal(model.mode,'comparison');assert.deepEqual(model.categories.map(row=>row.value),[-0.01,0.02,0]);
 assert.deepEqual(categoryDomain(model.categories),{minimum:-0.01,maximum:0.02});assert.deepEqual(categoryDomain([{value:0},{value:0}]),{minimum:0,maximum:1});
});

test('one retained observation yields a summary and absent data does not manufacture a series',()=>{
 assert.equal(dataViewModel(null),null);
 const single=dataViewModel({unit:'USD',series:[{rows:[{time:100,value:7}]}]});
 assert.equal(single.mode,'summary');assert.equal(single.summary[0].value,7);
 const empty=dataViewModel({kind:'funding',unit:'%',series:[{rows:[{time:100,value:null}]}]});
 assert.equal(empty.mode,'empty');assert.deepEqual(empty.series,[]);assert.deepEqual(empty.summary,[]);
 const current=dataViewModel({kind:'funding',unit:'%',summary:[{label:'Last payment',value:0,suffix:'Provider interval unknown'}]});
 assert.equal(current.mode,'summary');assert.equal(current.summary[0].value,0);assert.equal(current.summary[0].suffix,'Provider interval unknown');
});

test('sampling and invalid observations are disclosed using the host coverage contract',()=>{
 const model=dataViewModel({coverage:{input_rows:2100,valid_rows:2000,shown_rows:1000,excluded_invalid:100,sampled:true},notes:['Indicative source data.']});
 assert.deepEqual(model.notes,['Indicative source data.','Showing 1,000 of 2,000 valid observations.','100 invalid observations excluded.']);
 assert.equal(formatVisualValue(0.0000000125,'%'),'1.25E-8%','small nonzero rates must not be displayed as zero');
 assert.equal(formatVisualValue(null,'%'),'—');
});
