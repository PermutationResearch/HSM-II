// Export the existing site discovery catalog; presence is not a live connection.
import { REFERENCE_DIR } from './reference-files.mjs';
import { build } from '../../../integrations/company-os-chatgpt/node_modules/esbuild/lib/main.js';
import { writeFile } from 'node:fs/promises';
const entry=new URL('../../company-console/app/lib/financial-connectors.ts',import.meta.url);
const result=await build({entryPoints:[entry.pathname],bundle:true,write:false,format:'esm',platform:'node'});
const module=await import('data:text/javascript;base64,'+Buffer.from(result.outputFiles[0].text).toString('base64'));
const rows=module.FINANCIAL_CONNECTORS.map(({id,name,category,kind,availability,access,description,documentation,repositoryPath,tags,reviewedAt})=>({id,name,category,kind,availability,access,description,documentation,repositoryPath,tags,reviewedAt}));
await writeFile(new URL('financial-connectors-reference.json',REFERENCE_DIR),JSON.stringify({schema:'financial-connectors-reference/v1',source:'Company Console discovery catalog; not evidence of a live connection',rows},null,2)+'\n');
console.log(`Exported ${rows.length} connector descriptions`);
