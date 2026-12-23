// Compare table encodings against the same recorded market rows and deterministic answers.
import {readFileSync,writeFileSync} from 'node:fs';
import {codexStreamingModelCall} from '../models/streaming-models.mjs';
import {compactTable} from '../core/json-runtime/compact-table.mjs';
const [input,output]=process.argv.slice(2);if(!input||!output)throw new Error('Usage: node compact-replay.mjs FIXTURES OUTPUT');
const cases=JSON.parse(readFileSync(input,'utf8')),results=[];
for(const c of cases)for(const format of ['json','compact']){
 const table=format==='json'?JSON.stringify(c.rows):compactTable(c.rows);if(!table)throw new Error(`Unsupported table ${c.id}`);
 const usage=[];try{const response=await codexStreamingModelCall({tools:[],messages:[{role:'user',content:`The following rows are recorded public market observations. ${c.question} Reply with only the requested number.\n${table}`}]},{effort:'low',onUsage:u=>usage.push(u),signal:AbortSignal.timeout(90000)});
 const answer=response.content.trim(),value=Number(answer),correct=Number.isFinite(value)&&value===c.expected;
 const wrongColumn=!correct&&c.other_columns.some(x=>x===value);results.push({id:c.id,format,evidence_id:c.evidence_id,correct,wrong_column:wrongColumn,answer,model:usage.at(-1)?.model??null,input_tokens:usage.at(-1)?.input_tokens??null,output_tokens:usage.at(-1)?.output_tokens??null,table_bytes:Buffer.byteLength(table)});
 }catch(e){results.push({id:c.id,format,error:String(e.message)})}
 console.log(JSON.stringify(results.at(-1)));
}
writeFileSync(output,JSON.stringify({schema:'compact-replay/v1',note:'Same recorded rows, questions and configured Codex provider; one run per format. Input counts include provider context.',results},null,2),{mode:0o600});
