// The host already normalizes funding periods, cents and source metrics. Never
// infer a second unit conversion from a title or from a model-facing digest.
import {structuredDataModel} from './composer-structured-model.mjs';

const finite=Number.isFinite;
const text=(value,fallback='')=>typeof value==='string'&&value.trim()?value:fallback;

export function formatVisualValue(value,unit=''){
 if(!finite(value))return '—';
 const small=value!==0&&Math.abs(value)<0.000001;
 const formatted=new Intl.NumberFormat('en',small?{notation:'scientific',maximumFractionDigits:3}:{maximumFractionDigits:unit==='%'?8:4}).format(value);
 return unit==='%'||unit==='¢'?`${formatted}${unit}`:unit?`${formatted} ${unit}`:formatted;
}

export function categoryDomain(categories,bounds){
 const numbers=categories.map(row=>row.value).filter(finite);
 const declared=Array.isArray(bounds)&&bounds.length===2&&bounds.every(finite)&&bounds[1]>bounds[0]?bounds:[];
 const minimum=Math.min(0,...numbers,...declared),maximum=Math.max(0,...numbers,...declared);
 return {minimum,maximum:maximum===minimum?minimum+1:maximum};
}

function graphModel(visual,id='primary'){
 const unit=text(visual.unit);
 const series=(Array.isArray(visual.series)?visual.series:[]).flatMap((entry,index)=>{
  const rows=(Array.isArray(entry?.rows)?entry.rows:[]).filter(row=>finite(row?.time)&&(finite(row?.value)||row?.value===null))
   .map(row=>({time:row.time,value:row.value})).sort((a,b)=>a.time-b.time);
  return rows.some(row=>finite(row.value))?[{id:text(entry.id,`series-${index}`),label:text(entry.label,'Observed value'),rows,...(typeof entry.color==='string'?{color:entry.color}:{})}]:[];
 });
 const categories=(Array.isArray(visual.categories)?visual.categories:[]).flatMap((entry,index)=>finite(entry?.value)&&typeof entry.label==='string'
  ?[{id:text(entry.id,`category-${index}`),label:entry.label,value:entry.value}]:[]);
 const supplied=(Array.isArray(visual.summary)?visual.summary:[]).filter(item=>item&&text(item.label)&&(finite(item.value)||typeof item.value==='string'))
  .map((item,index)=>({id:text(item.id,`summary-${index}`),label:item.label,value:item.value,unit:text(item.unit,unit),suffix:text(item.suffix)}));
 const summary=supplied.length?supplied:series.length?series.map(entry=>{const latest=entry.rows.findLast(row=>finite(row.value));return {id:entry.id,label:series.length===1?'Latest observation':entry.label,value:latest.value,unit,time:latest.time,suffix:''};})
  :categories.length===1?[{...categories[0],unit,suffix:''}]:[];
 const bounds=Array.isArray(visual.bounds)&&visual.bounds.length===2&&visual.bounds.every(finite)&&visual.bounds[1]>visual.bounds[0]?visual.bounds:undefined;
 const mode=series.some(entry=>entry.rows.filter(row=>finite(row.value)).length>=2)?'time-series':categories.length>=2?'comparison':summary.length?'summary':'empty';
 return {id,kind:text(visual.kind),title:text(visual.title,'Research data'),unit,series,categories,summary,bounds,comparison:visual.comparison===true,mode};
}

export function dataViewModel(visual){
 if(!visual||typeof visual!=='object')return null;
 const primary=graphModel(visual),structured=structuredDataModel(visual);
 const declared=Array.isArray(visual.views)?visual.views.filter(view=>view&&typeof view==='object'):[];
 const variants=declared.map((view,index)=>graphModel(view,text(view.id,`view-${index}`))).filter(view=>['time-series','comparison'].includes(view.mode));
 const graphs=variants.length?variants:['time-series','comparison'].includes(primary.mode)?[primary]:[];
 const notes=(Array.isArray(visual.notes)?visual.notes:[]).filter(value=>typeof value==='string'&&value.trim());
 const coverage=visual.coverage;
 if(finite(coverage?.shown_rows)&&finite(coverage?.valid_rows)&&coverage.shown_rows<coverage.valid_rows)notes.push(`Showing ${coverage.shown_rows.toLocaleString('en')} of ${coverage.valid_rows.toLocaleString('en')} valid observations.`);
 if(finite(coverage?.excluded_invalid)&&coverage.excluded_invalid>0)notes.push(`${coverage.excluded_invalid.toLocaleString('en')} invalid observations excluded.`);
 if(finite(coverage?.datasets_omitted)&&coverage.datasets_omitted>0)notes.push(`${coverage.datasets_omitted.toLocaleString('en')} record sets omitted from this preview.`);
 if(finite(coverage?.fields_omitted)&&coverage.fields_omitted>0)notes.push(`${coverage.fields_omitted.toLocaleString('en')} fields omitted from this preview.`);
 if(coverage?.depth_limited)notes.push('Additional nested records are not included in this preview.');
 if(finite(coverage?.clipped_chars)&&coverage.clipped_chars>0)notes.push('Long text has been shortened in this preview.');
 const preferred=graphs.find(graph=>graph.mode===primary.mode)||graphs[0];
 const mode=preferred?preferred.mode:structured.document?'document':structured.action?'action':structured.timeline.length?'timeline':structured.tables.length?'table':structured.status?'status':structured.fields.length?'record':primary.mode;
 const documentCoverage=structured.document?.coverage;
 const partial=Boolean(coverage?.datasets_omitted>0||coverage?.fields_omitted>0||coverage?.depth_limited||coverage?.clipped_chars>0
  ||structured.tables.some(table=>table.coverage.omitted_rows>0||table.coverage.omitted_columns>0)
  ||documentCoverage?.shown_chars<documentCoverage?.total_chars||documentCoverage?.shown_sections<documentCoverage?.total_sections);
 return {...primary,...structured,graphs,mode,partial,emptyRecords:coverage?.empty_records===true,notes:[...new Set(notes)]};
}
