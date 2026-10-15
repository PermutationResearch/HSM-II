import {V4_POOL_MANAGER} from './swap-legs.mjs';
// Receipts establish token movement, never the reason for it or a fiat payment.
const ADDRESS=/^0x[0-9a-f]{40}$/i,HASH=/^0x[0-9a-f]{64}$/i,WORD=/^0x[0-9a-f]{64}$/i,QUANTITY=/^0x(?:0|[1-9a-f][0-9a-f]*)$/i;
const TRANSFER='0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef';
// Claimed(uint256 indexed id, address indexed account, uint256 amount, uint256): emitted by the
// per-asset claim contracts on chain 4663 right after they transfer the claimed amount.
const CLAIMED='0xd9cb1e2714d65a111c0f20f060176ad657496bd47a3de04ec7c3d4ca232112ac';
const ZERO='0x'+'0'.repeat(40),POOL_MANAGER=V4_POOL_MANAGER.toLowerCase(),TTL=60,MAX_CACHE=150,BATCH=8;
const DISTRIBUTION_NOTE='Receipt shows PoolManager funding an intermediary that forwarded this token to multiple recipients. This establishes a protocol distribution/fee payout, not a purchase or cash payment.';
// A disperse-style push: one sender, many wallets, nobody claimed. Ten is well above any swap or settlement shape.
const AIRDROP_MIN_RECIPIENTS=10;
const AIRDROP_NOTE='Receipt shows one sender pushing this token to many wallets in a single transaction, with no claim by the recipients. Whether it was a promotion, a marketing spray or something else, and whether anything was paid, are not established.';
const CLAIM_NOTE='Receipt shows a claim contract emitting Claimed for this wallet and this exact amount as it transferred the token. What the entitlement was for, who funded it and whether anything was paid are not established.';
const lower=value=>typeof value==='string'?value.toLowerCase():'';
const unknown=note=>({activity:'unknown',activity_evidence:'unavailable',activity_note:note,movement_amount:null,movement_net_amount:null,recipient_count:null});
function topicAddress(value){return WORD.test(value||'')&&/^0x0{24}/i.test(value)?value.slice(0,2)+value.slice(-40).toLowerCase():null;}
function compactReceipt(receipt,tx){
  if(!receipt||receipt instanceof Error||receipt.status!=='0x1'||lower(receipt.transactionHash)!==tx||!HASH.test(receipt.blockHash||'')||!QUANTITY.test(receipt.blockNumber||'')||!Array.isArray(receipt.logs))return null;
  const blockHash=lower(receipt.blockHash),blockNumber=BigInt(receipt.blockNumber),transfers=[],claims=[],seen=new Map(),invalidTokens=new Set();
  for(const log of receipt.logs){
    if(!log||!ADDRESS.test(log.address||''))return null;
    const token=lower(log.address);
    if(lower(log.topics?.[0])===CLAIMED){
      // A claim log only ever adds context; a malformed one is ignored rather than invalidating the token.
      if(lower(log.transactionHash)===tx&&lower(log.blockHash)===blockHash&&Array.isArray(log.topics)&&log.topics.length===3&&/^0x[0-9a-f]{64}(?:[0-9a-f]{64})*$/i.test(log.data||'')){const account=topicAddress(log.topics[2]);if(account)claims.push({contract:token,account,amount:BigInt(log.data.slice(0,66))});}
      continue;
    }
    if(lower(log.topics?.[0])!==TRANSFER)continue;
    if(lower(log.transactionHash)!==tx||lower(log.blockHash)!==blockHash||!QUANTITY.test(log.blockNumber||'')||BigInt(log.blockNumber)!==blockNumber||!QUANTITY.test(log.logIndex||'')||(log.removed!==undefined&&log.removed!==false)||!Array.isArray(log.topics)||log.topics.length!==3||!WORD.test(log.data||'')) {invalidTokens.add(token);continue;}
    const from=topicAddress(log.topics[1]),to=topicAddress(log.topics[2]);
    if(!from||!to){invalidTokens.add(token);continue;}
    const index=BigInt(log.logIndex).toString(),amount=BigInt(log.data),fingerprint=[token,from,to,amount.toString()].join(':');
    if(seen.has(index)){const previous=seen.get(index);if(previous.fingerprint!==fingerprint){invalidTokens.add(token);invalidTokens.add(previous.token);}continue;}
    seen.set(index,{fingerprint,token});
    if(amount>0n&&from!==to)transfers.push({token,from,to,amount});
  }
  return {block_hash:blockHash,block_number:receipt.blockNumber,transfers,claims,invalidTokens};
}
// A distribution is a receipt-local graph, not a blanket contract-transfer
// label: PoolManager must fund one intermediary and that intermediary must
// fan the same token out to at least two recipients.
function distributionEdges(transfers,token){
  const tokenTransfers=transfers.filter(t=>t.token===token),fundedSources=new Set(tokenTransfers
    .filter(t=>t.from===POOL_MANAGER&&t.to!==ZERO&&t.to!==POOL_MANAGER)
    .map(t=>t.to)),edges=new Set();
  for(const source of fundedSources){
    const fanout=tokenTransfers.filter(t=>t.from===source&&t.to!==ZERO&&t.to!==source&&t.to!==POOL_MANAGER);
    const uniqueRecipients=new Set(fanout.map(t=>t.to));
    if(uniqueRecipients.size<2)continue;
    for(const recipient of uniqueRecipients)edges.add(`${source}:${recipient}`);
  }
  return edges;
}
export function createStockActivityClient({rpcBatch,now=()=>Math.floor(Date.now()/1000),signal}={}){
  const cache=new Map();let active=null,closed=false,cursor=0,lastChecked=null,lastError=null;
  const stopped=()=>closed||signal?.aborted;
  function put(tx,entry){cache.delete(tx);cache.set(tx,entry);while(cache.size>MAX_CACHE)cache.delete(cache.keys().next().value);}
  async function run(rows){
    if(stopped()||typeof rpcBatch!=='function')return;
    const candidates=[...new Map(rows.filter(row=>HASH.test(row?.tx||'')).sort((a,b)=>(b.ts||0)-(a.ts||0)).map(row=>[lower(row.tx),row])).keys()];
    if(!candidates.length)return;
    const selected=[],time=now();let inspected=0;
    while(inspected<candidates.length&&selected.length<BATCH){const tx=candidates[(cursor+inspected)%candidates.length];const entry=cache.get(tx);if(!entry||time-entry.checked_at>=TTL)selected.push(tx);inspected++;}
    cursor=(cursor+inspected)%candidates.length;
    if(!selected.length)return;
    let results;
    try{results=await rpcBatch(selected.map(tx=>({method:'eth_getTransactionReceipt',params:[tx]})));lastError=null;}
    catch{results=[];lastError='Receipt lookup unavailable';}
    if(stopped())return;
    lastChecked=now();
    for(let i=0;i<selected.length;i++){const receipt=compactReceipt(results?.[i],selected[i]);put(selected[i],{receipt,checked_at:lastChecked});if(!receipt)lastError='Some transaction receipts could not be verified';}
  }
  function refresh(rows=[]){if(active)return active;if(stopped())return Promise.resolve();active=run(rows).finally(()=>{active=null;});return active;}
  function get(row,issuer){
    if(stopped())return unknown('Receipt verification is stopped.');
    const tx=lower(row?.tx),wallet=lower(row?.wallet),token=lower(row?.token),decimals=issuer?.decimals;
    if(!HASH.test(tx)||!ADDRESS.test(wallet)||wallet===ZERO||!ADDRESS.test(token))return unknown('A valid transaction, wallet and token address are required.');
    if(issuer?.address&&lower(issuer.address)!==token)return unknown('Issuer metadata does not match this token address.');
    if(!Number.isInteger(decimals)||decimals<0||decimals>255)return unknown('Token decimals are unavailable.');
    const entry=cache.get(tx);
    if(!entry)return unknown('Receipt verification pending. Provider buy/sell labels are not proof of a purchase.');
    if(now()-entry.checked_at>=TTL||now()<entry.checked_at)return unknown('Receipt evidence needs a fresh check.');
    const receipt=entry.receipt;
    if(!receipt||receipt.invalidTokens.has(token))return unknown('The transaction receipt or token transfer evidence could not be verified.');
    if(row.block_hash&&lower(row.block_hash)!==receipt.block_hash)return unknown('The row and receipt refer to different blocks.');
    if(row.block_number!=null){try{if(BigInt(row.block_number)!==BigInt(receipt.block_number))return unknown('The row and receipt refer to different blocks.');}catch{return unknown('The row block identifier is invalid.');}}
    const incoming=receipt.transfers.filter(t=>t.token===token&&t.to===wallet),outgoing=receipt.transfers.filter(t=>t.token===token&&t.from===wallet);
    if(!incoming.length&&!outgoing.length)return unknown('No nonzero token movement for this wallet appears in the receipt.');
    const received=incoming.reduce((sum,t)=>sum+t.amount,0n),sent=outgoing.reduce((sum,t)=>sum+t.amount,0n),net=Number(received-sent)/10**decimals;
    const distribution=distributionEdges(receipt.transfers,token),allIncomingDistributed=incoming.length>0&&incoming.every(t=>t.from!==ZERO&&distribution.has(`${t.from}:${t.to}`));
    // Claimed: every incoming transfer came from a contract that emitted Claimed for this wallet and
    // this exact amount in the same receipt. The sender must be the claim contract itself.
    const allIncomingClaimed=incoming.length>0&&incoming.every(t=>t.from!==ZERO&&receipt.claims.some(c=>c.contract===t.from&&c.account===wallet&&c.amount===t.amount));
    // Airdrop: every incoming transfer's sender also pushed this token to at least AIRDROP_MIN_RECIPIENTS
    // distinct wallets in the same receipt. PoolManager-funded fan-outs are Distributed, checked first.
    const recipientsFrom=sender=>new Set(receipt.transfers.filter(t=>t.token===token&&t.from===sender&&t.to!==ZERO).map(t=>t.to)).size;
    const allIncomingFanout=incoming.length>0&&incoming.every(t=>t.from!==ZERO&&t.from!==POOL_MANAGER&&recipientsFrom(t.from)>=AIRDROP_MIN_RECIPIENTS);
    const activity=incoming.length&&outgoing.length?'mixed':incoming.length?(incoming.every(t=>t.from===ZERO)?'mint':allIncomingClaimed?'claimed':allIncomingDistributed?'distributed':allIncomingFanout?'airdrop':'received'):(outgoing.every(t=>t.to===ZERO)?'burn':'sent');
    // Batch context: how many distinct wallets received this token in the same
    // receipt. A 200-recipient delivery reads very differently from a trade,
    // but the count is still only receipt evidence, not purpose.
    const recipientCount=new Set(receipt.transfers.filter(t=>t.token===token&&t.to!==ZERO).map(t=>t.to)).size;
    return {activity,activity_evidence:activity==='distributed'?'receipt-distribution':activity==='claimed'?'receipt-claim':activity==='airdrop'?'receipt-fanout':'receipt-transfer',activity_note:activity==='distributed'?DISTRIBUTION_NOTE:activity==='claimed'?CLAIM_NOTE:activity==='airdrop'?AIRDROP_NOTE:'Token movement verified in a successful receipt. Purchase, payment and transaction finality are not established.',movement_amount:activity==='mixed'?null:Math.abs(net),movement_net_amount:net,recipient_count:recipientCount,block_hash:receipt.block_hash,block_number:receipt.block_number,activity_checked_at:entry.checked_at};
  }
  return {refresh,get,status:()=>({cached:cache.size,refreshing:Boolean(active),closed,last_checked_at:lastChecked,error:lastError}),async close(){closed=true;if(active)await active;cache.clear();}};
}
