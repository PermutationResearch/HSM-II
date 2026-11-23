#!/usr/bin/env node
// A deliberately local, size-bounded Parquet intake. Writes no files.
import {readFile,stat} from 'node:fs/promises';
import {pathToFileURL} from 'node:url';
import {zstdDecompressSync} from 'node:zlib';
import {outcomeMinuteDataset,combineOutcomeDatasets,sha256} from './ironflow-outcomes-dataset.mjs';
const [filePath,marketText,coin,revision,readerPath,...rest]=process.argv.slice(2);
if (!filePath || !/^\d+$/.test(marketText||'') || !/^#[0-9]+$/.test(coin||'') || !revision || !readerPath || rest.length>15) {
  console.error('Usage: node ironflow-outcomes-cli.mjs <parquet-file> <market-id> <contract-coin> <40-character-revision> <hyparquet-node-module-path> [additional-parquet-files...]');
  process.exitCode=2;
} else {
  try {
    const reader=await import(pathToFileURL(readerPath).href);
    const datasets=[];
    for(const path of [filePath,...rest]) {
      const info=await stat(path);if(!info.isFile()||info.size>32*1024*1024)throw Error('Choose regular Parquet shards no larger than 32 MiB each');
      const file=await reader.asyncBufferFromFile(path);
      const fills=await reader.parquetReadObjects({file,columns:['market_id','coin','timestamp','dir','crossed','price','notional_usd'],compressors:{ZSTD:zstdDecompressSync}});
      datasets.push(outcomeMinuteDataset(fills,{marketId:Number(marketText),coin,revision,shardSha256:sha256(await readFile(path))}));
    }
    const dataset=datasets.length===1?datasets[0]:combineOutcomeDatasets(datasets);
    process.stdout.write(JSON.stringify(dataset)+'\n');
  } catch (error) { console.error(`Ironflow intake failed: ${error.message}`);process.exitCode=1; }
}
