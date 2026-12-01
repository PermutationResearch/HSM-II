// Resolve the selected outcome from this chat's recorded search, then journal the read.
async function openPolymarketEvidence({chatMemory,activeChats,tool,thread_id,token_id},kind) {
  if(typeof token_id!=='string'||!/^[0-9]{1,78}$/.test(token_id))throw Error('Invalid outcome token');
  if(!chatMemory.list({activeIds:activeChats}).threads.some(thread=>thread.id===thread_id))throw Error('Conversation not found');
  if(activeChats.has(thread_id))throw Error('Wait for the current research request to finish');
  const memory=chatMemory.open(thread_id);let selected;
  for(const row of [...memory.log].reverse()){
    if(row.kind!=='tool')continue;
    let record;try{record=JSON.parse(row.text)}catch{continue}
    if(record.name!=='search_polymarket')continue;
    for(const event of record.payload?.events||[])for(const market of event.markets||[])for(const outcome of market.outcomes||[])if(outcome.token_id===token_id)selected={question:market.question,outcome:outcome.label,observed_at:record.payload.observed_at};
    if(selected)break;
  }
  if(!selected)throw Error('Outcome token was not found in this conversation’s market evidence');
  const args=kind==='book'?{token_id}:{token_id,interval:'1w'},before=memory.log.length,result=await tool.handler(args);if(result?.token_id!==token_id)throw Error('Provider result does not match the selected outcome');
  if(activeChats.has(thread_id)||memory.log.length!==before)throw Error('Conversation changed while loading; retry the history');
  const data={...result,market_question:selected.question,outcome_label:selected.outcome,...(Number.isSafeInteger(selected.observed_at)&&selected.observed_at>=0?{market_identity_observed_at:selected.observed_at}:{})},question=`Show ${selected.outcome} ${kind==='book'?'order book':'price history'}: ${selected.question}`,name=kind==='book'?'get_polymarket_book':'get_polymarket_price_history',answer=kind==='book'?'Here is the recorded outcome order-book snapshot.':'Here is the recorded outcome-price history.';
  memory.append([{kind:'user',text:question},{kind:'tool',text:JSON.stringify({name,args,payload:data})},{kind:'talk',text:answer}]);
  return {question,data};
}

export const openPolymarketHistory=args=>openPolymarketEvidence(args,'history');
// The answer hover card's price line (2026-11-08): a week of hourly prices for one outcome, read only. Unlike the two
// actions here it records nothing in the conversation, and it gives up after timeoutMs so a slow provider never holds a card.
const withinDeadline=(work,timeoutMs)=>{let timer;return Promise.race([work,new Promise((_,reject)=>{timer=setTimeout(()=>reject(Error('Price history timed out')),timeoutMs)})]).finally(()=>clearTimeout(timer))};
const lineRows=rows=>(Array.isArray(rows)?rows:[]).filter(r=>Number.isSafeInteger(r?.time)&&Number.isFinite(r?.price)&&r.price>=0&&r.price<=1).map(r=>({time:r.time,price:r.price})),weekRows=rows=>lineRows(rows).slice(-168);
const thinned=(rows,max=168)=>rows.length<=max?rows:Array.from({length:max},(_,i)=>rows[Math.round(i*(rows.length-1)/(max-1))]);
export async function hoverLine({tool,token_id,timeoutMs=5000}){
  if(typeof token_id!=='string'||!/^[0-9]{1,78}$/.test(token_id))throw Error('Invalid outcome token');
  if(!tool)throw Error('Price history is unavailable');
  const result=await withinDeadline(tool.handler({token_id,interval:'1w'}),timeoutMs);
  if(result?.token_id!==token_id)throw Error('Provider result does not match the selected outcome');
  return {token_id,source:result.source,interval:'1w',observed_at:result.observed_at,rows:weekRows(result.rows)};
}
// The same card for a Kalshi market (2026-11-09): a week of hourly closes from get_kalshi_history, read only, by ticker.
// A market opened within the day has one hourly close at most, so it gets its last day by the minute instead, thinned
// to the week line's 168 points with the first and latest kept. One deadline covers both reads.
export async function kalshiHoverLine({tool,ticker,timeoutMs=5000}){
  const t=typeof ticker==='string'?ticker.trim().toUpperCase():'';
  if(!/^[A-Z0-9][A-Z0-9._-]{1,80}$/.test(t))throw Error('Invalid Kalshi ticker');
  if(!tool)throw Error('Price history is unavailable');
  const read=async args=>{const result=await tool.handler({ticker:t,...args});if(result?.ticker!==t)throw Error('Provider result does not match the selected market');return result};
  const both=async()=>{const week=await read({interval:'1h',days:7}),hourly=weekRows(week.rows);if(hourly.length>=2)return {result:week,interval:'1w',rows:hourly};
    const day=await read({interval:'1m',days:1}),minutes=thinned(lineRows(day.rows));return minutes.length>=2?{result:day,interval:'1d',rows:minutes}:{result:week,interval:'1w',rows:hourly}};
  const {result,interval,rows}=await withinDeadline(both(),timeoutMs);
  return {ticker:t,source:result.source,interval,observed_at:result.observed_at,rows};
}
export const openPolymarketBook=args=>openPolymarketEvidence(args,'book');
