import test from 'node:test';
import assert from 'node:assert/strict';
import {dataViewModel} from '../ui/composer-data-model.mjs';
import {formatSourceTime,safeDocumentLink,selectTableRows,structuredDataModel,tableCoverageText} from '../ui/composer-structured-model.mjs';

test('nested record sets remain separate inspectable tables with their source fields and units',()=>{
 const visual={kind:'records',tables:[
  {id:'bids',title:'Bid levels',path:'book.bids',columns:[{key:'price',label:'Price',unit:'USD',type:'number'},{key:'size',label:'Size',unit:'BTC',type:'number'}],rows:[{price:10,size:2},{price:9,size:0}]},
  {id:'events',title:'Trade events',path:'events',columns:[{key:'at',label:'Observed',type:'timestamp'},{key:'confirmed',label:'Confirmed',type:'boolean'}],rows:[{at:0,confirmed:false}]},
 ]};
 const model=dataViewModel(visual);
 assert.equal(model.mode,'table');assert.equal(model.graphs.length,0,'mixed table units do not imply a graph');
 assert.deepEqual(model.tables.map(table=>[table.id,table.columns.map(column=>column.unit)]),[['bids',['USD','BTC']],['events',['','']]]);
 assert.equal(model.tables[0].rows[1].size,0);assert.equal(model.tables[1].rows[0].confirmed,false);
});

test('multiple declared graph measures keep incompatible units and their own summaries separate',()=>{
 const model=dataViewModel({kind:'series',title:'Lending state',views:[
  {id:'apy',title:'Borrow APY',unit:'%',series:[{id:'borrow',rows:[{time:1,value:4},{time:2,value:5}]}]},
  {id:'liquidity',title:'Available liquidity',unit:'USD',series:[{id:'liquidity',rows:[{time:1,value:100},{time:2,value:200}]}]},
 ]});
 assert.deepEqual(model.graphs.map(graph=>[graph.id,graph.unit,graph.summary[0].value]),[['apy','%',5],['liquidity','USD',200]]);
 assert.ok(model.graphs.every(graph=>graph.comparison===false),'separate measures never opt into performance rebasing');
});

test('local table search follows visible booleans and source units without losing zero values',()=>{
 const table=structuredDataModel({tables:[{id:'rows',columns:[{key:'name'},{key:'value',unit:'USD'},{key:'active'}],rows:[{name:'Empty balance',value:0,active:false},{name:'Funded',value:12,active:true}]}]}).tables[0];
 assert.deepEqual(selectTableRows(table,{query:'no'}).map(row=>row.name),['Empty balance']);
 assert.deepEqual(selectTableRows(table,{query:'0'}).map(row=>row.name),['Empty balance']);
 assert.equal(selectTableRows(table,{query:'USD'}).length,2);
 assert.equal(selectTableRows(table,{query:'absent'}).length,0);assert.equal(table.rows.length,2,'filtering does not change retained rows');
});

test('table sorting uses actual numeric order, stable ties and missing values last in both directions',()=>{
 const table={columns:[{key:'value'}],rows:[{id:'a',value:2},{id:'missing',value:null},{id:'b',value:10},{id:'c',value:2},{id:'zero',value:0}]};
 assert.deepEqual(selectTableRows(table,{sortKey:'value'}).map(row=>row.id),['zero','a','c','b','missing']);
 assert.deepEqual(selectTableRows(table,{sortKey:'value',direction:'desc'}).map(row=>row.id),['b','a','c','zero','missing']);
 assert.deepEqual(table.rows.map(row=>row.id),['a','missing','b','c','zero']);
});

test('loaded records and omitted fields stay explicit rather than appearing exhaustive',()=>{
 const table={rows:[{id:1},{id:2}],coverage:{total_rows:120,shown_rows:2,omitted_rows:118,total_columns:20,shown_columns:6,omitted_columns:14}};
 assert.deepEqual(tableCoverageText(table),['2 of 120 records loaded','118 records omitted from this preview','14 fields omitted from this preview']);
 assert.deepEqual(tableCoverageText({rows:[],coverage:{}}),[],'unknown totals are never manufactured');
});

test('documents, action metadata, statuses and timeline records get non-graph default views',()=>{
 const document=dataViewModel({kind:'records',document:{title:'Quarterly note',text:'The retained document body.',page_count:2},fields:[{id:'pages',label:'Pages',value:2}]});
 assert.equal(document.mode,'document');assert.equal(document.document.text,'The retained document body.');assert.deepEqual(document.graphs,[]);
 const status=dataViewModel({status:{label:'Collector',state:'catching_up',detail:'Waiting for observations'},fields:[{label:'Pending',value:0},{label:'Connected',value:false}]});
 assert.equal(status.mode,'status');assert.deepEqual(status.fields.map(field=>field.value),[0,false]);
 const action=dataViewModel({action:{title:'Create a watch',required_fields:['asset'],provided_inputs:{threshold:0}}});
 assert.equal(action.mode,'action');assert.equal(action.action.provided_inputs.threshold,0);
 const timeline=dataViewModel({timeline:[{time:0,title:'First observation',state:'recorded'}],tables:[{columns:[{key:'time'}],rows:[{time:0}]}]});
 assert.equal(timeline.mode,'timeline');assert.equal(timeline.timeline[0].time,0);
});

test('document links and explicitly typed source dates remain usable without changing calendar dates',()=>{
 assert.equal(safeDocumentLink('https://example.com/report.pdf'),'https://example.com/report.pdf');
 assert.equal(safeDocumentLink('/reports/retained.pdf'),'/reports/retained.pdf');
 assert.equal(safeDocumentLink('//another-host.example/report.pdf'),null);
 assert.equal(safeDocumentLink('not a link'),null);
 assert.equal(formatSourceTime('2026-11-19',true),'Nov 19, 2026');
 assert.match(formatSourceTime(0),/1970/);assert.equal(formatSourceTime(null),null);
});

test('root status facts are shown once without discarding nested or tabular status records',()=>{
 const model=structuredDataModel({status:{label:'Active',state:'active'},fields:[{id:'status',label:'Status',value:'active'},{id:'state',label:'State',value:'active'},{id:'child.status',label:'Child status',value:'active'},{id:'count',label:'Samples',value:0}],tables:[{columns:[{key:'status'}],rows:[{status:'active'}]}]});
 assert.deepEqual(model.fields.map(field=>field.id),['child.status','count']);assert.equal(model.tables[0].rows[0].status,'active');
});

test('document and generic record omission coverage remains visible instead of implying completeness',()=>{
 const model=dataViewModel({document:{title:'Retained report',excerpt:'An excerpt.',coverage:{total_chars:10000,shown_chars:1200,total_sections:12,shown_sections:8}},coverage:{datasets_omitted:2,fields_omitted:3,depth_limited:true}});
 assert.equal(model.partial,true);assert.equal(model.document.coverage.total_chars,10000);
 assert.deepEqual(model.notes,['2 record sets omitted from this preview.','3 fields omitted from this preview.','Additional nested records are not included in this preview.']);
});
