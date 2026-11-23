// Public Meteora DLMM Data API. Read-only indexed pool data, not executable quotes or LP returns.
import { createHash } from 'node:crypto';

const BASE = 'https://dlmm.datapi.meteora.ag';
const ADDRESS = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;
const number = value => (typeof value === 'number' || (typeof value === 'string' && value.trim() !== '')) && Number.isFinite(Number(value)) && Number(value) >= 0 ? Number(value) : null;
const integer = (value, min, max, name) => { if (!Number.isSafeInteger(value) || value < min || value > max) throw Error(`${name} must be an integer from ${min} to ${max}`); return value; };
const schema = (properties, required = []) => ({type:'object', properties, required, additionalProperties:false});
const NOTE = 'Meteora indexed DLMM pools only. The API spec does not establish units for TVL, volume or fee amounts. They are provider values, not executable liquidity, USD-verified measurements or net LP profit. The API supplies no observation timestamp for these pool metrics; fetched_at is retrieval time, not quote time. APR/APY are omitted because their annualization is not established. No wallet connection or transactions.';

function pool(row) {
  if (!row || !ADDRESS.test(row.address ?? '') || typeof row.name !== 'string') throw Error('Meteora pool identity is missing or malformed');
  return {
    pool_address:row.address, pair:row.name,
    token_x_mint:row.token_x?.address ?? null, token_y_mint:row.token_y?.address ?? null,
    token_x_symbol:row.token_x?.symbol ?? null, token_y_symbol:row.token_y?.symbol ?? null,
    tvl:number(row.tvl), volume_24h:number(row.volume?.['24h']), fees_24h:number(row.fees?.['24h']),
    base_fee_pct:number(row.pool_config?.base_fee_pct), bin_step:number(row.pool_config?.bin_step),
    provider_blacklisted:typeof row.is_blacklisted === 'boolean' ? row.is_blacklisted : null,
  };
}

export function createMeteora({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function read(path, query = {}) {
    const url = new URL(path, BASE);
    for (const [key,value] of Object.entries(query)) url.searchParams.set(key, String(value));
    const response = await fetchImpl(url, {headers:{accept:'application/json'}, redirect:'error', signal:AbortSignal.timeout(12000)});
    if (!response.ok) throw Error(`Meteora returned HTTP ${response.status}`);
    const chunks = []; let bytes = 0;
    for await (const chunk of response.body) { bytes += chunk.length; if (bytes > 1024 * 1024) { await response.body.cancel?.().catch(() => {}); throw Error('Meteora response exceeded 1 MiB; no result accepted'); } chunks.push(chunk); }
    const raw = Buffer.concat(chunks).toString('utf8'), data = JSON.parse(raw), fetched_at = new Date(now()).toISOString();
    return {data, meta:{source:'Meteora DLMM Data API', source_url:url.href, fetched_at, observed_at:Math.floor(Date.parse(fetched_at)/1000), source_as_of:null, metric_units:'provider units not independently established', source_sha256:createHash('sha256').update(raw).digest('hex'), note:NOTE}};
  }
  return {
    async search({ query = '', page = 1, limit = 10, sort = 'tvl' } = {}) {
      if (typeof query !== 'string' || query.length > 120) throw Error('query must be at most 120 characters');
      integer(page,1,10000,'page'); integer(limit,1,25,'limit');
      if (!['tvl','volume_24h'].includes(sort)) throw Error('sort must be tvl or volume_24h');
      const {data,meta} = await read('/pools',{query, page, page_size:limit, sort_by:`${sort}:desc`, filter_by:'is_blacklisted=false'});
      if (!Array.isArray(data.data) || data.data.length > limit || data.current_page !== page || data.page_size !== limit || !Number.isSafeInteger(data.total) || data.total < 0 || !Number.isSafeInteger(data.pages) || data.pages < 0) throw Error('Meteora pagination contract changed; no result accepted');
      const rows = data.data.map(pool);
      return {kind:'meteora_pools', ...meta, rows, total_matching_pools:data.total, page, page_size:limit, pages:data.pages, next_page:page < data.pages ? page+1 : null, partial:page < data.pages || page > 1, coverage:'One ranked page of matching DLMM pools; not a protocol-wide total.', filters:{query,sort,exclude_provider_blacklisted:true}};
    },
    async pool({ address } = {}) {
      if (typeof address !== 'string' || !ADDRESS.test(address)) throw Error('address must be a base58 Solana pool address');
      const {data,meta} = await read(`/pools/${address}`);
      if (data?.address !== address) throw Error('Meteora returned a different pool address');
      return {kind:'meteora_pool', ...meta, rows:[pool(data)], pool:{address:data.address,name:data.name,token_x:{address:data.token_x?.address ?? null,symbol:data.token_x?.symbol ?? null},token_y:{address:data.token_y?.address ?? null,symbol:data.token_y?.symbol ?? null},current_price:number(data.current_price),tvl:number(data.tvl),volume_24h:number(data.volume?.['24h']),dynamic_fee_pct:number(data.dynamic_fee_pct)}};
    },
  };
}

export function createTools(context = {}) {
  const reader = createMeteora(context);
  const annotations = {readOnlyHint:true, destructiveHint:false, openWorldHint:true};
  return [
    {name:'search_meteora_pools', description:'Search public Meteora DLMM pools on Solana by token, pair name or address. Returns one ranked page of pool addresses, provider TVL, 24-hour volume and fees (amount units unverified), base fee percent and retrieval time. No source quote timestamp, APR/APY, net LP return or executable quote. For an exact pool use get_meteora_dlmm_pool.', inputSchema:schema({query:{type:'string',maxLength:120},page:{type:'integer',minimum:1,maximum:10000},limit:{type:'integer',minimum:1,maximum:25},sort:{type:'string',enum:['tvl','volume_24h']}}), annotations, handler:args=>reader.search(args)},
    {name:'get_meteora_dlmm_pool', description:'Read one exact Meteora DLMM pool address found by search_meteora_pools: token mints, provider TVL, 24-hour volume and fees (amount units unverified), base fee percent and retrieval time. Indexed public data; quote time is unknown. Pool fees are not net LP profit. No wallet or orders.', inputSchema:schema({address:{type:'string',pattern:ADDRESS.source}},['address']), annotations, handler:args=>reader.pool(args)},
  ];
}
