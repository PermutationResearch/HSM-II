import {test} from 'node:test';
import assert from 'node:assert/strict';
import {ironflowSeries} from '../research/ironflow-series.mjs';
import {presentationHints} from '../../research/core/presentation-hints.mjs';
import {validateVisual} from '../../research/core/json-runtime/visual-catalog.mjs';

test('contract series breaks at missing minutes and unavailable facts',()=>{
 const row=(at,value,available_at=at)=>({entity:'#10',at,facts:{taker_flow_imbalance:{value,available_at,source:'fixture'}}});
 const dataset={features:[{id:'taker_flow_imbalance',unit:'dimensionless'}],provenance:{coin:'#10',source_schema:'ironflow-hyperliquid-outcomes/fills',sha256:'a'.repeat(64)},source_coverage:{coin:'#10',market_id:1},rows:[row(60,.2),row(120,.3),row(180,null),row(240,.4),row(360,.5),row(420,.6),row(480,.7,481)],note:'Publication times are not verified.'};
 const result=ironflowSeries(dataset,{feature:'taker_flow_imbalance',evaluated_at:500,limit:5});
 assert.deepEqual(result.segments.map(s=>s.rows.map(row=>row.at)),[[60,120],[240],[360,420]]);assert.equal(result.coin,'#10');assert.equal(result.unit,'dimensionless');assert.match(result.note,/not verified/);
 const hints=presentationHints('research_ironflow_series',result);assert.equal(hints.available.filter(item=>item.kind==='time_series').length,2);assert.ok(hints.available.every(item=>validateVisual(item.visual)));
 const overview=hints.available.find(item=>item.kind==='scatter')?.visual;assert.ok(overview,'a gap-safe overview includes isolated observations');assert.deepEqual(overview.rows.map(r=>r.x),[0,1,3,5,6]);assert.deepEqual(overview.rows.map(r=>r.y),[.2,.3,.4,.5,.6]);assert.match(overview.summary,/minutes elapsed/i);assert.equal(overview.trend,false);
 assert.match(overview.source,/shard SHA-256/i);const combinedHints=presentationHints('research_ironflow_series',{...result,source:{...result.source,sha256_scope:'ordered-shard-manifest/v1'}});assert.match(combinedHints.available[0].visual.source,/manifest SHA-256/i);
 assert.throws(()=>ironflowSeries(dataset,{feature:'unknown',evaluated_at:500}),/feature/i);
});

test('gap-safe overview clearly bounds the latest 100 observations',()=>{
 const rows=Array.from({length:120},(_,i)=>({at:60*(i+1),value:i/120}));
 const hints=presentationHints('research_ironflow_series',{kind:'ironflow_series',coin:'#10',feature:'flow',unit:'ratio',note:'Publication is not verified.',source:{sha256:'a'.repeat(64)},segments:[{rows}],truncated:true});
 const chart=hints.available.find(item=>item.kind==='scatter').visual;
 assert.equal(chart.rows.length,100);assert.equal(chart.rows[0].label,new Date(rows[20].at*1000).toISOString());assert.equal(chart.rows.at(-1).y,rows.at(-1).value);assert.match(chart.summary,/100 of 120/);assert.ok(validateVisual(chart));
});

test('HIP-4 flow composition keeps measured buy and sell minutes aligned and gap-separated',()=>{
 const fact=(value,at)=>({value,available_at:at,source:'fixture'}),row=(at,buy,sell)=>({entity:'#10',at,facts:{taker_buy_notional_usd:fact(buy,at),taker_sell_notional_usd:fact(sell,at)}});
 const dataset={features:[{id:'taker_buy_notional_usd',unit:'USDC per minute'},{id:'taker_sell_notional_usd',unit:'USDC per minute'}],provenance:{coin:'#10',source_schema:'ironflow-hyperliquid-outcomes/fills',sha256:'a'.repeat(64)},source_coverage:{coin:'#10'},rows:[row(60,3,4),row(120,0,5),row(180,2,null),row(240,1,1),row(300,2,3),row(360,4,2),row(360,5,3),row(420,1,0)],note:'Historical publication is not verified.'};
 const result=ironflowSeries(dataset,{feature:'taker_flow_composition',evaluated_at:500});assert.deepEqual(result.segments.map(s=>s.rows.map(r=>r.at)),[[60,120],[240,300],[420]]);assert.deepEqual(result.segments[0].rows[1],{at:120,buy:0,sell:5});
 const hints=presentationHints('research_ironflow_series',result),charts=hints.available.filter(item=>item.kind==='stacked_area');assert.equal(charts.length,2);assert.ok(charts.every(item=>validateVisual(item.visual)));assert.match(charts[0].visual.assumptions,/not.*strategy fills/i);assert.equal(charts[0].visual.rows[1].value,4);
 assert.throws(()=>ironflowSeries({...dataset,features:dataset.features.slice(0,1)},{feature:'taker_flow_composition',evaluated_at:500}),/features/i);
});

test('flow composition names original segments and discloses chart limits',()=>{
 const segments=Array.from({length:9},(_,i)=>({rows:i===1?[{at:1000+i*180,buy:1,sell:2}]:[{at:1000+i*180,buy:1,sell:2},{at:1060+i*180,buy:2,sell:3}]}));
 const payload={kind:'ironflow_flow_composition',coin:'#10',unit:'USDC per minute',note:'Observed taker notional, not hypothetical strategy fills.',source:{sha256:'a'.repeat(64)},segments,truncated:false};
 const hints=presentationHints('research_ironflow_series',payload),charts=hints.available.filter(item=>item.kind==='stacked_area'),grid=hints.available.find(item=>item.kind==='data_grid').visual;
 assert.equal(charts.length,6);assert.equal(charts[0].visual.title,'Taker flow · segment 4');assert.equal(charts.at(-1).visual.title,'Taker flow · segment 9');assert.match(charts[0].visual.summary,/6 of 8/);assert.equal(grid.grid.records.length,17);assert.equal(grid.grid.records[2].segment,2);assert.ok(validateVisual(grid));
});

