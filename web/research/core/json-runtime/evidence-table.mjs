import React,{useId,useMemo,useRef,useState} from 'react';
const h=React.createElement,ROW=44,HEIGHT=396,OVERSCAN=6;
const columns=[['name','Item'],['before','Before'],['after','After'],['change','Change']];
const value=(row,key)=>key==='name'?String(row.label??''):key==='change'?(Number.isFinite(row.before)&&Number.isFinite(row.after)?row.after-row.before:null):row[key];

// One keyboard stop owns the active cell, so scrolling a virtual row away cannot remove browser focus.
export function EvidenceTable({rows,format,title='Evidence comparison'}){
 const id=useId(),viewport=useRef(null),grid=useRef(null),[query,setQuery]=useState(''),[sort,setSort]=useState({key:'original',direction:'ascending'}),[top,setTop]=useState(0),[active,setActive]=useState({row:0,col:0}),[focused,setFocused]=useState(false);
 const filtered=useMemo(()=>{
  const result=rows.filter(row=>String(row.label??'').toLowerCase().includes(query.toLowerCase()));
  if(sort.key!=='original')result.sort((a,b)=>{
   const x=value(a,sort.key),y=value(b,sort.key);
   if(x==null||y==null)return x==null?(y==null?0:1):-1;
   const comparison=typeof x==='number'&&typeof y==='number'?x-y:String(x).localeCompare(String(y));
   return comparison*(sort.direction==='ascending'?1:-1);
  });
  return result;
 },[rows,query,sort]);
 const count=filtered.length,height=Math.min(HEIGHT,(count+1)*ROW),start=Math.min(Math.max(0,count-1),Math.max(0,Math.floor(top/ROW)-OVERSCAN)),end=Math.min(count,start+Math.ceil(HEIGHT/ROW)+OVERSCAN*2),cellId=(r,c)=>`${id}-r${r}-c${c}`;
 const reset=()=>{if(viewport.current)viewport.current.scrollTop=0;setTop(0);setActive({row:0,col:0})};
 const changeSort=(key,direction)=>{setSort({key,direction:direction||(sort.key===key&&sort.direction==='ascending'?'descending':'ascending')});reset()};
 const move=(row,col)=>{
  if(!count)return;
  row=Math.max(0,Math.min(count-1,row));col=Math.max(0,Math.min(3,col));setActive({row,col});
  const box=viewport.current;if(!box)return;
  if(row*ROW<box.scrollTop)box.scrollTop=row*ROW;
  else if((row+2)*ROW>box.scrollTop+box.clientHeight)box.scrollTop=(row+2)*ROW-box.clientHeight;
  setTop(box.scrollTop);
 };
 const keyDown=e=>{
  if(e.target!==grid.current)return;
  let {row,col}=active;const page=Math.max(1,Math.floor((height-ROW)/ROW));
  if(e.key==='ArrowDown')row++;else if(e.key==='ArrowUp')row--;else if(e.key==='ArrowRight')col++;else if(e.key==='ArrowLeft')col--;
  else if(e.key==='Home'){col=0;if(e.ctrlKey||e.metaKey)row=0}
  else if(e.key==='End'){col=3;if(e.ctrlKey||e.metaKey)row=count-1}
  else if(e.key==='PageDown')row+=page;else if(e.key==='PageUp')row-=page;else return;
  e.preventDefault();move(row,col);
 };
 const spacer=(key,n)=>n>0?h('tr',{key,'aria-hidden':true,style:{height:n*ROW}},h('td',{colSpan:4,style:{padding:0,border:0,height:n*ROW}})):null;
 return h('section',{className:'evidence-table'},
  h('div',{className:'research-controls'},h('label',null,'Filter ',h('input',{type:'search',value:query,placeholder:'Filter rows','aria-label':'Filter rows',onChange:e=>{setQuery(e.target.value);reset()}})),
   h('label',null,'Sort ',h('select',{value:sort.key,'aria-label':'Sort comparison',onChange:e=>changeSort(e.target.value,e.target.value==='change'?'descending':'ascending')},h('option',{value:'original'},'Original order'),...columns.map(([key,label])=>h('option',{key,value:key},label))))),
  h('p',{id:`${id}-help`,className:'research-caption'},'Arrow keys move between cells. Home/End move across a row; Ctrl or Command + Home/End reach the first or last cell. Page Up/Down move by a screen.'),
  h('div',{ref:viewport,className:'evidence-table-viewport',onScroll:e=>setTop(e.currentTarget.scrollTop),style:{height,overflow:'auto',border:'1px solid var(--vt-grid,var(--desk-line,#302d33))',borderRadius:8}},
   h('table',{ref:grid,className:'catalog-table',role:'grid',tabIndex:0,'aria-label':title,'aria-describedby':`${id}-help`,'aria-rowcount':count+1,'aria-colcount':4,'aria-activedescendant':count&&active.row>=start&&active.row<end?cellId(active.row,active.col):undefined,onKeyDown:keyDown,onFocus:e=>{if(e.target===grid.current)setFocused(true)},onBlur:e=>{if(e.target===grid.current)setFocused(false)},style:{outline:focused?'2px solid var(--vt-accent,var(--desk-accent,#c5ced8))':undefined,outlineOffset:-2,width:'100%',minWidth:420,tableLayout:'fixed',margin:0}},
    h('thead',null,h('tr',{'aria-rowindex':1,style:{height:ROW}},...columns.map(([key,label],col)=>h('th',{key,scope:'col','aria-sort':sort.key===key?sort.direction:'none',style:{position:'sticky',top:0,zIndex:1,height:ROW,background:'var(--vt-bg,var(--desk-panel,#151416))',width:col===0?'40%':'20%'}},
     h('button',{type:'button','aria-label':`Sort by ${label}`,onClick:()=>changeSort(key),style:{display:'flex',alignItems:'center',justifyContent:col?'flex-end':'flex-start',gap:6,width:'100%',padding:0,border:0,background:'transparent',color:'inherit',font:'inherit',fontWeight:600}},label,sort.key===key?h('span',{'aria-hidden':true},sort.direction==='ascending'?'↑':'↓'):null))))),
    h('tbody',null,spacer('before',start),...filtered.slice(start,end).map((row,index)=>{
     const r=start+index;return h('tr',{key:r,'aria-rowindex':r+2,style:{height:ROW}},...columns.map(([key],col)=>{
      const content=col===0?String(row.label??''):format(value(row,key)),selected=active.row===r&&active.col===col;
      return h('td',{key,id:cellId(r,col),role:'gridcell','aria-selected':selected,title:content,onClick:()=>{setActive({row:r,col});grid.current?.focus({preventScroll:true})},style:{boxSizing:'border-box',height:ROW,padding:'10px 12px',lineHeight:'20px',whiteSpace:'nowrap',overflow:'hidden',textOverflow:'ellipsis',textAlign:col?'right':'left',background:selected?'var(--vt-grid,var(--desk-inset,#302d33))':undefined}},content);
     }));
    }),spacer('after',count-end)))),
  h('p',{className:'research-caption',role:'status'},`${count} of ${rows.length} rows${count?' · scroll to inspect all matching rows':' · No matching rows'}`));
}
