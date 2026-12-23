import {readFileSync,existsSync} from 'node:fs';
import {isAbsolute} from 'node:path';

// The catalog is operator-controlled; a chat may choose a coin but never a filesystem path.
export function walletMakerCatalog(path) {
  if(!path||!existsSync(path))return [];
  const data=JSON.parse(readFileSync(path,'utf8'));
  if(data?.schema!=='hip4-wallet-maker-catalog/v1'||!Array.isArray(data.markets)||data.markets.length>50)throw Error('Invalid wallet maker market catalog');
  const seen=new Set();
  return data.markets.map(m=>{
    if(!/^#[0-9]+$/.test(m?.coin||'')||seen.has(m.coin)||typeof m.label!=='string'||!m.label||m.label.length>120||!Number.isSafeInteger(m.split)||!isAbsolute(m.recording||'')||!Array.isArray(m.shards)||m.shards.length<1||m.shards.length>16||m.shards.some(p=>typeof p!=='string'||!isAbsolute(p)))throw Error('Invalid wallet maker market catalog entry');
    seen.add(m.coin);return m;
  });
}
export function listWalletMakerMarkets(path){return {kind:'hip4_wallet_maker_markets',markets:walletMakerCatalog(path).map(({coin,label,split})=>({coin,label,suggested_split:split})),note:'Configured retrospective recordings, not live markets or proof of data completeness. Inspect replay coverage and simulation assumptions.'};}
export function selectWalletMakerMarket(path,coin){const m=walletMakerCatalog(path).find(x=>x.coin===coin);if(!m)throw Error('Market is not in the configured wallet maker catalog');return m;}
