import React, {useEffect, useRef} from 'react';
import {createRoot} from 'react-dom/client';
import {defineCatalog} from '@json-render/core';
import {schema} from '@json-render/react/schema';
import {defineRegistry,Renderer,JSONUIProvider,useStateBinding} from '@json-render/react';
import {shadcnComponentDefinitions} from '@json-render/shadcn/catalog';
import {shadcnComponents} from '@json-render/shadcn';
import {JsonRenderDevtools,useJsonRenderDevtools} from '@json-render/devtools-react';
import {z} from 'zod';
import {ResearchVisual} from './research-visual.mjs';
import {TextMorph} from 'torph';
import {Reveal} from 'skullet';
import skulletStyles from 'skullet/styles.css';
import {SOURCE_LOGOS,SOURCE_ALIASES} from './source-logos.mjs';
const h=React.createElement;
export const catalog=defineCatalog(schema,{components:{
 ResearchComparison:{props:z.object({question:z.string(),product:z.string(),id:z.string().optional(),created_at:z.number().optional(),request:z.record(z.string(),z.unknown()),check:z.record(z.string(),z.unknown()),note:z.string(),result_schema:z.string().optional(),portfolio:z.unknown().optional(),snapshot:z.unknown().optional(),alternatives:z.array(z.unknown())}),description:'Saved comparison with recorded rules, evidence and assumptions'},
 ResearchLayout:{props:z.object({}),slots:['default'],description:'Group a finding, metrics and visual in the conversation'},
 ResearchFinding:{props:z.object({text:z.string().max(600)}),description:'A concise research finding'},
 ResearchSuggestions:{props:z.object({items:z.array(z.string().max(200))}),description:'Suggested follow-up questions'},
 ResearchMetrics:{props:z.object({items:z.array(z.object({label:z.string(),value:z.string(),detail:z.string().optional()}))}),description:'Source-backed metrics with units'},
 VisualCard:{props:z.object({kind:z.string(),title:z.string(),source:z.string(),unit:z.string().optional(),rows:z.array(z.unknown()),partial:z.boolean().optional()}).passthrough(),description:'A source-attributed financial chart or interactive research visual'},
 Button:shadcnComponentDefinitions.Button,
},actions:{}});
function PortfolioPlot({portfolio,view}){
 const series=portfolio?.schema==='trenches-settled-portfolio/v1'?portfolio.alternatives.filter(a=>a.trades>0):[];
 if(!series.length)return h('p',{className:'jr-receipt'},'No eligible settled portfolio trades are available for this comparison.');
 const points=series.flatMap(s=>s.points),key=view==='equity'?'equity':'drawdown_pct',values=points.map(p=>p[key]),times=points.map(p=>p.at),min=Math.min(...values),max=Math.max(...values),lo=Math.min(...times),hi=Math.max(...times),span=max-min||1,duration=hi-lo||1;
 const color=['#ad93df','#64bdad','#e5ad7b','#e2889e'];
 return h('section',{className:'jr-receipt'},h('p',null,view==='equity'?'Portfolio equity when outcomes are available (USD)':'Drawdown when outcomes are available (%)'),h('svg',{viewBox:'0 0 640 200',width:'100%',role:'img','aria-label':view==='equity'?'Settled equity comparison':'Settled drawdown comparison'},...series.map((s,i)=>h('polyline',{key:i,fill:'none',stroke:color[i],strokeWidth:2,points:s.points.map(p=>`${45+(p.at-lo)*565/duration},${160-(p[key]-min)*130/span}`).join(' ')})),h('text',{x:3,y:30,fill:'currentColor',fontSize:11},max.toFixed(2)),h('text',{x:3,y:165,fill:'currentColor',fontSize:11},min.toFixed(2))),h('p',null,...series.map((s,i)=>h('span',{key:i,style:{color:color[i],marginRight:16}},`${s.name}: ${s.trades} settled`))),h('table',{className:'catalog-table'},h('thead',null,h('tr',null,...['Rule','Trades','Skipped','Net P&L','Return','Max drawdown'].map(label=>h('th',{key:label},label)))),h('tbody',null,...portfolio.alternatives.map((item,i)=>{const v=item.summary,fmt=(n,suffix='')=>Number.isFinite(n)?`${n.toLocaleString(undefined,{maximumFractionDigits:2})}${suffix}`:'—';return h('tr',{key:i},...[item.name,item.trades,item.skipped,v?fmt(v.net_pnl_usd,' USD'):'—',v?fmt(v.return_pct,'%'):'—',v?fmt(v.max_drawdown_pct,'%'):'—'].map((cell,j)=>h('td',{key:j},String(cell))))}))),h('p',null,portfolio.note));
}
function ComparisonReceipt({check={},snapshot,note}){
 const {provenance={},coverage={},source_coverage:source={}}=check;
 const counts=Number.isFinite(coverage.input)&&Number.isFinite(coverage.outcome_eligible)?`${coverage.outcome_eligible} outcome-eligible of ${coverage.input} source observations.`:'Observation coverage unavailable.';
 const ambiguity=Number.isFinite(source.ambiguous_closes)?`${source.ambiguous_closes} minute closes have ambiguous ordering and are excluded as price inputs.`:null;
 const history=Array.isArray(source.markets)?`Recorded contracts: ${source.markets.join(', ')||'none'} · ${source.connections??'—'} connections · ${source.sampled_observations??'—'} sampled observations · ${source.adjacent_pairs??'—'} adjacent pairs. Files processed: ${source.files_processed??'—'} of ${source.files_available??'—'}.${source.truncated?' History is truncated.':''}`:null;
 const timestamp=value=>Number.isFinite(value)&&Math.abs(value)<=8640000000000?new Date(value*1000).toISOString():'unavailable';
 const single=source.market?`Recorded contract: ${source.market.coin} · target ${Number.isFinite(source.market.target)?source.market.target:'unavailable'} · expiry ${timestamp(source.market.expiry)} · connection started ${timestamp(source.connection_started_at)} · status at capture: ${source.connection_status||'unavailable'} · ${source.sampled_observations??'—'} sampled observations · ${source.adjacent_pairs??'—'} adjacent pairs · ${source.malformed_lines??'—'} malformed lines.`:null;
 const retention=source.retention?.truncated?`${source.retention.omitted_observations} earlier sampled observations omitted; showing the latest ${source.retention.retained_observations}.`:null;
 const manifest=provenance.sha256_scope==='ordered-shard-manifest/v1', shards=manifest&&Array.isArray(provenance.shards)?provenance.shards:[];
 return h('section',{className:'jr-receipt'},h('h3',null,'Source and assumptions'),h('p',null,provenance.sha256?`${manifest?'Shard manifest SHA-256':'Source digest'}: ${provenance.sha256}`:'Source snapshot digest unavailable.'),shards.length?h('details',null,h('summary',null,`${shards.length} source shards`),h('ul',null,...shards.map((shard,i)=>h('li',{key:i},`SHA-256 ${shard.sha256||'unavailable'} · ${timestamp(shard.first_at)} – ${timestamp(shard.last_at)}`)))):null,provenance.attribution?h('p',null,provenance.attribution):null,provenance.historical_availability?h('p',null,provenance.historical_availability):null,h('p',null,counts),ambiguity?h('p',null,ambiguity):null,history?h('p',null,history):null,single?h('p',null,single):null,retention?h('p',null,retention):null,h('p',null,snapshot?`Normalized observations saved for replay · SHA-256 ${snapshot.sha256}`:'No replayable observation snapshot was saved.'),h('p',null,check.costs?.description||'Cost assumptions unavailable.'),h('p',null,note||'No further notes recorded.'));
}
function Comparison({props}){
 const [view,setView]=useStateBinding('/research/view');const panel=useRef(null);
 useEffect(()=>{if(view!=='comparison'||!panel.current)return;const target=panel.current;target.replaceChildren(window.renderLegacyResearchComparison({id:props.id,created_at:props.created_at,question:props.question,product:props.product,request:props.request,snapshot:props.snapshot,result:{schema:props.result_schema,check:props.check,note:props.note,alternatives:props.alternatives}}));return()=>target.replaceChildren()},[props,view]);
 const button=(label,value)=>h(shadcnComponents.Button,{key:value,props:{label,variant:view===value?'secondary':'default',disabled:false},emit:()=>setView(value)});
 return h('div',{className:'jr-comparison'},h('div',{className:'jr-controls','aria-label':'Comparison view'},button('Comparison','comparison'),button('Outcomes','outcomes'),button('Equity curve','equity'),button('Drawdown','drawdown'),button('Source and assumptions','receipt'),props.id?h('a',{href:`comparison/${encodeURIComponent(props.id)}/pdf`,download:'research-comparison.pdf',className:'comparison-pdf'},'Export PDF'):null),view==='outcomes'?h('div',{key:'outcomes',className:'jr-receipt'},h('p',null,'Holdout outcomes for the same saved test window.'),h('p',null,`Outcome unit: ${props.check?.outcome?.unit||props.alternatives[0]?.score?.outcome?.unit||'unavailable'}`),h('table',{className:'catalog-table'},h('thead',null,h('tr',null,...['Rule','Samples','Mean','Median','Positive'].map(x=>h('th',{key:x},x)))),h('tbody',null,...props.alternatives.map((a,i)=>{const v=a.score?.holdout||{};return h('tr',{key:i},...[a.name,Number.isFinite(v.samples)?v.samples:'—',Number.isFinite(v.mean)?v.mean:'—',Number.isFinite(v.median)?v.median:'—',Number.isFinite(v.positive_rate)?`${(v.positive_rate*100).toFixed(1)}%`:'—'].map((x,j)=>h('td',{key:j},String(x))))}))),h('p',null,props.note)):view==='equity'||view==='drawdown'?(props.portfolio?h(PortfolioPlot,{portfolio:props.portfolio,view}):h('p',{className:'jr-receipt'},view==='equity'?'Equity curve unavailable: this saved comparison contains independent modeled outcomes, not a portfolio equity series.':'Drawdown unavailable: no portfolio equity series is recorded for this comparison.')):view==='receipt'?h(ComparisonReceipt,{check:props.check,snapshot:props.snapshot,note:props.note}):h('div',{key:'comparison',ref:panel}));
}
export const {registry}=defineRegistry(catalog,{components:{ResearchComparison:Comparison,ResearchLayout:({children})=>h('section',{className:'research-composition'},children),ResearchSuggestions:({props})=>h('div',{className:'research-followups'},...props.items.map((item,i)=>h(shadcnComponents.Button,{key:i,props:{label:item,variant:'outline',disabled:false},emit:()=>window.dispatchEvent(new CustomEvent('research-followup',{detail:item}))}))),ResearchFinding:({props})=>h('p',{className:'research-finding'},props.text),ResearchMetrics:({props})=>h('dl',{className:'research-metrics'},...props.items.map((m,i)=>h('div',{key:i},h('dt',null,m.label),h('dd',null,m.value),m.detail?h('small',null,m.detail):null))),VisualCard:ResearchVisual,Button:shadcnComponents.Button}});
function ProviderEvents({events}){const seen=useRef(new WeakSet());useEffect(()=>{const handle=useJsonRenderDevtools();if(!handle)return;for(const event of events||[]){if(!seen.current.has(event)){seen.current.add(event);handle.recordEvent({kind:'stream-text',at:event.at,text:event.text})}}},[events]);return null}
const roots=new WeakMap();
window.renderResearchRegistry=(target,snapshot,options={})=>{
 const root=snapshot?.elements?.[snapshot.root];if(!root||!Array.isArray(root.children))return false;
 let spec;
 if(root.type==='ResearchComparison'){
  const alternatives=root.children.map(id=>snapshot.elements[id]).filter(x=>x?.type==='ResearchRule').map(x=>x.props);if(!alternatives.length)return false;
  spec={root:'research',elements:{research:{type:'ResearchComparison',props:{...root.props,alternatives},children:[]}}};
 }else if(root.type==='VisualCard'){
  const rows=root.children.map(id=>snapshot.elements[id]).filter(x=>x?.type==='VisualRow').map(x=>x.props);
  const {summary,metrics,suggestions,...chart}=root.props;const elements={research:{type:'VisualCard',props:{...chart,rows,partial:!!options.partial},children:[]}};const children=[];if(summary){elements.finding={type:'ResearchFinding',props:{text:summary},children:[]};children.push('finding')}if(metrics?.length){elements.metrics={type:'ResearchMetrics',props:{items:metrics},children:[]};children.push('metrics')}children.push('research');if(suggestions?.length){elements.suggestions={type:'ResearchSuggestions',props:{items:suggestions},children:[]};children.push('suggestions')}elements.layout={type:'ResearchLayout',props:{},children};spec={root:'layout',elements};
 }else return false;
 let reactRoot=roots.get(target);if(!reactRoot){reactRoot=createRoot(target);roots.set(target,reactRoot)}
 let debug=false;try{debug=localStorage.getItem('research-json-devtools')==='on'}catch{}
 const messages=options.parts?[{id:'research-stream',role:'assistant',parts:options.parts}]:undefined;
 reactRoot.render(h(JSONUIProvider,{initialState:{research:{view:'comparison'}}},h(Renderer,{spec,registry,loading:!!options.partial}),debug?h(React.Fragment,null,h(JsonRenderDevtools,{spec,catalog,messages,reserveSpace:false}),h(ProviderEvents,{events:options.providerEvents})):null));return true;
};
// Motion for the chat (2026-11-08): torph morphs status text in place, skullet draws a skeleton measured from
// sample markup and reveals the real card over it. Both respect prefers-reduced-motion. The chat reads them lazily.
if(typeof document!=='undefined'&&!document.getElementById('skullet-styles')){const style=document.createElement('style');style.id='skullet-styles';style.textContent=skulletStyles;document.head.append(style)}
if(typeof window!=='undefined')window.researchMotion={TextMorph,Reveal};
if(typeof window!=='undefined')window.researchLogos={logos:SOURCE_LOGOS,aliases:SOURCE_ALIASES};
