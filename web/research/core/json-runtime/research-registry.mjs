import {WORKBENCH_TOOLS} from './workbench-tools.mjs';
import {seriesStudy,compareEquity,poolYieldProjection,optionInterestPayout,forecastMove} from './series-study.mjs';
import React, {useEffect, useRef} from 'react';
import {createRoot} from 'react-dom/client';
import {defineCatalog} from '@json-render/core';
import {schema} from '@json-render/react/schema';
import {defineRegistry,Renderer,JSONUIProvider} from '@json-render/react';
import {shadcnComponentDefinitions} from '@json-render/shadcn/catalog';
import {shadcnComponents} from '@json-render/shadcn';
import {JsonRenderDevtools,useJsonRenderDevtools} from '@json-render/devtools-react';
import {z} from 'zod';
import {ResearchVisual} from './research-visual.mjs';
import {VisualCardWithTools} from './research-visual-tools.mjs';
import {TextMorph} from 'torph';
import {Reveal} from 'skullet';
import skulletStyles from 'skullet/styles.css';
import {SOURCE_LOGOS,SOURCE_ALIASES} from './source-logos.mjs';
import {shapeOf,shapeRecords,shapeGaps,shapeColumns,seconds,pairedTimeSeries,suggestMeasure} from './shape-visual.mjs';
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
// The chat's comparison card owns every view (rules, evidence graph, lineage, windows, outcomes, and equity and
// drawdown when a settled portfolio exists), so the registry only mounts it.
function Comparison({props}){
 const panel=useRef(null);
 useEffect(()=>{if(!panel.current)return;const target=panel.current;target.replaceChildren(window.renderLegacyResearchComparison({id:props.id,created_at:props.created_at,question:props.question,product:props.product,request:props.request,snapshot:props.snapshot,result:{schema:props.result_schema,check:props.check,note:props.note,alternatives:props.alternatives,portfolio:props.portfolio}}));return()=>target.replaceChildren()},[props]);
 return h('div',{className:'jr-comparison',ref:panel});
}
export const {registry}=defineRegistry(catalog,{components:{ResearchComparison:Comparison,ResearchLayout:({children})=>h('section',{className:'research-composition'},children),ResearchSuggestions:({props})=>h('div',{className:'research-followups'},...props.items.map((item,i)=>h(shadcnComponents.Button,{key:i,props:{label:item,variant:'outline',disabled:false},emit:()=>window.dispatchEvent(new CustomEvent('research-followup',{detail:item}))}))),ResearchFinding:({props})=>h('p',{className:'research-finding'},props.text),ResearchMetrics:({props})=>h('dl',{className:'research-metrics'},...props.items.map((m,i)=>h('div',{key:i},h('dt',null,m.label),h('dd',null,m.value),m.detail?h('small',null,m.detail):null))),VisualCard:VisualCardWithTools,Button:shadcnComponents.Button}});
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
 reactRoot.render(h(JSONUIProvider,{initialState:{research:{view:'comparison'},...(snapshot.state||{})}},h(Renderer,{spec,registry,loading:!!options.partial}),debug?h(React.Fragment,null,h(JsonRenderDevtools,{spec,catalog,messages,reserveSpace:false}),h(ProviderEvents,{events:options.providerEvents})):null));return true;
};
// Motion for the chat (2026-11-08): torph morphs status text in place, skullet draws a skeleton measured from
// sample markup and reveals the real card over it. Both respect prefers-reduced-motion. The chat reads them lazily.
if(typeof document!=='undefined'&&!document.getElementById('skullet-styles')){const style=document.createElement('style');style.id='skullet-styles';style.textContent=skulletStyles;document.head.append(style)}
if(typeof window!=='undefined')window.researchMotion={TextMorph,Reveal};
if(typeof window!=='undefined')window.researchLogos={logos:SOURCE_LOGOS,aliases:SOURCE_ALIASES};
// One shape module for both sides (2026-11-10): the chat draws a result with no card of its own from these.
if(typeof window!=='undefined')window.researchShape={shapeOf,shapeRecords,shapeGaps,shapeColumns,seconds,pairedTimeSeries,suggestMeasure,seriesStudy,compareEquity,poolYieldProjection,optionInterestPayout,forecastMove};

if(typeof window!=='undefined')window.researchWorkbenchTools=WORKBENCH_TOOLS;
