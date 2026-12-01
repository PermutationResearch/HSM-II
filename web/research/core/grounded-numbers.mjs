// Exact scalar references are scoped to one turn and are never calculations.
import { measureKind } from './numeric-grounding.mjs';
export function createNumericReferences() {
  const values=new Map();let sequence=0,results=0;
  const label=n=>{let result='';do{result=String.fromCharCode(97+n%26)+result;n=Math.floor(n/26)-1;}while(n>=0);return result;};
  // Bound traversal; prioritize prices and other key figures in the 48 references shown.
  const PRIORITY=/(?:price|px|mid|bid|ask|close|open|high|low|return|pct|percent|bps|pnl|total|change|basis|spread|rate|value|net|in_usd|out_usd|volume|notional|open_interest|tvl|apy|apr|size|balance|amount|usd)[^.\[]*$/i;
  const BOOKKEEPING=/(?:_at|_ms|_ts|timestamp|age_seconds|epoch|scanned_[a-z_]+|rank|_id|^id|^at)$/i;
  // How a tool ran (run_code's call budget, receipts, logs) is never a cited figure: a null result once left only these.
  const RUN_META=/(?:^|\.)(?:budget|receipts|logs)(?:[.[]|$)/;
  function add(tool,payload){
    const result=++results,candidates=[];let visited=0,order=0;
    const levels=[[[payload,'',0]]];
    for(let level=0;level<levels.length&&visited<1000;level++){
      const queue=levels[level];
      for(let i=0;i<queue.length&&visited<1000;i++,visited++){
        const [value,path,depth,dated]=queue[i];
        if(depth>6||RUN_META.test(path))continue;
        if(tool==='list_hip4_wallet_maker_markets'&&/^markets\[\d+\]\.coin$/.test(path)&&typeof value==='string'&&/^#[0-9]+$/.test(value)){candidates.push({value,path,level,order:order++});continue;}
        if(typeof value==='number'&&Number.isFinite(value)&&path){const field=path.slice(path.lastIndexOf('.')+1).replace(/\[\d+\]$/,'');candidates.push({value,path,level,order:order++,key:PRIORITY.test(path)&&!BOOKKEEPING.test(field),bookkeeping:BOOKKEEPING.test(field),dated});continue;}
        const id=typeof value==='string'&&/^[a-z][a-z_]*_(\d+)$/i.exec(value);if(id&&path)candidates.push({value:+id[1],path,level,order:order++});
        if(!value||typeof value!=='object')continue;
        if(Array.isArray(value)){
          const count=Math.min(value.length,20),last=value.length-1;
          const indices=count<2?[...Array(count).keys()]:[0,last,...Array.from({length:count-2},(_,j)=>j+1)];
          (levels[level+1]??=[]).push(...indices.map(j=>[value[j],`${path}[${j}]`,depth+1]));
        }
        else for(const [key,item] of Object.entries(value)){if(!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key))continue;queue.push([item,path?`${path}.${key}`:key,depth+1,'date' in value||'time' in value||`${key}_date` in value||`${key}_at` in value]);}
      }
    }
    const byLevel=(a,b)=>a.level-b.level||a.order-b.order;
    const kept=candidates.filter(c=>!c.bookkeeping),top=kept.filter(c=>c.level===0),deeper=kept.filter(c=>c.level>0);
    const topOther=top.filter(c=>!c.key);
    const ranked=[...top.filter(c=>c.key),...topOther.slice(0,10),...deeper.filter(c=>c.key).sort(byLevel),...deeper.filter(c=>!c.key).sort(byLevel),...topOther.slice(10),...candidates.filter(c=>c.bookkeeping).sort(byLevel)];
    const references=[];
    for(const {value,path,dated} of ranked){const token=`{{value:${label(sequence++)}}}`;values.set(token,{value,tool,path,dated,result});if(references.length<48)references.push({token,path,value});}
    return references;
  }
  // A formula that states its result ("a × b% = c") is redone from the cited values (2026-11-17). One that holds at the
  // result's stored precision is not arithmetic misuse; one that does not hold is. A percent sign is a hundredth.
  const REF='\\$?\\{\\{value:[a-z]+\\}\\}%?',OPS='[-–−+×*÷/]',EXPR=`${REF}(?:\\s*${OPS}\\s*${REF})+`;
  const FORMULA=new RegExp(`(?:\\b(floor|ceil|round)\\(\\s*(${EXPR})\\s*\\)|(${EXPR}))\\s*=\\s*\\**\\s*(${REF})`,'gi');
  const read=ref=>{const v=values.get(/\{\{value:[a-z]+\}\}/.exec(ref)[0])?.value;return typeof v==='number'?[ref.endsWith('%')?v/100:v,String(v)]:[NaN,''];};
  function formulas(text){
    let holds=true;
    const masked=text.replace(FORMULA,(match,fn,inner,plain,result)=>{
      const parts=(inner??plain).split(new RegExp(`\\s*(${OPS})\\s*`)),terms=[read(parts[0])[0]];
      for(let i=1;i<parts.length;i+=2){const b=read(parts[i+1])[0],op=parts[i];if('×*'.includes(op))terms[terms.length-1]*=b;else if('÷/'.includes(op))terms[terms.length-1]/=b;else terms.push(op==='+'?b:-b);}
      let left=terms.reduce((a,b)=>a+b);if(fn)left=Math[fn.toLowerCase()](left);
      const [right,stored]=read(result),unit=/e/.test(stored)?0:10**-(stored.split('.')[1]?.length??0)*(result.endsWith('%')?0.01:1);
      if(!(Math.abs(left-right)<=Math.max(unit/2,1e-9*Math.abs(left))))holds=false;
      return match.replace(new RegExp(`\\s*${OPS}+\\s*`,'g'),' and ');
    });
    return holds?masked:null;
  }
  // Reject malformed tokens and invalid arithmetic, units, signs, or date context.
  function misused(original){
    const text=formulas(original);if(text===null)return true;
    for(const [,token] of text.matchAll(/\b(?:on|for|since|as of)\s+(\{\{value:[a-z]+\}\})/gi))if(values.get(token)?.dated)return true;
    for(const [,token] of text.matchAll(/\b(?:jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)(?:uary|ruary|ch|il|e|y|ust|t|tember|ober|ember)?\.?\s+(?:of\s+)?(\{\{value:[a-z]+\}\})/gi))if(!/day|date|year|time|_at$|from|to$|expir/i.test(values.get(token)?.path??''))return true;
    if(/\{\{(?!value:[a-z]+\}\})[^{}]*\}\}/.test(text))return true;
    if(/(?<!^[ \t]*)[-+−±]\s*\{\{value:|^[ \t]*[-+−±]\{\{value:/m.test(text))return true;
    const arithmetic=text.replace(/^\s*\|.*\|\s*$/gm,line=>line.replace(/(\{\{value:[a-z]+\}\})\s+\/\s+(?=\{\{value:[a-z]+\}\})/g,'$1 and '));
    if(/\}\}\s*(?:[-+*\/×÷]|minus|plus|times|divided\s+by|less)\s*\{\{value:/i.test(arithmetic))return true;
    // A move between two prices reads both ends from one result, in the direction the verb states; a price is never
    // the size of a move ("lost {{price}}").
    for(const match of text.matchAll(/\b(?:price|series)\s+(declined|fell|decreased|dropped|rose|increased)\s+from\s+(\{\{value:[a-z]+\}\})(?:\s+(?:usd|btc|dollars?))?\s+to\s+(\{\{value:[a-z]+\}\})/gi)){
      const first=values.get(match[2]),last=values.get(match[3]);
      if(first?.result!==last?.result||measureKind(first?.path)!=='price'||measureKind(last?.path)!=='price'||typeof first?.value!=='number'||typeof last?.value!=='number')return true;
      if(/^(?:declined|fell|decreased|dropped)$/i.test(match[1])?last.value>=first.value:last.value<=first.value)return true;
    }
    for(const [,token] of text.matchAll(/\b(?:lost|gained|rose|fell|increased|decreased|dropped)\s+(?:by\s+)?(\{\{value:[a-z]+\}\})/gi))if(/(?:^|\.)price$/i.test(values.get(token)?.path??''))return true;
    for(const [,token,unit] of text.matchAll(/(\{\{value:[a-z]+\}\})\s*(%|percent|per\s*cent|pct|bps|basis\s+points?)/gi)){
      const path=values.get(token)?.path??'';
      const saysPercent=/%|percent|per\s*cent|pct/i.test(unit),pathBps=/bps|basis/i.test(path),pathPercent=/pct|percent/i.test(path);
      if((saysPercent&&pathBps)||(!saysPercent&&pathPercent))return true;
    }
    return false;
  }
  function resolve(text){
    if(misused(text))return null;
    let invalid=false;
    const result=text.replace(/\{\{value:([a-z]+)\}\}/g,token=>{const item=values.get(token);if(!item){invalid=true;return '';}return `${item.value} (${item.tool}: ${item.path})`;});
    if(invalid||result.includes('{{'))return null;
    return result;
  }
  /** Every reference issued this turn, for a claim check or a compact repair context. */
  const list=()=>[...values].map(([token,{value,tool,path}])=>({token,value,tool,path}));
  /** Resolve the tokens it knows and drop unknown ones, with no misuse check: only for text already marked unverified. */
  const resolveLoose=text=>text.replace(/\{\{value:[a-z]+\}\}/g,token=>{const item=values.get(token);return item?`${item.value} (${item.tool}: ${item.path})`:'';}).replace(/\{\{[^{}]*\}\}/g,'');
  return {add,resolve,list,resolveLoose,value:token=>values.get(token)?.value};
}
