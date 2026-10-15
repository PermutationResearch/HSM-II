import {authenticatedIssuer} from './official-stocks.mjs';
const ADDRESS=/^0x[0-9a-f]{40}$/i, HASH=/^0x[0-9a-f]{64}$/i;
const positive=value=>typeof value==='number'&&Number.isFinite(value)&&value>=0?value:null;
const ACTIVITIES={buy:'Buy',sell:'Sell',received:'Received',claimed:'Claimed',airdrop:'Airdrop',distributed:'Distributed',sent:'Sent',mixed:'Transfer in / out',mint:'Mint received',burn:'Burned',unknown:'Unverified'};
export function composeStockTape({fills=[],issuers=[],source='local',now=Math.floor(Date.now()/1000),stale=true,fetchedAt=null,error=null,limit=100,activityFor=()=>null}={}) {
  const reference=source==='reference';
  const known=new Map(issuers.filter(entry=>authenticatedIssuer(entry.address,entry,now)).map(entry=>[entry.address,entry]));
  const unique=new Map();
  for(const fill of fills) {
    const token=String(fill?.token||'').toLowerCase(),issuer=known.get(token);
    if(!issuer || fill.origin!==(reference?'rhtrenches-public':'live-rpc') || !['buy','sell'].includes(fill.side)
      || !HASH.test(fill.tx||'') || !Number.isFinite(fill.ts) || fill.ts<=0 || fill.ts>now+60 || fill.id==null)continue;
    const id=String(fill.id);
    if(unique.has(id))continue;
    const verifiedTrade=!reference&&fill.pool_verified===true&&fill.wallet_settlement_verified===true
      &&fill.wallet_source==='tx-sender'&&ADDRESS.test(fill.wallet||'')&&['safe','finalized'].includes(fill.canonicality);
    const evidence=verifiedTrade?{activity:fill.side,activity_evidence:'verified-swap',activity_note:'Confirmed supported-pool swap with both wallet settlement legs verified.',movement_amount:positive(fill.amount)}:activityFor(fill,issuer);
    const activity=verifiedTrade?fill.side:['received','claimed','airdrop','distributed','sent','mixed','mint','burn'].includes(evidence?.activity)?evidence.activity:'unknown';
    const movementAmount=positive(evidence?.movement_amount),sourceAmount=positive(fill.amount);
    const amountMismatch=!verifiedTrade&&movementAmount!==null&&(sourceAmount===null||Math.abs(movementAmount-sourceAmount)>Math.max(1e-18,movementAmount*1e-8));
    unique.set(id,{id,token,symbol:issuer.symbol,name:issuer.name,ts:fill.ts,tx:fill.tx.toLowerCase(),side:verifiedTrade?fill.side:null,
      activity,activity_label:ACTIVITIES[activity],activity_evidence:evidence?.activity_evidence||'unavailable',
      activity_note:(evidence?.activity_note||'Awaiting receipt evidence. A source buy/sell label alone does not establish a trade.')+(amountMismatch?' Source quantity differs from the receipt; its total value is withheld.':''),
      movement_amount:movementAmount,
      recipient_count:!verifiedTrade&&Number.isInteger(evidence?.recipient_count)&&evidence.recipient_count>=0?evidence.recipient_count:null,
      reported_side:reference?fill.side:null,
      value_basis:verifiedTrade?'observed_trade':reference?'source_estimate':'unverified_estimate',
      price_usd:positive(fill.price),amount:sourceAmount,usd:amountMismatch||activity==='mixed'?null:positive(fill.usd),
      wallet:ADDRESS.test(fill.wallet||'')?fill.wallet.toLowerCase():null,
      handle:reference&&typeof fill.handle==='string'?fill.handle.slice(0,100):null,
      origin:fill.origin,canonicality:reference?'external':fill.canonicality||'unconfirmed',
      pool_verified:!reference&&fill.pool_verified===true,
      flags:reference?[...(fill.flags||[]),...(fill.provider_labels||[])].filter(v=>typeof v==='string').slice(0,20):[],
    });
  }
  // limit=Infinity returns every admitted row: the server's pulse collector must see all of them, not the display page.
  const ordered=[...unique.values()].sort((a,b)=>b.ts-a.ts||a.id.localeCompare(b.id));
  const rows=limit===Infinity?ordered:ordered.slice(0,Math.max(1,Math.min(200,limit)));
  return {schema:'stock-tape/v1',chain_id:4663,source:reference?'reference':'local',source_name:reference?'rhtrenches.com · tracked traders':'Local chain observations',
    generated_at:now,fetched_at:fetchedAt,stale:Boolean(stale),error,rows,total_rows:ordered.length,
    newest_trade_at:rows[0]?.ts??null,
    note:'Official stock contracts only; incomplete activity coverage. Buy/Sell requires a confirmed pool swap and verified wallet settlement. Received/Sent proves token movement; Claimed means a claim contract emitted Claimed for that wallet and amount; Airdrop means one sender pushed the token to many wallets with no claim; Distributed identifies a PoolManager-funded multi-recipient protocol payout. None proves payment or purchase intent. '+(reference?'Dollar values and trader names are source estimates/attributions from rhtrenches.com.':'Unverified values are estimates, not proof of spending.'),
  };
}
