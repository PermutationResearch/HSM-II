import React from 'react';
import {ComposerDataView} from './composer-data-view.jsx';
import {formatVisualValue} from './composer-data-model.mjs';
import {formatSourceTime} from './composer-structured-model.mjs';
import {RecordValue} from './composer-structured-views.jsx';
import {CompactChart,ExpandPreview,SourceNote,SuggestedAction} from './preview-primitives.jsx';
import {referencePreviewModel} from './reference-preview-model.mjs';

function Metrics({metrics}){
 if(!metrics.length)return null;
 return <dl className="reference-preview-metrics">{metrics.map((metric,index)=><div key={metric.id||index}><dt>{metric.label}</dt><dd>{typeof metric.value==='number'?formatVisualValue(metric.value,metric.unit):metric.value}</dd>{metric.suffix&&<small>{metric.suffix}</small>}</div>)}</dl>;
}
function TableExcerpt({table}){
 const columns=table.columns.slice(0,3);
 return <div className="reference-mini-table"><span className="reference-section-label">{table.title}</span><table><thead><tr>{columns.map(column=><th key={column.key} scope="col">{column.label}{column.unit&&<small> {column.unit}</small>}</th>)}</tr></thead><tbody>{table.rows.slice(0,3).map((row,index)=><tr key={index}>{columns.map(column=><td key={column.key}><RecordValue value={row[column.key]} type={column.type} unit={column.unit}/></td>)}</tr>)}</tbody></table><p className="reference-preview-caption">{Math.min(3,table.rows.length)} of {table.coverage.total_rows??table.rows.length} records</p></div>;
}
export function ReferenceVisual({card,question='',topics=[],onAction}){
 const preview=referencePreviewModel(card,{question,topics});
 if(!preview)return null;
 const {model,graph,mode,document,metrics,status}=preview;
 const title=card.title||model.title||'Research context';
 const topic=topics.filter(value=>typeof value==='string').join(' and ');
 const suggestion=mode==='unavailable'?{label:'Find relevant context',question:`Research ${title}${topic?` on ${topic}`:question?` for this question: ${question}`:''}. Find primary sources and cite them.`}:mode==='document'?{label:'Summarize this document',question:`Summarize ${title}, using the attached reference and citing its evidence.`}:null;
 return <div className="reference-visual reference-compact-preview">
  {mode==='unavailable'?<p className="context-preview-note">{preview.unavailable}</p>:<>
   {(preview.entity||status&&mode!=='status')&&<div className="reference-preview-entity">{preview.entity&&<strong>{preview.entity}</strong>}{status&&mode!=='status'&&<span className="reference-status-label" data-state={status.state}>{status.state.replaceAll('_',' ')}</span>}</div>}
   <Metrics metrics={metrics}/>
   {mode==='chart'&&<CompactChart title={graph.title} unit={graph.unit} series={graph.series} comparison={graph.comparison} kind={graph.kind==='funding'?'bar':'line'} height={120}/>}
   {mode==='comparison'&&<div className="reference-mini-table"><span className="reference-section-label">{graph.title}</span><table><tbody>{graph.categories.slice(0,3).map(row=><tr key={row.id}><th scope="row">{row.label}</th><td>{formatVisualValue(row.value,graph.unit)}</td></tr>)}</tbody></table>{graph.categories.length>3&&<p className="reference-preview-caption">3 of {graph.categories.length} comparisons</p>}</div>}
   {mode==='document'&&<div className="reference-document-preview"><span className="reference-section-label">Document excerpt</span><p>{preview.excerpt||'No text excerpt is available for this document.'}</p>{document.sections.length>0&&<span className="reference-preview-caption">{document.coverage.total_sections??document.sections.length} sections</span>}</div>}
   {mode==='table'&&<TableExcerpt table={preview.table}/>}
   {mode==='timeline'&&<ol className="reference-mini-timeline">{preview.timeline.map(event=><li key={event.id}><time>{formatSourceTime(event.time,true)||'Date not supplied'}</time><strong>{event.title}</strong>{event.detail&&<p>{event.detail.slice(0,140)}{event.detail.length>140?'…':''}</p>}</li>)}</ol>}
   {mode==='action'&&<div className="reference-action-preview"><span className="reference-section-label">{model.action.title}</span><p>{model.action.description?.split(/(?<=\.)\s/)[0]||'Included as an action with your question.'}</p><span className="reference-preview-caption">Not executed · send your question to continue</span></div>}
   {mode==='status'&&<div className="reference-status-preview"><span className="reference-status-dot" data-state={status.state} aria-hidden="true"/><strong>{status.state.replaceAll('_',' ')}</strong>{status.detail&&<p>{status.detail.slice(0,180)}</p>}</div>}
   {mode==='record'&&preview.facts.length>0&&<dl className="reference-preview-facts">{preview.facts.map(field=><div key={field.id}><dt>{field.label}</dt><dd><RecordValue {...field}/></dd></div>)}</dl>}
   {['record','status'].includes(mode)&&preview.narrative&&<p className="reference-summary">{preview.narrative}</p>}
   {!preview.hasObservations&&<p className="context-preview-note">No observations are available in this preview yet.</p>}
  </>}
  <div className="reference-preview-footer"><SourceNote>{[preview.source,preview.observedAt?formatSourceTime(preview.observedAt,true):''].filter(Boolean).join(' · ')||'Saved context'}{model.partial?' · Partial preview':''}</SourceNote><ExpandPreview title={`${title} · data`} triggerLabel="Explore data"><SourceNote>{[preview.source,preview.observedAt?formatSourceTime(preview.observedAt):''].filter(Boolean).join(' · ')}</SourceNote><ComposerDataView visual={preview.visual}/>{card.evidence_id&&<SourceNote>Evidence: {card.evidence_id}</SourceNote>}</ExpandPreview></div>
  {suggestion&&onAction&&<div className="context-actions reference-suggestions"><SuggestedAction onClick={()=>onAction(suggestion.question)}>{suggestion.label}</SuggestedAction></div>}
 </div>;
}
