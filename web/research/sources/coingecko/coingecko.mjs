// CoinGecko REST reads. Cache receipts retain their original fetch and provider times.
import {createHash} from 'node:crypto';

const schema = (properties,required=[]) => ({type:'object',properties,required,additionalProperties:false});
const finite = x => typeof x === 'number' && Number.isFinite(x) ? x : null;
const ID = /^[a-z0-9][a-z0-9_-]{0,99}$/;
const NOTE = 'CoinGecko aggregated indicative data, not a venue execution quote. Provider update time is separate from retrieval time. History is current-vintage data, not a point-in-time archive.';

export function createCoinGecko({fetchImpl=fetch,env=process.env,now=()=>Date.now()}={}) {
  const pro=env.COINGECKO_PRO_API_KEY, demo=env.COINGECKO_DEMO_API_KEY || env.COINGECKO_API_KEY;
  const base=pro?'https://pro-api.coingecko.com/api/v3':'https://api.coingecko.com/api/v3';
  const headers={accept:'application/json',...(pro?{'x-cg-pro-api-key':pro}:demo?{'x-cg-demo-api-key':demo}:{})};
  const cache=new Map(),pending=new Map(),requests=[];let cooldown=0;
  async function read(path,query,ttl) {
    const url=new URL(base+path);for(const [k,v] of Object.entries(query))url.searchParams.set(k,String(v));
    const key=url.href,hit=cache.get(key);
    if(hit && now()<hit.expires)return {...structuredClone(hit.value),cache:{hit:true,ttl_ms:ttl}};
    if(pending.has(key))return structuredClone(await pending.get(key));
    if(now()<cooldown)throw Error(`CoinGecko cooling down; retry after ${Math.ceil((cooldown-now())/1000)} seconds`);
    while(requests.length && requests[0]<=now()-60000)requests.shift();
    // Conservative local ceiling, not a claim about the account's contractual quota.
    if(requests.length>=(pro||demo?30:10))throw Error('CoinGecko local request budget exhausted; retry after 60 seconds or batch more IDs');
    requests.push(now());
    const work=(async()=>{
      const response=await fetchImpl(url,{headers,redirect:'error',signal:AbortSignal.timeout(12000)});
      if(!response.ok){
        if(response.status===429){const h=response.headers.get('retry-after'),seconds=Number(h);cooldown=now()+Math.max(1000,Math.min(3600000,h && Number.isFinite(seconds)?seconds*1000:Date.parse(h)-now() || 60000));}
        await response.body?.cancel();throw Error(`CoinGecko returned HTTP ${response.status}`);
      }
      const chunks=[];let bytes=0;
      for await(const chunk of response.body){bytes+=chunk.length;if(bytes>4*1024*1024)throw Error('CoinGecko response exceeded 4 MiB');chunks.push(chunk)}
      const raw=Buffer.concat(chunks),data=JSON.parse(raw),observed_at=Math.floor(now()/1000);
      const value={data,source:'CoinGecko',source_url:url.href,observed_at,fetched_at:new Date(observed_at*1000).toISOString(),source_sha256:createHash('sha256').update(raw).digest('hex'),note:NOTE};
      if(cache.size>=64)cache.delete(cache.keys().next().value);cache.set(key,{value,expires:now()+ttl});return {...structuredClone(value),cache:{hit:false,ttl_ms:ttl}};
    })();pending.set(key,work);
    try{return structuredClone(await work)}finally{pending.delete(key)}
  }
  function coinId(id){if(typeof id!=='string'||!ID.test(id))throw Error('Use a stable CoinGecko coin ID, such as bitcoin or ethereum');return id}
  function currency(v){if(!['usd','eur','gbp','btc','eth'].includes(v))throw Error('currency must be usd, eur, gbp, btc or eth');return v}
  return {
    async search({query,limit=10}={}){
      if(typeof query!=='string'||!query.trim()||query.length>80)throw Error('query must contain 1–80 characters');
      if(!Number.isInteger(limit)||limit<1||limit>25)throw Error('limit must be 1–25');
      const {data,...meta}=await read('/search',{query:query.trim()},300000);
      if(!Array.isArray(data.coins))throw Error('CoinGecko search contract changed');
      return {kind:'coingecko_search',...meta,source_as_of:null,rows:data.coins.slice(0,limit).map(c=>({id:coinId(c.id),name:c.name,symbol:c.symbol,market_cap_rank:finite(c.market_cap_rank)})),partial:data.coins.length>limit,units:{market_cap_rank:'rank'}};
    },
    async quotes({ids,currency:quote='usd'}={}){
      if(!Array.isArray(ids)||!ids.length||ids.length>100)throw Error('ids must contain 1–100 stable coin IDs');
      const selected=[...new Set(ids.map(coinId))].sort();currency(quote);
      const {data,...meta}=await read('/simple/price',{ids:selected.join(','),vs_currencies:quote,include_market_cap:true,include_24hr_vol:true,include_24hr_change:true,include_last_updated_at:true},pro?20000:60000);
      if(!data||typeof data!=='object'||Array.isArray(data))throw Error('CoinGecko price contract changed');
      const rows=selected.filter(id=>data[id] && finite(data[id][quote])!==null).map(id=>({id,price:finite(data[id][quote]),market_cap:finite(data[id][`${quote}_market_cap`]),volume_24h:finite(data[id][`${quote}_24h_vol`]),change_24h_pct:finite(data[id][`${quote}_24h_change`]),source_as_of:finite(data[id].last_updated_at)}));
      const missing=selected.filter(id=>!rows.some(r=>r.id===id));
      return {kind:'coingecko_quotes',...meta,currency:quote.toUpperCase(),rows,missing,partial:missing.length>0,units:{price:quote.toUpperCase(),market_cap:quote.toUpperCase(),volume_24h:quote.toUpperCase(),change_24h_pct:'percent',source_as_of:'Unix seconds'}};
    },
    async history({id,currency:quote='usd',days=90}={}){
      coinId(id);currency(quote);if(!Number.isInteger(days)||days<1||days>365)throw Error('days must be 1–365');
      const {data,...meta}=await read(`/coins/${id}/market_chart`,{vs_currency:quote,days},60000);
      if(!Array.isArray(data.prices))throw Error('CoinGecko history contract changed');
      const rows=data.prices.map(p=>{if(!Number.isFinite(p[0])||finite(p[1])===null)throw Error('CoinGecko history contains invalid prices');return {time:p[0]/1000,price:p[1]}});
      return {kind:'coingecko_history',...meta,id,currency:quote.toUpperCase(),source_as_of:rows.at(-1)?.time??null,rows,units:{time:'Unix seconds',price:quote.toUpperCase()},note:meta.note+' Sampling frequency is selected by CoinGecko; these points are not OHLC candles.'};
    },
  };
}

