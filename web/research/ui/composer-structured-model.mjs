const scalar=value=>value===null||['string','number','boolean'].includes(typeof value);
const text=(value,fallback='')=>typeof value==='string'&&value.trim()?value:fallback;
const list=value=>Array.isArray(value)?value:[];

export function structuredDataModel(visual){
 const fields=list(visual.fields).filter(field=>field&&typeof field.label==='string'&&scalar(field.value)).map((field,index)=>({
  id:text(field.id,`field-${index}`),label:field.label,value:field.value,unit:text(field.unit),type:text(field.type),
 }));
 const tables=list(visual.tables).flatMap((table,index)=>{
  if(!table||!Array.isArray(table.rows))return [];
  const columns=list(table.columns).filter(column=>column&&typeof column.key==='string').map(column=>({
   key:column.key,label:text(column.label,column.key),unit:text(column.unit),type:text(column.type),
  }));
  if(!columns.length)return [];
  return [{id:text(table.id,`table-${index}`),title:text(table.title,'Records'),path:text(table.path),columns,
   rows:table.rows.filter(row=>row&&typeof row==='object'&&!Array.isArray(row)),coverage:table.coverage||{}}];
 });
 const document=visual.document&&typeof visual.document==='object'?{
  title:text(visual.document.title,text(visual.title,'Document')),excerpt:text(visual.document.excerpt),text:text(visual.document.text),
  url:text(visual.document.url),page_count:Number.isFinite(visual.document.page_count)?visual.document.page_count:null,
  sections:list(visual.document.sections).filter(section=>section&&typeof section.text==='string').map((section,index)=>({id:text(section.id,`section-${index}`),title:text(section.title),text:section.text})),
  coverage:visual.document.coverage||{},
 }:null;
 const timeline=list(visual.timeline).filter(event=>event&&typeof event.title==='string').map((event,index)=>({
  id:text(event.id,`event-${index}`),title:event.title,time:event.time??null,detail:text(event.detail),state:text(event.state),
 }));
 const status=visual.status&&typeof visual.status==='object'?{label:text(visual.status.label,'Status'),state:text(visual.status.state,'Not supplied'),detail:text(visual.status.detail)}:null;
 const action=visual.action&&typeof visual.action==='object'?{
  title:text(visual.action.title,'Research action'),description:text(visual.action.description),
  required_fields:list(visual.action.required_fields).filter(value=>typeof value==='string'),
  provided_inputs:visual.action.provided_inputs&&typeof visual.action.provided_inputs==='object'?visual.action.provided_inputs:{},
 }:null;
 const visibleFields=status?fields.filter(field=>!(['status','state'].includes(field.id)&&String(field.value)===status.state)):fields;
 return {fields:visibleFields,tables,document,timeline,status,action};
}

export function selectTableRows(table,{query='',sortKey=null,direction='asc'}={}){
 const needle=String(query).trim().toLocaleLowerCase('en');
 const rows=needle?table.rows.filter(row=>table.columns.some(column=>{
  const value=row[column.key];
  if(!scalar(value)||value===null)return false;
  const displayed=typeof value==='boolean'?`${value} ${value?'Yes':'No'}`:['timestamp','date'].includes(column.type)?`${value} ${formatSourceTime(value,column.type==='date')||''}`:String(value);
  return `${displayed} ${column.unit||''}`.toLocaleLowerCase('en').includes(needle);
 })):table.rows.slice();
 if(!sortKey||!table.columns.some(column=>column.key===sortKey))return rows;
 return rows.sort((left,right)=>{
  const a=left[sortKey],b=right[sortKey],missing=value=>value===null||value===undefined||value==='';
  if(missing(a)||missing(b))return missing(a)===missing(b)?0:missing(a)?1:-1;
  const order=Number.isFinite(a)&&Number.isFinite(b)?a-b:String(a).localeCompare(String(b),'en',{numeric:true,sensitivity:'base'});
  return direction==='desc'?-order:order;
 });
}

export function tableCoverageText(table){
 const coverage=table.coverage,notes=[];
 if(Number.isFinite(coverage.total_rows)&&coverage.total_rows>table.rows.length)notes.push(`${table.rows.length.toLocaleString('en')} of ${coverage.total_rows.toLocaleString('en')} records loaded`);
 if(Number.isFinite(coverage.omitted_rows)&&coverage.omitted_rows>0)notes.push(`${coverage.omitted_rows.toLocaleString('en')} records omitted from this preview`);
 if(Number.isFinite(coverage.omitted_columns)&&coverage.omitted_columns>0)notes.push(`${coverage.omitted_columns.toLocaleString('en')} fields omitted from this preview`);
 return notes;
}

export function safeDocumentLink(value){
 if(typeof value!=='string')return null;
 if(/^\/(?!\/)/.test(value))return value;
 try{const url=new URL(value);return ['http:','https:'].includes(url.protocol)?url.href:null;}catch{return null;}
}

export function formatSourceTime(value,dateOnly=false){
 const time=typeof value==='number'?value*1000:typeof value==='string'?Date.parse(value):NaN;
 if(!Number.isFinite(time))return null;
 return new Intl.DateTimeFormat('en',{year:'numeric',month:'short',day:'numeric',timeZone:'UTC',...(!dateOnly?{hour:'2-digit',minute:'2-digit',timeZoneName:'short'}:{})}).format(time);
}
