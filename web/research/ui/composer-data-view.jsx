import React,{useId,useState} from 'react';
import {ResearchChart} from './research-chart.jsx';
import {categoryDomain,dataViewModel,formatVisualValue} from './composer-data-model.mjs';
import {ActionView,DocumentView,RecordFields,RecordTable,StatusView,TimelineView} from './composer-structured-views.jsx';

function Summary({metrics}){
 if(!metrics.length)return null;
 return <dl className="research-data-summary">{metrics.map(metric=><div key={metric.id} className="research-data-metric">
  <dt>{metric.label}</dt><dd>{typeof metric.value==='number'?formatVisualValue(metric.value,metric.unit):metric.value}</dd>
  {metric.suffix&&<small>{metric.suffix}</small>}
 </div>)}</dl>;
}

function CategoryComparison({model}){
 const domain=categoryDomain(model.categories,model.bounds),span=domain.maximum-domain.minimum;
 const position=value=>(value-domain.minimum)/span*100,zero=position(0);
 return <div className="research-category-comparison">
  <h4>{model.title}</h4>
  <table className="research-category-bars"><thead><tr><th scope="col">Name</th><th scope="col">{model.unit?`Value (${model.unit})`:'Observed value'}</th></tr></thead>
   <tbody>{model.categories.map(row=><tr key={row.id}><th scope="row">{row.label}</th><td>
    <div className="research-category-track" aria-hidden="true">
     <i className="research-category-zero" style={{left:`${zero}%`}}/>
     <span className={`research-category-fill${row.value<0?' negative':''}`} style={{left:`${Math.min(zero,position(row.value))}%`,width:`${Math.abs(position(row.value)-zero)}%`}}/>
    </div><span className="research-category-value" title={formatVisualValue(row.value,model.unit)}>{Math.abs(row.value)>=10000?`${new Intl.NumberFormat('en',{notation:'compact',maximumFractionDigits:2}).format(row.value)}${model.unit?` ${model.unit}`:''}`:formatVisualValue(row.value,model.unit)}</span>
   </td></tr>)}</tbody>
  </table>
  <div className="research-category-axis" aria-hidden="true"><span>{formatVisualValue(domain.minimum,model.unit)}</span><span>{formatVisualValue(domain.maximum,model.unit)}</span></div>
 </div>;
}

export function ComposerDataView({visual}){
 const [picked,setPicked]=useState(null),[pickedGraph,setPickedGraph]=useState(null),[pickedTable,setPickedTable]=useState(null),id=useId();
 const model=dataViewModel(visual);
 if(!model)return null;
 const history=model.graphs.filter(graph=>graph.mode==='time-series'),comparisons=model.graphs.filter(graph=>graph.mode==='comparison');
 const options=[...(history.length?[{id:'history',label:'History'}]:[]),...(comparisons.length?[{id:'compare',label:'Compare'}]:[]),
  ...(model.tables.length?[{id:'table',label:'Table'}]:[]),...(model.document?[{id:'document',label:'Document'}]:[]),...(model.timeline.length?[{id:'timeline',label:'Timeline'}]:[]),
  ...(model.fields.length||model.summary.length||model.status||model.action?[{id:'overview',label:'Overview'}]:[])];
 const preferred={document:'document',action:'overview',timeline:'timeline',table:'table',status:'overview',record:'overview',summary:'overview','time-series':'history',comparison:'compare'}[model.mode];
 const active=options.some(option=>option.id===picked)?picked:options.some(option=>option.id===preferred)?preferred:options[0]?.id;
 const graphs=active==='compare'?comparisons:history,graph=graphs.find(item=>item.id===pickedGraph)||graphs[0],table=model.tables.find(item=>item.id===pickedTable)||model.tables[0];
 const metrics=['history','compare'].includes(active)?graph?.summary||[]:active==='overview'?model.summary:[];
 function tabKey(event){
  const buttons=[...event.currentTarget.querySelectorAll('[role=tab]')],index=buttons.indexOf(event.target);
  if(index<0)return;
  const next=event.key==='ArrowRight'?(index+1)%buttons.length:event.key==='ArrowLeft'?(index-1+buttons.length)%buttons.length:event.key==='Home'?0:event.key==='End'?buttons.length-1:null;
  if(next!==null){event.preventDefault();buttons[next].click();buttons[next].focus();}
 }
 return <section className={`research-data-view research-data-${model.kind||model.mode}`} aria-label={model.title}>
  {options.length>1&&<div className="research-data-tabs" role="tablist" aria-label="Research data views" onKeyDown={tabKey}>{options.map(option=><button key={option.id} id={`${id}-${option.id}`} type="button" role="tab" aria-selected={active===option.id} aria-controls={`${id}-view`} tabIndex={active===option.id?0:-1} onClick={()=>setPicked(option.id)}>{option.label}</button>)}</div>}
  <div id={`${id}-view`} role={options.length>1?'tabpanel':undefined} aria-labelledby={options.length>1?`${id}-${active}`:undefined}>
   {['history','compare'].includes(active)&&graphs.length>1&&<label className="research-data-choice"><span>Measure</span><select aria-label="Chart measure" value={graph.id} onChange={event=>setPickedGraph(event.target.value)}>{graphs.map(item=><option key={item.id} value={item.id}>{item.title}{item.unit?` · ${item.unit}`:''}</option>)}</select></label>}
   <Summary metrics={metrics}/>
   {active==='history'&&graph&&<ResearchChart key={graph.id} title={graph.title} series={graph.series} unit={graph.unit} bounds={graph.bounds}
    formatValue={value=>formatVisualValue(value,graph.unit)} comparison={graph.comparison} area={graph.kind!=='funding'&&graph.series.length===1}/>}
   {active==='compare'&&graph&&<CategoryComparison model={graph}/>}
   {active==='table'&&table&&<>{model.tables.length>1&&<label className="research-data-choice"><span>Record set</span><select aria-label="Record set" value={table.id} onChange={event=>setPickedTable(event.target.value)}>{model.tables.map(item=><option key={item.id} value={item.id}>{item.title} · {item.rows.length.toLocaleString('en')}</option>)}</select></label>}<RecordTable key={table.id} table={table}/></>}
   {active==='document'&&<DocumentView document={model.document}/>}
   {active==='timeline'&&<TimelineView events={model.timeline}/>}
   {active==='overview'&&<>{model.status&&<StatusView status={model.status}/>}<RecordFields fields={model.fields}/>{model.action&&<ActionView action={model.action}/>}{model.mode==='summary'&&!model.fields.length&&!model.status&&!model.action&&<p className="research-data-note">{model.series.length?'Only one timestamped observation is available; more history is needed for a chart.':'No historical series is supplied with this observation.'}</p>}</>}
   {!options.length&&<p className="research-data-empty">No observations or readable fields were supplied with this result.</p>}
  </div>
  {model.emptyRecords&&<p className="research-data-empty">No records were returned.</p>}
  {model.partial&&<p className="research-data-partial">Preview is partial.</p>}
  {visual.coverage?.sampled&&<p className="research-data-note">Showing a sampled view of the retained history.</p>}
  {model.notes.length>0&&<details className="research-data-method"><summary>About this data</summary>{model.notes.map(note=><p className="research-data-note" key={note}>{note}</p>)}</details>}
 </section>;
}