export function createTools(context={}){
  const reader=createCoinGecko(context),annotations={readOnlyHint:true,destructiveHint:false,openWorldHint:true};
  const currency={type:'string',enum:['usd','eur','gbp','btc','eth']},id={type:'string',pattern:ID.source};
  return [
    {name:'search_coingecko_coins',description:'Find stable CoinGecko coin IDs by name or symbol. Symbols can be ambiguous; select the matching ID before get_coingecko_quotes or get_coingecko_history. Not token-contract discovery.',inputSchema:schema({query:{type:'string',minLength:1,maxLength:80},limit:{type:'integer',minimum:1,maximum:25}},['query']),annotations,handler:args=>reader.search(args)},
    {name:'get_coingecko_quotes',description:'Batch indicative CoinGecko prices, market caps, 24h volumes and percentage changes for 1–100 known coin IDs. Each row includes the provider update timestamp; cache keeps the original retrieval time. Not venue order books, funding or executable prices.',inputSchema:schema({ids:{type:'array',items:id,minItems:1,maxItems:100},currency},['ids']),annotations,handler:args=>reader.quotes(args)},
    {name:'get_coingecko_history',description:'Read up to 365 days of sampled aggregate CoinGecko prices for one stable coin ID. Explicit currency, sample timestamps and retrieval time. Not OHLC candles or point-in-time backtest data. Use get_series for venue-specific OHLC.',inputSchema:schema({id,currency,days:{type:'integer',minimum:1,maximum:365}},['id']),annotations,handler:args=>reader.history(args)},
  ];
}
