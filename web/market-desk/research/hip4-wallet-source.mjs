import { readFile, stat } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { pathToFileURL } from 'node:url';
import { zstdDecompressSync } from 'node:zlib';
import { compareWalletSignals } from './hip4-wallet-study.mjs';

// Paths are operator-configured; the model never selects a local path.
export async function studyHip4WalletShard({path, readerPath, market, coin, revision, split}) {
  if (!path || !readerPath) throw Error('HIP-4 wallet shard and Parquet reader are not configured');
  if (!Number.isSafeInteger(market) || market < 0 || !/^#\d+$/.test(coin || '') || !/^[a-f0-9]{40}$/.test(revision || '') || !Number.isSafeInteger(split)) throw Error('Provide exact market, coin, pinned revision and split timestamp in milliseconds');
  const info=await stat(path); if (!info.isFile() || info.size > 32*1024*1024) throw Error('Shard must be a regular file at most 32 MiB');
  const reader=await import(pathToFileURL(readerPath).href), bytes=await readFile(path), file=await reader.asyncBufferFromFile(path);
  const fills=await reader.parquetReadObjects({file,columns:['market_id','coin','timestamp','dir','crossed','price','address'],compressors:{ZSTD:zstdDecompressSync}});
  const rows=fills.filter(r=>r.market_id===market && r.coin===coin && r.crossed===true && ['Buy','Sell'].includes(r.dir)).map(r=>({at:r.timestamp instanceof Date ? r.timestamp.getTime() : NaN,wallet:r.address,side:r.dir.toLowerCase(),price:r.price}));
  if (!rows.length) throw Error('No eligible taker trades for the exact contract');
  return {...compareWalletSignals(rows,{split}),provenance:{market_id:market,coin,revision,shard_sha256:createHash('sha256').update(bytes).digest('hex'),source:'Ironflow (ironflow.sh); verify the pinned revision and its license independently',raw_shard_rows:fills.length}};
}
