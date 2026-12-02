import {dataViewModel} from './composer-data-model.mjs';
import {projectRecords} from './research-records.mjs';

const metadata=/^(type|identifier|source|kind|name|title|question|asset|symbol|coin|venue|event|outcome|price_unit|currency|unit|observed_at|created_at|updated_at|.*_id|.*_at|.*_url|url|status|state)$/i;
const readable=value=>value!==null&&value!==undefined&&['number','string','boolean'].includes(typeof value)&&!(typeof value==='number'&&!Number.isFinite(value));
const shorten=(value,size=220)=>String(value||'').length>size?`${String(value).slice(0,size-1).trimEnd()}…`:String(value||'');
const businessTopics=[
 ['pricing',/\bpricing\b/i,/\bpricing\b|\bsubscription prices?\b/i],
 ['guidance',/\b(guidance|outlook)\b/i,/\b(guidance|outlook)\b/i],
 ['margins',/\bmargins?\b/i,/\bmargins?\b|\bprofitability\b/i],
 ['revenue',/\brevenue\b/i,/\brevenue\b|\bsales\b/i],
 ['earnings',/\b(earnings|ebitda|eps)\b/i,/\b(earnings|ebitda|eps|net income)\b/i],
 ['consensus',/\b(consensus|estimates?)\b/i,/\b(consensus|estimates?)\b/i],
];
const fieldText=field=>`${field.label} ${typeof field.value==='string'?field.value:''}`;
const graphText=graph=>`${graph.title} ${graph.series.map(item=>item.label).join(' ')} ${graph.summary.map(item=>item.label).join(' ')}`;
const tableText=table=>`${table.title} ${table.columns.map(column=>column.label).join(' ')} ${table.rows.flatMap(row=>Object.values(row).filter(value=>typeof value==='string')).join(' ')}`;
const meaningful=field=>readable(field.value)&&!metadata.test(field.id?.split('.').at(-1)||field.label)&&!metadata.test(field.label)&&!['timestamp','date'].includes(field.type);

// Select a small view of retained evidence; the expanded view keeps every row.
export function referencePreviewModel(card,{question='',topics=[]}={}){
 if(!card?.snapshot&&!card?.visual)return null;
 const snapshot=card.snapshot||{},visual=card.visual||projectRecords(snapshot,{title:card.title||'Research context'}),model=dataViewModel(visual);
 const watch=snapshot.kind==='watch_status'&&snapshot.watch&&typeof snapshot.watch==='object'?snapshot.watch:null;
 const status=model.status||(typeof watch?.status==='string'?{state:watch.status,label:'Watch status',detail:''}:null);
 const query=`${question} ${topics.filter(value=>typeof value==='string').join(' ')}`;
 const requested=businessTopics.filter(([,request])=>request.test(query));
 const matches=text=>requested.some(([, ,pattern])=>pattern.test(text));
 const narrative=[snapshot.summary,snapshot.description,snapshot.note].find(value=>typeof value==='string'&&value.trim())||'';
 const documentText=model.document?`${model.document.title} ${model.document.excerpt} ${model.document.text} ${model.document.sections.map(section=>`${section.title} ${section.text}`).join(' ')}`:'';
 const matchingGraphs=model.graphs.filter(graph=>matches(graphText(graph))),matchingTables=model.tables.filter(table=>matches(tableText(table)));
 const fields=model.fields.filter(meaningful),matchingFields=fields.filter(field=>matches(fieldText(field)));
 const available=!requested.length||Boolean(matchingGraphs.length||matchingTables.length||matchingFields.length||matches(documentText)||matches(narrative));
 let graph=requested.length?matchingGraphs[0]:model.graphs[0];
 if(!requested.length&&model.graphs.length>1){
  const words=query.toLowerCase().match(/[a-z]{4,}/g)||[];
  graph=[...model.graphs].sort((a,b)=>words.filter(word=>graphText(b).toLowerCase().includes(word)).length-words.filter(word=>graphText(a).toLowerCase().includes(word)).length)[0];
 }
 const document=model.document&&(!requested.length||matches(documentText))?model.document:null;
 const selectedTable=(requested.length?matchingTables:model.tables).find(item=>item.rows.length);
 const matchedRows=requested.length&&selectedTable&&!matches(`${selectedTable.title} ${selectedTable.columns.map(column=>column.label).join(' ')}`)
  ?selectedTable.rows.filter(row=>matches(Object.values(row).filter(value=>typeof value==='string').join(' '))):null;
 const table=matchedRows?.length?{...selectedTable,rows:matchedRows}:selectedTable;
 const timeline=!requested.length?model.timeline.slice(-3):model.timeline.filter(event=>matches(`${event.title} ${event.detail}`)).slice(-3);
 const mode=!available?'unavailable':document?'document':graph?graph.mode==='comparison'?'comparison':'chart':timeline.length?'timeline':table?'table':requested.length?'record':model.action?'action':status?'status':'record';
 let metrics=graph?.summary||(!requested.length?model.summary:[]);
 if(!metrics.length)metrics=(requested.length?matchingFields:fields).filter(field=>typeof field.value==='number');
 metrics=available?metrics.filter(meaningful).slice(0,3):[];
 const facts=(requested.length?matchingFields:fields).filter(field=>typeof field.value!=='number'&&!metrics.some(metric=>metric.id===field.id)).slice(0,3);
 const narrativeShown=!requested.length||matches(narrative)?shorten(narrative):'';
 const market=snapshot.kind==='market_reference';
 const price=typeof snapshot.price==='number'&&Number.isFinite(snapshot.price)?snapshot.price:null;
 if(market&&price!==null&&available&&!requested.length)metrics=[{id:'contract-price',label:`${snapshot.outcome||'Contract'} · share price`,value:price*100,unit:'¢'},...metrics.filter(metric=>metric.id!=='price')].slice(0,3);
 return {model,visual,mode,graph,table,document,timeline,metrics,facts,status,entity:typeof watch?.name==='string'?watch.name:'',narrative:narrativeShown,
  excerpt:document?shorten(document.excerpt||document.text||document.sections.find(section=>section.text)?.text,280):'',
  unavailable:`No ${requested.map(([name])=>name).join(' or ')} context is retained for this reference yet.`,
  hasObservations:Boolean(graph||table||timeline.length||document||model.action||status||fields.length||metrics.length||narrativeShown),
  source:[visual.source,snapshot.source,snapshot.venue,card.source].find(value=>typeof value==='string'&&value)||'',observedAt:visual.observed_at||snapshot.observed_at||card.observed_at,
 };
}