test('large flow evidence keeps the model visual handle while omitting detailed rows',async()=>{
 const {runAgentTurn}=await import('../../research/core/local-research-agent.mjs');
 const rows=Array.from({length:500},(_,i)=>({at:1000+i*60,buy:i+1,sell:2})),payload={kind:'ironflow_flow_composition',coin:'#10',unit:'USDC per minute',note:'Recorded taker notional, not hypothetical strategy fills.',source:{sha256:'a'.repeat(64)},segments:[{rows}],returned:500,total:500,truncated:false};let calls=0;const events=[];
 await runAgentTurn({question:'Chart the recorded flow',tools:[{name:'research_ironflow_series',description:'fixture',inputSchema:{type:'object',properties:{}},handler:()=>payload}],emit:event=>events.push(event),modelCall:async({messages})=>{if(calls++===0)return {tool_calls:[{function:{name:'research_ironflow_series',arguments:{}}}]};if(calls===2){const evidence=JSON.parse(messages.at(-1).content);assert.ok(evidence.presentation_hints.evidence_id,'visual selection remains accessible');assert.ok(evidence.model_context_truncated);assert.ok(!JSON.stringify(evidence).includes('"buy":500'));return {tool_calls:[{function:{name:'present_evidence_visual',arguments:{evidence_id:evidence.presentation_hints.evidence_id,visual_index:0}}}]}}return {content:'Recorded flow.'}}});
 assert.ok(events.some(event=>event.type==='ui_spec'&&!event.partial&&JSON.stringify(event.spec).includes('stacked_area')));
});

test('Ironflow history paginates backward without mixing changed datasets',()=>{
 const fact=(value,at)=>({value,available_at:at,source:'fixture'}),row=(at)=>({entity:'#10',at,facts:{taker_buy_notional_usd:fact(at,at),taker_sell_notional_usd:fact(2,at)}}),dataset={features:[{id:'taker_buy_notional_usd',unit:'USDC per minute'},{id:'taker_sell_notional_usd',unit:'USDC per minute'}],provenance:{coin:'#10'},source_coverage:{coin:'#10'},rows:[60,120,240,300,360].map(row)};
 const first=ironflowSeries(dataset,{feature:'taker_flow_composition',evaluated_at:500,limit:2});assert.deepEqual(first.segments[0].rows.map(r=>r.at),[300,360]);assert.equal(first.next_before_at,300);assert.match(first.dataset_sha256,/^[a-f0-9]{64}$/);
 const older=ironflowSeries(dataset,{feature:'taker_flow_composition',evaluated_at:500,limit:2,before_at:first.next_before_at,expected_dataset_sha256:first.dataset_sha256});assert.deepEqual(older.segments.map(s=>s.rows.map(r=>r.at)),[[120],[240]]);assert.equal(older.next_before_at,120);
 const last=ironflowSeries(dataset,{feature:'taker_flow_composition',evaluated_at:500,limit:2,before_at:older.next_before_at,expected_dataset_sha256:first.dataset_sha256});assert.equal(last.next_before_at,null);assert.equal(last.segments[0].rows[0].at,60);
 assert.throws(()=>ironflowSeries({...dataset,rows:dataset.rows.slice(1)},{feature:'taker_flow_composition',evaluated_at:500,before_at:300,expected_dataset_sha256:first.dataset_sha256}),/dataset.*changed/i);assert.throws(()=>ironflowSeries(dataset,{feature:'taker_flow_composition',evaluated_at:500,before_at:501}),/cursor/i);
});

test('HIP-4 trade candles exclude missing or ambiguous OHLC and keep gaps',()=>{
 const fact=(value,at)=>({value,available_at:at,source:'fixture'}),row=(at,open,high,low,close)=>({entity:'#10',at,facts:{open_trade_price:fact(open,at),high_trade_price:fact(high,at),low_trade_price:fact(low,at),last_trade_price:fact(close,at)}}),ids=['open_trade_price','high_trade_price','low_trade_price','last_trade_price'];
 const dataset={features:ids.map(id=>({id,unit:'USDC per contract'})),provenance:{coin:'#10',sha256:'a'.repeat(64)},source_coverage:{coin:'#10'},rows:[row(60,.2,.4,.2,.4),row(120,.4,.5,.3,.3),row(180,null,.5,.2,.3),row(240,.3,.5,.2,.4),row(300,.4,.6,.4,.6)],note:'Publication not verified.'};
 const result=ironflowSeries(dataset,{feature:'trade_candles',evaluated_at:400});assert.deepEqual(result.segments.map(s=>s.rows.map(r=>r.at)),[[60,120],[240,300]]);assert.deepEqual(result.segments[0].rows[0],{at:60,open:.2,high:.4,low:.2,close:.4});
 const hints=presentationHints('research_ironflow_series',result),charts=hints.available.filter(x=>x.kind==='candlestick');assert.equal(charts.length,3);assert.ok(charts.every(x=>validateVisual(x.visual)));const overview=charts[0].visual;assert.deepEqual(overview.rows.map(row=>row.at),[60,120,240,300]);assert.match(overview.summary,/4.*candles/i);assert.match(overview.assumptions,/not strategy fills/i);assert.equal(validateVisual({...overview,rows:[...overview.rows].reverse()}),null,'timestamped candles must be chronological');assert.throws(()=>ironflowSeries({...dataset,features:dataset.features.slice(1)},{feature:'trade_candles',evaluated_at:400}),/OHLC/i);
});
