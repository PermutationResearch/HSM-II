import React,{useState} from 'react';
import {formatVisualValue} from './composer-data-model.mjs';
import {formatSourceTime,safeDocumentLink,selectTableRows,tableCoverageText} from './composer-structured-model.mjs';

export function RecordValue({value,unit='',type=''}){
 if(value===null||value===undefined||typeof value==='number'&&!Number.isFinite(value))return <span className="research-value-missing">—</span>;
 if(type==='timestamp'||type==='date')return <>{formatSourceTime(value,type==='date')||String(value)}</>;
 if(typeof value==='number')return <>{formatVisualValue(value,unit)}</>;
 if(typeof value==='boolean')return <>{value?'Yes':'No'}</>;
 if(typeof value==='object')return <span className="research-value-missing">Nested fields are available in Details.</span>;
 const string=String(value);
 return string.length>180?<details className="research-long-value"><summary>{string.slice(0,150)}…</summary><p>{string}</p></details>:<>{string}</>;
}

export function RecordFields({fields}){
 const group=rows=><dl className="research-record-fields">{rows.map(field=><div key={field.id}><dt>{field.label}</dt><dd><RecordValue {...field}/></dd></div>)}</dl>;
 if(!fields.length)return null;
 return <>{group(fields.slice(0,8))}{fields.length>8&&<details className="research-more-fields"><summary>{fields.length-8} more fields</summary>{group(fields.slice(8))}</details>}</>;
}

export function RecordTable({table}){
 const [query,setQuery]=useState(''),[sort,setSort]=useState({key:null,direction:'asc'}),[page,setPage]=useState(0),[selected,setSelected]=useState(null);
 const columns=table.columns.filter(column=>selected?selected.includes(column.key):table.columns.indexOf(column)<6);
 const rows=selectTableRows(table,{query,sortKey:sort.key,direction:sort.direction}),pages=Math.max(1,Math.ceil(rows.length/12)),current=Math.min(page,pages-1),start=current*12,shown=rows.slice(start,start+12);
 function sortBy(key){setSort({key,direction:sort.key===key&&sort.direction==='asc'?'desc':'asc'});setPage(0);}
 function toggleColumn(key){const existing=selected||table.columns.slice(0,6).map(column=>column.key);setSelected(existing.includes(key)?existing.length>1?existing.filter(value=>value!==key):existing:[...existing,key]);}
 return <section className="research-record-table" aria-label={table.title}>
  <div className="research-table-controls">
   <label className="research-table-search"><span className="context-sr">Filter {table.title}</span><input type="search" placeholder="Filter records…" value={query} onChange={event=>{setQuery(event.target.value);setPage(0);}}/></label>
   <details className="research-table-columns"><summary>Fields · {columns.length}/{table.columns.length}</summary><fieldset><legend className="context-sr">Visible fields</legend>{table.columns.map(column=><label key={column.key}><input type="checkbox" checked={columns.some(shown=>shown.key===column.key)} onChange={()=>toggleColumn(column.key)}/>{column.label}</label>)}</fieldset></details>
  </div>
  <div className="research-data-table-wrap" tabIndex="0" role="region" aria-label={`${table.title} data table`}>
   <table className="research-data-table"><caption className="context-sr">{table.title}</caption><thead><tr>{columns.map(column=><th key={column.key} scope="col" aria-sort={sort.key===column.key?sort.direction==='asc'?'ascending':'descending':'none'}><button type="button" className="research-table-sort" onClick={()=>sortBy(column.key)}>{column.label}{column.unit&&<small> {column.unit}</small>}{sort.key===column.key&&<span aria-hidden="true"> {sort.direction==='asc'?'↑':'↓'}</span>}</button></th>)}</tr></thead>
    <tbody>{shown.map((row,index)=><tr key={start+index}>{columns.map(column=><td key={column.key}><RecordValue value={row[column.key]} unit={column.unit} type={column.type}/></td>)}</tr>)}</tbody>
   </table>
  </div>
  {!rows.length&&<p className="research-data-empty">{query?'No loaded records match this filter.':'No records were supplied.'}</p>}
  <div className="research-table-pagination"><span>{rows.length?`${start+1}–${Math.min(start+12,rows.length)} of ${rows.length.toLocaleString('en')} loaded records`:'0 loaded records'}</span><div><button type="button" disabled={current===0} onClick={()=>setPage(current-1)}>Previous</button><button type="button" disabled={current>=pages-1} onClick={()=>setPage(current+1)}>Next</button></div></div>
  {tableCoverageText(table).map(note=><p className="research-data-note" key={note}>{note}.</p>)}
 </section>;
}

export function DocumentView({document}){
 const href=safeDocumentLink(document.url);
 const excerpt=Boolean(document.excerpt&&!document.text||document.coverage.shown_chars<document.coverage.total_chars||document.coverage.shown_sections<document.coverage.total_sections);
 return <article className="research-document"><header><h4>{document.title}</h4>{document.page_count!==null&&<span>{document.page_count} {document.page_count===1?'page':'pages'}</span>}</header>
  {excerpt&&<p className="research-document-label">Document excerpt</p>}
  {document.excerpt&&<p className="research-document-excerpt">{document.excerpt}</p>}
  {document.text&&<div className="research-document-text">{document.text}</div>}
  {document.sections.map(section=><section key={section.id}>{section.title&&<h5>{section.title}</h5>}<p>{section.text}</p></section>)}
  {Number.isFinite(document.coverage.total_sections)&&document.coverage.shown_sections<document.coverage.total_sections&&<p className="research-data-note">Showing {document.coverage.shown_sections.toLocaleString('en')} of {document.coverage.total_sections.toLocaleString('en')} document sections.</p>}
  {href&&<a href={href} target="_blank" rel="noopener noreferrer">Open source document</a>}
  {!document.excerpt&&!document.text&&!document.sections.length&&<p className="research-data-note">Document selected. No text excerpt is available in this preview.</p>}
 </article>;
}

export function TimelineView({events}){
 return <ol className="research-timeline">{events.map(event=><li key={event.id}><div className="research-timeline-marker" aria-hidden="true"/><div><time>{formatSourceTime(event.time,typeof event.time==='string'&&/^\d{4}-\d{2}-\d{2}$/.test(event.time))||'Date not supplied'}</time><strong>{event.title}</strong>{event.state&&<span className="research-status-value" data-state={event.state}>{event.state.replaceAll('_',' ')}</span>}{event.detail&&<p>{event.detail}</p>}</div></li>)}</ol>;
}

export function StatusView({status}){
 const label=status.label.toLocaleLowerCase('en')===status.state.replaceAll('_',' ').toLocaleLowerCase('en')?'Status':status.label;
 return <article className="research-status-card"><div><h4>{label}</h4><span className="research-status-value" data-state={status.state}>{status.state.replaceAll('_',' ')}</span></div>{status.detail&&<p>{status.detail}</p>}</article>;
}

export function ActionView({action}){
 const missing=action.required_fields.filter(key=>action.provided_inputs[key]===undefined);
 const fields=Object.entries(action.provided_inputs).map(([key,value])=>({id:key,label:key.replaceAll('_',' '),value}));
 return <article className="research-action-card"><header><h4>{action.title}</h4><span className="research-status-value">{missing.length?`${missing.length} ${missing.length===1?'input':'inputs'} needed`:'Ready to send'}</span></header>{action.description&&<p>{action.description}</p>}<RecordFields fields={fields}/>{missing.length>0&&<p className="research-data-note">Needed: {missing.map(key=>key.replaceAll('_',' ')).join(', ')}.</p>}<p className="research-data-note">This action has not been executed.</p></article>;
}
