// Read-only public market data, never signed orders or private accounts.
// Reuse before refetch (brief §14): Polymarket's market metadata (Gamma) for two minutes and its hourly price history for
// five; books and everything else for 15 s. A reused answer keeps the observed_at of the read that fetched it.
const MAX_BYTES=2_000_000, TTL=15_000, ttlFor=key=>key.startsWith('https://gamma-api.polymarket.com/')?120_000:key.startsWith('https://clob.polymarket.com/prices-history')?300_000:TTL;
export function createMarketData({fetchImpl=fetch,now=()=>Date.now(),optimizedFallback=true}={}) {
  const cache=new Map(),inflight=new Map();
  async function get(url,{fresh=false}={}) {
    const key=String(url),old=cache.get(key);if(!fresh&&old&&now()-old.at<ttlFor(key))return old.value;
    if(!fresh&&inflight.has(key))return inflight.get(key);
    const pending=(async()=>{
      const response=await fetchImpl(key,{headers:{accept:'application/json'},signal:AbortSignal.timeout(8000)});
      if(!response.ok)throw new Error(`Provider returned HTTP ${response.status}`);
      const reader=response.body?.getReader();if(!reader)throw new Error('Provider returned an empty response');
      const chunks=[];let size=0;
      try {while(true){const {done,value}=await reader.read();if(done)break;size+=value.byteLength;if(size>MAX_BYTES){await reader.cancel();throw new Error('Provider response exceeded the size limit');}chunks.push(value);}} finally {reader.releaseLock();}
      const bytes=new Uint8Array(size);let offset=0;for(const chunk of chunks){bytes.set(chunk,offset);offset+=chunk.byteLength;}
      const value={data:JSON.parse(new TextDecoder().decode(bytes)),observed_at:Math.floor(now()/1000)};cache.set(key,{at:now(),value});if(cache.size>128)cache.delete(cache.keys().next().value);return value;
    })();if(fresh)return pending;inflight.set(key,pending);try{return await pending;}finally{inflight.delete(key);}
  }
  const numeric=value=>{if(value===null||value===undefined||typeof value==='boolean'||(typeof value==='string'&&!value.trim()))return null;const n=Number(value);return Number.isFinite(n)?n:null;};
  const parseList=value=>{try{const result=typeof value==='string'?JSON.parse(value):value;return Array.isArray(result)?result:[];}catch{return [];}};
  async function searchPolymarket({query,limit=5,status='active'}) {
    if(typeof query!=='string'||!query.trim()||query.length>120)throw new Error('A search query of 1–120 characters is required');
    if(!Number.isInteger(limit)||limit<1||limit>10)throw new Error('Limit must be 1–10');
    if(!['active','all'].includes(status))throw new Error('Status must be active or all');
    const url=new URL('https://gamma-api.polymarket.com/public-search');url.searchParams.set('q',query.trim());url.searchParams.set('limit_per_type',String(limit));if(status==='active')url.searchParams.set('events_status','active');
    let result,optimized=false,reduced=false,missing=0;
    try{result=await get(url);}catch(error){
      if(!optimizedFallback||error.message!=='Provider response exceeded the size limit')throw error;
      optimized=true;url.searchParams.set('optimized','true');
      try{result=await get(url);}catch(retry){if(retry.message!=='Provider response exceeded the size limit'||limit===1)throw retry;url.searchParams.set('limit_per_type','1');reduced=true;result=await get(url);}
    }
    const {data,observed_at}=result;
    const selected=(Array.isArray(data.events)?data.events:[]).filter(event=>!optimized||status==='all'||event.closed===false).slice(0,limit).map(event=>({...event,markets:(Array.isArray(event.markets)?event.markets:[]).filter(m=>status==='all'||m.closed===false).slice(0,8)}));
    if(optimized){
      const all=selected.flatMap(event=>event.markets.map((market,index)=>({event,market,index}))),tasks=all.slice(0,16);missing+=all.length-tasks.length;let next=0;
      await Promise.all(Array.from({length:Math.min(4,tasks.length)},async()=>{while(next<tasks.length){const {event,market,index}=tasks[next++];let detail=null;
        if(typeof market.slug==='string'&&market.slug){try{const u=new URL('https://gamma-api.polymarket.com/markets');u.searchParams.set('slug',market.slug);u.searchParams.set('limit','1');const response=await get(u);const match=Array.isArray(response.data)?response.data.find(m=>m.slug===market.slug):null;if(match)detail={...match,_detail_observed_at:response.observed_at};}catch{/* Optimized facts remain available with missing details disclosed. */}}
        if(detail)event.markets[index]=detail;else missing++;
      }}));
    }
    const events=selected.map(event=>({title:String(event.title||'Untitled').slice(0,250),slug:typeof event.slug==='string'?event.slug:null,markets:event.markets.map(m=>{const labels=parseList(m.outcomes),prices=parseList(m.outcomePrices),tokens=parseList(m.clobTokenIds);return {question:String(m.question||'Market').slice(0,300),closed:Boolean(m.closed),...(optimized?{observed_at:m._detail_observed_at??observed_at}:{}),end_date:typeof m.endDate==='string'?m.endDate:null,liquidity:numeric(m.liquidityNum??m.liquidity),best_bid:numeric(m.bestBid),best_ask:numeric(m.bestAsk),spread:(numeric(m.bestBid)!==null&&numeric(m.bestAsk)!==null&&numeric(m.bestAsk)>=numeric(m.bestBid))?numeric(m.bestAsk)-numeric(m.bestBid):null,resolution_rules:typeof m.description==='string'?m.description.slice(0,3000):null,resolution_source:typeof m.resolutionSource==='string'?m.resolutionSource.slice(0,500):null,outcomes:labels.slice(0,10).map((label,i)=>{const price=numeric(prices[i]);return {label:String(label).slice(0,100),price:price!==null&&price>=0&&price<=1?price:null,token_id:tokens.length===labels.length&&typeof tokens[i]==='string'&&/^[0-9]{1,78}$/.test(tokens[i])?tokens[i]:null};})};})}));
    const note=['Indicative market prices, not guaranteed executable quotes or calibrated probabilities.',optimized?'Oversized search used optimized results and up to 16 separate bounded market-detail reads; market timestamps show each read.':null,reduced?'Search was reduced to one provider result because the optimized response was oversized.':null,missing?`${missing} market${missing===1?'':'s'} had details unavailable; token IDs and rules may be missing.`:null].filter(Boolean).join(' ');
    return {kind:'polymarket',source:'Polymarket Gamma',query:query.trim(),observed_at,status,events,note};
  }
  async function polymarketHistory({token_id,interval='1w'}) {
    if(typeof token_id!=='string'||!/^[0-9]{1,78}$/.test(token_id))throw new Error('Use a numeric Polymarket outcome token ID');
    if(!['1d','1w','1m','3m','1y','max'].includes(interval))throw new Error('Use a supported history interval');
    const url=new URL('https://clob.polymarket.com/prices-history');url.searchParams.set('market',token_id);url.searchParams.set('interval',interval);url.searchParams.set('fidelity','60');
    const {data,observed_at}=await get(url);if(!Array.isArray(data?.history))throw new Error('Provider returned invalid price history');
    const rows=data.history.map(row=>({time:numeric(row?.t),price:numeric(row?.p)})).filter(row=>Number.isSafeInteger(row.time)&&row.time>=0&&row.price!==null&&row.price>=0&&row.price<=1).sort((a,b)=>a.time-b.time);
    return {kind:'polymarket_history',source:'Polymarket CLOB price history',token_id,interval,fidelity_minutes:60,observed_at,excluded_invalid:data.history.length-rows.length,truncated:Math.max(0,rows.length-1000),rows:rows.slice(-1000),note:'Provider-reported historical outcome prices, not guaranteed executable quotes or fills. Historical publication times and revisions are not established.'};
  }
  async function polymarketBook({token_id,fresh=false}) {
    if(typeof token_id!=='string'||!/^\d{1,78}$/.test(token_id))throw new Error('Use a numeric Polymarket outcome token ID');
    const url=new URL('https://clob.polymarket.com/book');url.searchParams.set('token_id',token_id);const {data,observed_at}=await get(url,{fresh});
    if(data?.asset_id!==token_id)throw new Error('Order book token does not match the requested outcome');
    if(!Array.isArray(data.bids)||!Array.isArray(data.asks))throw new Error('Provider returned an invalid order book');
    const levels=(items,side)=>items.map(row=>({price:numeric(row?.price),size:numeric(row?.size)})).filter(row=>row.price!==null&&row.price>=0&&row.price<=1&&row.size!==null&&row.size>0).sort((a,b)=>side==='bid'?b.price-a.price:a.price-b.price).slice(0,5);
    const bids=levels(data.bids,'bid'),asks=levels(data.asks,'ask'),best_bid=bids[0]?.price??null,best_ask=asks[0]?.price??null,valid=best_bid!==null&&best_ask!==null&&best_bid<=best_ask;
    return {kind:'polymarket_book',source:'Polymarket CLOB order book',token_id,market:typeof data.market==='string'?data.market:null,observed_at,provider_timestamp:typeof data.timestamp==='string'?data.timestamp:null,bids,asks,best_bid,best_ask,midpoint:valid?(best_bid+best_ask)/2:null,spread:valid?best_ask-best_bid:null,note:'Displayed public liquidity at retrieval, not a guaranteed executable quote or fill. Provider timestamp is retained as reported; no unit is assumed.'};
  }
  async function backpackBook({symbol}) {
    if(typeof symbol!=='string'||!/^[A-Z0-9_.-]{2,40}$/.test(symbol))throw new Error('Use a valid uppercase Backpack market symbol');
    const url=new URL('https://api.backpack.exchange/api/v1/depth');url.searchParams.set('symbol',symbol);url.searchParams.set('limit','5');const {data,observed_at}=await get(url);
    const levels=value=>(Array.isArray(value)?value:[]).slice(0,5).map(row=>[Number(row?.[0]),Number(row?.[1])]).filter(([price,size])=>Number.isFinite(price)&&price>0&&Number.isFinite(size)&&size>0);
    const bids=levels(data.bids).sort((a,b)=>b[0]-a[0]),asks=levels(data.asks).sort((a,b)=>a[0]-b[0]);
    return {kind:'backpack_book',source:'Backpack public depth',symbol,observed_at,provider_sequence:data.lastUpdateId??null,best_bid:bids[0]?.[0]??null,best_ask:asks[0]?.[0]??null,bids,asks,note:'Public snapshot, not a guaranteed fill; quote size and staleness matter.'};
  }
  async function meteoraPool({address}) {
    if(typeof address!=='string'||!/^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(address))throw new Error('Use a valid Solana pool address');
    const {data,observed_at}=await get(new URL(`https://dlmm.datapi.meteora.ag/pools/${address}`));
    if(!data||typeof data!=='object'||data.address!==address)throw new Error('Meteora response does not match the requested pool');
    const token=value=>({address:typeof value?.address==='string'?value.address:null,symbol:typeof value?.symbol==='string'?value.symbol.slice(0,40):null});
    return {kind:'meteora_pool',source:'Meteora DLMM Data API',observed_at,pool:{address,name:typeof data.name==='string'?data.name.slice(0,120):null,token_x:token(data.token_x),token_y:token(data.token_y),current_price:numeric(data.current_price),tvl:numeric(data.tvl),volume_24h:numeric(data.volume?.['24h']),dynamic_fee_pct:numeric(data.dynamic_fee_pct)},note:'Provider-indexed snapshot, not an executable quote or guaranteed fill. Provider publication time, metric units and historical revisions are not established by this response.'};
  }
  async function coinMetricsDefinitions({metrics}) {
    if(!Array.isArray(metrics)||!metrics.length||metrics.length>4||new Set(metrics).size!==metrics.length||metrics.some(id=>typeof id!=='string'||!/^[A-Za-z][A-Za-z0-9]{0,40}$/.test(id)))throw new Error('Provide 1–4 distinct Coin Metrics IDs');
    const url=new URL('https://community-api.coinmetrics.io/v4/reference-data/asset-metrics');url.searchParams.set('metrics',metrics.join(','));url.searchParams.set('page_size','100');
    const {data,observed_at}=await get(url);if(!Array.isArray(data?.data))throw new Error('Provider returned invalid metric definitions');
    const byId=new Map();for(const item of data.data){if(!metrics.includes(item?.metric)||byId.has(item.metric))continue;const field=(value,max)=>typeof value==='string'?value.slice(0,max):null;let docs_url=null;try{const parsed=new URL(item.docs_url);if(parsed.protocol==='https:'&&parsed.hostname==='docs.coinmetrics.io')docs_url=parsed.href;}catch{}byId.set(item.metric,{id:item.metric,name:field(item.full_name,200),description:field(item.description,2500),unit:field(item.unit,120),category:field(item.category,120),docs_url});}
    return {kind:'coinmetrics_definitions',source:'Coin Metrics Community API',observed_at,rows:metrics.filter(id=>byId.has(id)).map(id=>byId.get(id)),missing:metrics.filter(id=>!byId.has(id)),provider_has_more:Boolean(data.next_page_token||data.next_page_url),note:'Definitions do not establish availability for an asset; check the asset catalog. Units marked Varies are provider-defined. Community data is non-commercial and historical publication times are not established.'};
  }
  async function coinMetricsCatalog({asset,query='',offset=0,limit=30}) {
    if(typeof asset!=='string'||!/^[a-z0-9]{2,12}$/.test(asset))throw new Error('Use a lowercase Coin Metrics asset ID');
    if(typeof query!=='string'||query.length>100||!Number.isSafeInteger(offset)||offset<0||!Number.isSafeInteger(limit)||limit<1||limit>100)throw new Error('Use a query up to 100 characters, nonnegative offset and limit 1–100');
    const url=new URL('https://community-api.coinmetrics.io/v4/catalog-v2/asset-metrics');url.searchParams.set('assets',asset);url.searchParams.set('page_size','100');
    const {data,observed_at}=await get(url);if(!Array.isArray(data?.data)||data.data.some(item=>item?.asset!==asset||!Array.isArray(item.metrics)))throw new Error('Provider catalog does not match the requested asset');
    const entries=data.data.flatMap(item=>item.metrics).filter(item=>typeof item?.metric==='string'&&/^[A-Za-z][A-Za-z0-9]{0,40}$/.test(item.metric)&&Array.isArray(item.frequencies)).map(item=>({id:item.metric,frequencies:item.frequencies.filter(f=>typeof f?.frequency==='string'&&f.frequency.length<=30).map(f=>({frequency:f.frequency,min_time:typeof f.min_time==='string'?f.min_time:null,max_time:typeof f.max_time==='string'?f.max_time:null,community:typeof f.community==='boolean'?f.community:null}))})).filter(item=>item.id.toLowerCase().includes(query.trim().toLowerCase())).sort((a,b)=>a.id.localeCompare(b.id));
    return {kind:'coinmetrics_catalog',source:'Coin Metrics Community API',asset,observed_at,query,total:entries.length,offset,rows:entries.slice(offset,offset+limit),next_offset:offset+limit<entries.length?offset+limit:null,provider_has_more:Boolean(data.next_page_token||data.next_page_url),note:'Provider-reported catalog coverage is not a guarantee of complete observations or historical publication time. Community data has non-commercial licensing restrictions.'};
  }
  async function coinMetrics({asset,metrics,limit=30,start_time}) {
    if(typeof asset!=='string'||!/^[a-z0-9]{2,12}$/.test(asset))throw new Error('Use a lowercase Coin Metrics asset ID');
    if(!Array.isArray(metrics)||!metrics.length||metrics.length>4||metrics.some(m=>typeof m!=='string'||!/^[A-Za-z][A-Za-z0-9]{0,40}$/.test(m)))throw new Error('Provide 1–4 Coin Metrics metric IDs');
    if(!Number.isInteger(limit)||limit<1||limit>5000)throw new Error('Limit must be 1–5000');
    if(start_time!==undefined&&(typeof start_time!=='string'||!/^\d{4}-\d{2}-\d{2}$/.test(start_time)))throw new Error('Use a YYYY-MM-DD start date');
    const url=new URL('https://community-api.coinmetrics.io/v4/timeseries/asset-metrics');url.searchParams.set('assets',asset);url.searchParams.set('metrics',metrics.join(','));url.searchParams.set('frequency','1d');url.searchParams.set('page_size',String(limit));if(start_time)url.searchParams.set('start_time',start_time);
    const {data,observed_at}=await get(url);if(!Array.isArray(data?.data))throw new Error('Provider returned an invalid metric history');if(data.data.some(row=>!row||row.asset!==asset))throw new Error('Provider metric history does not match the requested asset');return {kind:'coinmetrics',source:'Coin Metrics Community API',asset,observed_at,metrics,presentation_hints:{already_displayed:'one chart per metric (up to three)',note:'The charts are on screen; cite rows instead of drawing them again.'},row_count:Math.min(data.data.length,limit),rows:data.data.slice(0,limit).map(row=>({time:row.time,values:Object.fromEntries(metrics.map(id=>{return [id,numeric(row[id])];}))})),has_more:Boolean(data.next_page_token),note:'Community data has non-commercial licensing restrictions; source timestamps are not historical publication timestamps. Coverage varies by asset and metric.'};
  }
  async function chainTvl({chain,limit=30}) {
    if(typeof chain!=='string'||!['Solana','Ethereum','BSC','Robinhood'].includes(chain))throw new Error('Use a supported chain');
    if(!Number.isInteger(limit)||limit<1||limit>100)throw new Error('Limit must be 1–100');
    const url=new URL(`https://api.llama.fi/v2/historicalChainTvl/${chain}`),{data,observed_at}=await get(url);
    if(!Array.isArray(data))throw new Error('Provider returned an invalid TVL series');
    return {kind:'chain_tvl',source:'DefiLlama',chain,observed_at,rows:data.slice(-limit).map(row=>({time:numeric(row.date),tvl_usd:numeric(row.tvl)})),note:'Daily chain TVL is distinct from asset market capitalization; historical publication times and revisions are not established.'};
  }
  return {searchPolymarket,polymarketHistory,polymarketBook,backpackBook,meteoraPool,coinMetricsDefinitions,coinMetricsCatalog,coinMetrics,chainTvl};
}
