// Python belongs to the host; this source only validates and calls its injected read-only capability.
const SYMBOL=/^[A-Z0-9^][A-Z0-9.=^-]{0,14}$/;
const date=value=>{if(typeof value!=='string'||!/^\d{4}-\d{2}-\d{2}$/.test(value)||!Number.isFinite(Date.parse(value))||new Date(value).toISOString().slice(0,10)!==value)throw Error('Dates must be valid YYYY-MM-DD');return value};
export function createYfinance({yfinanceRead,now=()=>Date.now()}={}){
  return {async read({symbols,interval='1d',days=365,start,end}={}){
    if(!Array.isArray(symbols)||!symbols.length||symbols.length>8)throw Error('symbols must contain 1–8 Yahoo tickers');
    const selected=[...new Set(symbols.map(s=>{const v=String(s).trim().toUpperCase();if(!SYMBOL.test(v))throw Error('Invalid Yahoo ticker');return v}))].sort();
    if(!['1h','1d','1wk'].includes(interval))throw Error('interval must be 1h, 1d or 1wk');
    if(!Number.isInteger(days)||days<1||days>3650)throw Error('days must be 1–3650; use explicit start/end for older history');
    const finish=end===undefined?new Date(now()+86400000).toISOString().slice(0,10):date(end);
    const begin=start===undefined?new Date(now()-days*86400000).toISOString().slice(0,10):date(start);
    if(begin>=finish||begin<'1970-01-01'||Date.parse(finish)>now()+2*86400000)throw Error('Invalid or future date window');
    if(interval==='1h' && Date.parse(begin)<now()-729*86400000)throw Error('Yahoo hourly history is limited to the recent 729 days');
    if(typeof yfinanceRead!=='function')throw Error('This host has no yfinance worker configured; get_series provides Yahoo chart history');
    return yfinanceRead({symbols:selected,interval,start:begin,end:finish});
  }};
}
export function createTools(context={}){
  const reader=createYfinance(context);
  return [{name:'get_yfinance_market_data',description:'Explicit yfinance/Yahoo Finance batch research: read price bars and timestamped quote metadata for 1–8 stocks, ETFs or indexes. Use start/end for long windows (end exclusive), otherwise days. OHLC and dividend-adjusted close are separate. Not live exchange execution quotes, filings, news, fundamentals or a stock screener. For ordinary single-asset series/studies use get_series.',inputSchema:{type:'object',properties:{symbols:{type:'array',items:{type:'string',pattern:SYMBOL.source},minItems:1,maxItems:8},interval:{type:'string',enum:['1h','1d','1wk']},days:{type:'integer',minimum:1,maximum:3650},start:{type:'string',pattern:'^\\d{4}-\\d{2}-\\d{2}$'},end:{type:'string',pattern:'^\\d{4}-\\d{2}-\\d{2}$'}},required:['symbols'],additionalProperties:false},annotations:{readOnlyHint:true,destructiveHint:false,openWorldHint:true},handler:args=>reader.read(args)}];
}
