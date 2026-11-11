// Exact scalar references are scoped to one turn and are never calculations.
export function createNumericReferences() {
  const values=new Map();let sequence=0;
  const label=n=>{let result='';do{result=String.fromCharCode(97+n%26)+result;n=Math.floor(n/26)-1;}while(n>=0);return result;};
  // At most 48 references per result, so they go to the figures a reader quotes. Every number
  // (20 items per array, depth 6, 1000 nodes) is collected with its nesting level, each array read
  // first item, last item, then the rest. They are then taken in this order: top-level scalars whose
  // key names a price, return or total; up to 10 other top-level scalars (the counts a summary cites);
  // deeper priority scalars, by level; then everything else. So neither a long row array nor a block
  // of bookkeeping fields can use up the cap.
  // Volumes and sizes are what a ranked list is about ("the hottest markets"), so they rank with prices; bookkeeping
  // (timestamps, ages, scan counts, ranks, ids) is never quoted and goes last (2026-11-08: a prediction_top result spent
  // 5 of 30 tokens on it and gave none of its 40 volumes one, so every answer about volume failed verification).
  const PRIORITY=/(?:price|px|mid|bid|ask|close|open|high|low|return|pct|percent|bps|pnl|total|change|basis|spread|rate|value|net|in_usd|out_usd|volume|notional|open_interest|tvl|apy|apr|size|balance|amount|usd)[^.\[]*$/i;
  const BOOKKEEPING=/(?:_at|_ms|_ts|timestamp|age_seconds|epoch|scanned_[a-z_]+|rank|_id|^id|^at)$/i;
  function add(tool,payload){
    const candidates=[];let visited=0,order=0;
    const levels=[[[payload,'',0]]];
    for(let level=0;level<levels.length&&visited<1000;level++){
      const queue=levels[level];
      for(let i=0;i<queue.length&&visited<1000;i++,visited++){
        const [value,path,depth]=queue[i];
        if(depth>6)continue;
        if(typeof value==='number'&&Number.isFinite(value)&&path){const field=path.slice(path.lastIndexOf('.')+1).replace(/\[\d+\]$/,'');candidates.push({value,path,level,order:order++,key:PRIORITY.test(path)&&!BOOKKEEPING.test(field),bookkeeping:BOOKKEEPING.test(field)});continue;}
        const id=/^[a-z][a-z_]*_(\d+)$/i.exec(value);if(id&&path)candidates.push({value:+id[1],path,level,order:order++});
        if(!value||typeof value!=='object')continue;
        if(Array.isArray(value)){
          const count=Math.min(value.length,20),last=value.length-1;
          const indices=count<2?[...Array(count).keys()]:[0,last,...Array.from({length:count-2},(_,j)=>j+1)];
          (levels[level+1]??=[]).push(...indices.map(j=>[value[j],`${path}[${j}]`,depth+1]));
        }
        else for(const [key,item] of Object.entries(value)){if(!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key))continue;queue.push([item,path?`${path}.${key}`:key,depth+1]);}
      }
    }
    const byLevel=(a,b)=>a.level-b.level||a.order-b.order;
    const kept=candidates.filter(c=>!c.bookkeeping),top=kept.filter(c=>c.level===0),deeper=kept.filter(c=>c.level>0);
    const topOther=top.filter(c=>!c.key);
    const ranked=[...top.filter(c=>c.key),...topOther.slice(0,10),...deeper.filter(c=>c.key).sort(byLevel),...deeper.filter(c=>!c.key).sort(byLevel),...topOther.slice(10),...candidates.filter(c=>c.bookkeeping).sort(byLevel)];
    const references=[];
    for(const {value,path} of ranked.slice(0,48)){const token=`{{value:${label(sequence++)}}}`;values.set(token,{value,tool,path});references.push({token,path,value});}
    return references;
  }
  // A token stands for one value with one meaning: refuse malformed tokens, a sign or
  // arithmetic next to a token, and a unit word that contradicts the token's path.
  function misused(text){
    if(/\{\{(?!value:[a-z]+\}\})[^{}]*\}\}/.test(text))return true;
    if(/[-+−±]\s*\{\{value:/.test(text))return true;
    if(/\}\}\s*(?:[-+*\/×÷]|minus|plus|times|divided\s+by|less)\s*\{\{value:/i.test(text))return true;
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
  return {add,resolve,list,resolveLoose};
}
