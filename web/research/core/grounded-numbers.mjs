// Exact scalar references are scoped to one turn and are never calculations.
import { assetNames, measureKind } from './numeric-grounding.mjs';
export function createNumericReferences() {
  const values=new Map();let sequence=0;
  const assets=text=>new Set(assetNames(text));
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
  function add(tool,payload,evidenceId=null){
    const sourceAssets=assets([tool,payload?.symbol,payload?.asset,payload?.coin,payload?.market].filter(x=>typeof x==='string').join(' '));
    const candidates=[],marketLabels=[];let visited=0,order=0;
    const levels=[[[payload,'',0]]];
    for(let level=0;level<levels.length&&visited<1000;level++){
      const queue=levels[level];
      for(let i=0;i<queue.length&&visited<1000;i++,visited++){
        const [value,path,depth]=queue[i];
        if(depth>6)continue;
        if(tool==='search_polymarket'&&typeof value==='string'&&/^events\[\d+\]\.markets\[\d+\]\.question$/.test(path)&&value.trim())marketLabels.push({value,path,kind:'market_label'});
        if(typeof value==='number'&&Number.isFinite(value)&&path){const field=path.slice(path.lastIndexOf('.')+1).replace(/\[\d+\]$/,'');candidates.push({value,path,level,order:order++,key:PRIORITY.test(path)&&!BOOKKEEPING.test(field),bookkeeping:BOOKKEEPING.test(field)});continue;}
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
    for(const {value,path,kind} of [...marketLabels.slice(0,8),...ranked].slice(0,48)){const token=`{{value:${label(sequence++)}}}`;values.set(token,{value,tool,path,evidenceId,sourceAssets,kind});references.push({token,path,value,...(kind?{kind}:{}),...(evidenceId?{evidence_id:evidenceId}:{})});}
    return references;
  }
  // A token stands for one value with one meaning: refuse malformed tokens, a sign or
  // arithmetic next to a token, and a unit word that contradicts the token's path.
  function misused(text){
    if(/\{\{(?!value:[a-z]+\}\})[^{}]*\}\}/.test(text))return true;
    if(/[-+−±]\s*\{\{value:/.test(text))return true;
    if(/\}\}\s*(?:[-+*\/×÷]|minus|plus|times|divided\s+by|less)\s*\{\{value:/i.test(text))return true;
    for(const match of text.matchAll(/\b(?:price|series)\s+(declined|fell|decreased|dropped|rose|increased)\s+from\s+(\{\{value:[a-z]+\}\})(?:\s+(?:usd|btc|dollars?))?\s+to\s+(\{\{value:[a-z]+\}\})/gi)){
      const first=values.get(match[2]),last=values.get(match[3]);
      if(first?.tool!==last?.tool||first?.evidenceId!==last?.evidenceId||measureKind(first?.path)!=='price'||measureKind(last?.path)!=='price'||typeof first?.value!=='number'||typeof last?.value!=='number')return true;
      const descending=/^(?:declined|fell|decreased|dropped)$/i.test(match[1]);
      if(descending?last.value>=first.value:last.value<=first.value)return true;
    }
    const stated=assets(text);for(const [token] of text.matchAll(/\{\{value:[a-z]+\}\}/g)){const known=values.get(token)?.sourceAssets;if(stated.size&&known?.size&&![...stated].some(asset=>known.has(asset)))return true;}
    let priorEnd=0,marketScope=null;
    for(const match of text.matchAll(/\{\{value:[a-z]+\}\}/g)){
      const token=match[0],reference=values.get(token),between=text.slice(priorEnd,match.index);
      if(/[\n!?]/.test(between))marketScope=null;
      if(reference?.kind==='market_label'){
        marketScope={path:reference.path.replace(/\.question$/,''),evidenceId:reference.evidenceId};
        priorEnd=match.index+token.length;continue;
      }
      const path=reference?.path??'',scope=/^(events\[\d+\]\.markets\[\d+\])\./.exec(path)?.[1];
      if(marketScope&&reference?.tool==='search_polymarket'&&scope&&(scope!==marketScope.path||reference.evidenceId!==marketScope.evidenceId))return true;
      const source=measureKind(path),claim=measureKind(between);
      const endpoint=source==='price'&&/\b(?:price|series|quote|bid|ask|mid|close)\b[^.!?]{0,50}\b(?:from|to|at|is|was|now)\s*$/i.test(between);
      if(claim&&source!==claim&&!(source==='return'&&claim==='change')&&!endpoint)return true;
      priorEnd=match.index+token.length;
    }
    for(const [token] of text.matchAll(/\{\{value:[a-z]+\}\}/g)){const path=values.get(token)?.path??'';if(!/(?:^|[._])(?:price|bid|ask|mid|close|open|mark)(?:_price)?$/i.test(path))continue;const before=text.slice(0,text.indexOf(token));if(/\b(?:declin(?:e|ed)|chang(?:e|ed)|profits?|earnings|revenue|dividends?|returns?|returned|loss(?:es)?|gain(?:ed|s)?|lost|fell|fall|rose|ris(?:e|en)|decreas(?:e|ed)|increas(?:e|ed)|drop(?:ped)?)\b/i.test(before)&&!/\b(?:price|quote|bid|ask|mid|close)\b[^.!?]{0,40}\b(?:to|at|is|was|now)\s*$/i.test(before))return true;}
    for(const [,token] of text.matchAll(/\b(?:lost|gained|rose|fell|increased|decreased|dropped)\s+(?:by\s+)?(\{\{value:[a-z]+\}\})/gi)){const path=values.get(token)?.path??'';if(/(?:^|\.)price$/i.test(path))return true;}
    for(const [,token,unit] of text.matchAll(/(\{\{value:[a-z]+\}\})\s*(%|percent|per\s*cent|pct|bps|basis\s+points?)/gi)){
      const reference=values.get(token),path=reference?.path??'';
      const saysPercent=/%|percent|per\s*cent|pct/i.test(unit),pathBps=/bps|basis/i.test(path),pathPercent=/pct|percent/i.test(path)||(reference?.tool==='get_deribit_option_ticker'&&/^quote\.(?:mark|bid|ask)_iv$/.test(path));
      if((saysPercent&&!pathPercent)||(!saysPercent&&!pathBps))return true;
    }
    return false;
  }
  function resolve(text){
    if(misused(text))return null;
    let invalid=false;
    const result=text.replace(/\{\{value:([a-z]+)\}\}/g,token=>{const item=values.get(token);if(!item){invalid=true;return '';}return `${item.value} (${item.tool}: ${item.path}${item.evidenceId?`; ${item.evidenceId}`:''})`;});
    if(invalid||result.includes('{{'))return null;
    return result;
  }
  /** Every reference issued this turn, for a claim check or a compact repair context. */
  const list=()=>[...values].map(([token,{value,tool,path}])=>({token,value,tool,path}));
  /** Resolve the tokens it knows and drop unknown ones, with no misuse check: only for text already marked unverified. */
  const resolveLoose=text=>text.replace(/\{\{value:[a-z]+\}\}/g,token=>{const item=values.get(token);return item?`${item.value} (${item.tool}: ${item.path})`:'';}).replace(/\{\{[^{}]*\}\}/g,'');
  return {add,resolve,list,resolveLoose};
}
