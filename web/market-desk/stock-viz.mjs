// Shared inline-SVG helpers for the stock dashboards. One SVG unit is one CSS
// pixel (width comes from the container), labels go through textContent, and
// every mark gets a hover/focus tooltip. No library: the page's CSP allows only
// same-origin scripts.
const NS='http://www.w3.org/2000/svg';
export const finite=v=>typeof v==='number'&&Number.isFinite(v);
export const money=v=>finite(v)?v.toLocaleString('en-US',{style:'currency',currency:'USD',maximumFractionDigits:Math.abs(v)<1?4:0}):'—';
export const signedMoney=v=>finite(v)?`${v>0?'+':v<0?'−':''}${money(Math.abs(v))}`:'—';
export const count=v=>finite(v)?v.toLocaleString('en-US'):'—';
export const time=v=>finite(v)?window.desktopPreferences.formatDate(v*1000,{timeOnly:true}):'—';
export const pct=v=>finite(v)?`${v>0?'+':''}${v.toFixed(2)}%`:'—';
export const nice=max=>{if(!(max>0))return 1;const p=10**Math.floor(Math.log10(max)),n=max/p;return (n<=1?1:n<=2?2:n<=5?5:10)*p;};
export const plotWidth=el=>Math.max(320,Math.round(el.clientWidth||560));
export function svg(tag,attrs={},parent){const e=document.createElementNS(NS,tag);for(const [k,v] of Object.entries(attrs))e.setAttribute(k,String(v));if(parent)parent.append(e);return e;}
export function label(parent,x,y,content,cls='',anchor='start'){const t=svg('text',{x,y,'text-anchor':anchor,class:cls},parent);t.textContent=content;return t;}
export function el(tag,cls,textContent){const e=document.createElement(tag);if(cls)e.className=cls;if(textContent!==undefined)e.textContent=textContent;return e;}
export function swatch(color){const s=el('span','pulse-swatch');s.style.background=color;return s;}
export function table(node,head,rows,{empty='No data in this window.'}={}){node.replaceChildren(...[...node.children].filter(c=>c.tagName==='CAPTION'));const thead=el('thead'),tr=el('tr');
  for(const h of head){const th=el('th',typeof h==='object'?h.cls:'',typeof h==='object'?h.text:h);th.scope='col';tr.append(th);}thead.append(tr);const tbody=el('tbody');
  if(!rows.length){const r=el('tr'),td=el('td','stock-empty',empty);td.colSpan=head.length;r.append(td);tbody.append(r);}
  for(const row of rows){const r=el('tr');row.forEach((cell,i)=>{const td=el('td',typeof head[i]==='object'?head[i].cls:'');if(cell instanceof Node)td.append(cell);else td.textContent=cell;r.append(td);});tbody.append(r);}node.append(thead,tbody);}
export function legend(node,entries){node.replaceChildren();for(const [name,color,value] of entries){const li=el('li');li.append(swatch(color),el('span','',name));if(value!==undefined)li.append(el('span','pulse-legend-value',value));node.append(li);}}
/** One tooltip per dashboard, positioned inside its charts container: values lead, series keyed by a swatch. */
export function createTooltip(tooltip){
  function show(target,lines){tooltip.replaceChildren();for(const [value,name,color] of lines){const row=el('div','pulse-tip-row');if(color)row.append(swatch(color));row.append(el('strong','',value),el('span','',name));tooltip.append(row);}
    tooltip.hidden=false;const host=tooltip.parentElement.getBoundingClientRect(),box=target.getBoundingClientRect();
    let left=box.left-host.left+box.width/2-tooltip.offsetWidth/2,top=box.top-host.top-tooltip.offsetHeight-8;
    left=Math.max(4,Math.min(left,host.width-tooltip.offsetWidth-4));if(top<0)top=box.bottom-host.top+8;tooltip.style.left=`${left}px`;tooltip.style.top=`${top}px`;}
  const hide=()=>{tooltip.hidden=true;};
  function hit(node,lines,ariaLabel){node.setAttribute('tabindex','0');node.setAttribute('role','img');node.setAttribute('aria-label',ariaLabel);for(const ev of ['mouseenter','focus'])node.addEventListener(ev,()=>show(node,lines));for(const ev of ['mouseleave','blur'])node.addEventListener(ev,hide);}
  return {show,hide,hit};
}
export function shortAddress(a){return a?`${a.slice(0,6)}…${a.slice(-4)}`:'—';}
export function link(text,href,external=true){const a=el('a','',text);a.href=href;if(external){a.target='_blank';a.rel='noopener noreferrer';}return a;}
