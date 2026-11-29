#!/usr/bin/env node
// Read one exact-contract Ironflow shard locally; no wallet addresses are emitted.
import { readFile, stat } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { pathToFileURL } from 'node:url';
import { zstdDecompressSync } from 'node:zlib';
import { compareWalletSignals } from './hip4-wallet-study.mjs';

const [path, market, coin, revision, readerPath, splitText] = process.argv.slice(2);
try {
  if (!path || !/^\d+$/.test(market || '') || !/^#\d+$/.test(coin || '') || !/^[a-f0-9]{40}$/.test(revision || '') || !readerPath || !/^\d+$/.test(splitText || '')) throw Error('Usage: node hip4-wallet-study-cli.mjs SHARD MARKET_ID COIN REVISION HYPARQUET_NODE_MODULE SPLIT_EPOCH_MS');
  const info = await stat(path); if (!info.isFile() || info.size > 32*1024*1024) throw Error('Shard must be a regular file at most 32 MiB');
  const reader = await import(pathToFileURL(readerPath).href), bytes = await readFile(path), file = await reader.asyncBufferFromFile(path);
  const fills = await reader.parquetReadObjects({file, columns:['market_id','coin','timestamp','dir','crossed','price','address'], compressors:{ZSTD:zstdDecompressSync}});
  const rows = fills.filter(r => r.market_id === Number(market) && r.coin === coin && r.crossed === true && ['Buy','Sell'].includes(r.dir)).map(r => ({at:r.timestamp instanceof Date ? r.timestamp.getTime() : NaN,wallet:r.address,side:r.dir.toLowerCase(),price:r.price}));
  const result = compareWalletSignals(rows, {split:Number(splitText)});
  console.log(JSON.stringify({...result,provenance:{market_id:Number(market),coin,revision,shard_sha256:createHash('sha256').update(bytes).digest('hex'),source:'Ironflow (ironflow.sh); check the license of the pinned revision',raw_shard_rows:fills.length}}));
} catch (error) { console.error(`HIP-4 wallet study failed: ${error.message}`); process.exitCode=1; }
