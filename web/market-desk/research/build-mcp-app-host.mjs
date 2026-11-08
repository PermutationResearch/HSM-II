import {build} from '../../../integrations/company-os-chatgpt/node_modules/esbuild/lib/main.js';
import {fileURLToPath} from 'node:url';
const root=fileURLToPath(new URL('.',import.meta.url));
await build({absWorkingDir:root,entryPoints:['mcp-app-host.mjs'],outfile:'mcp-app-host.bundle.js',bundle:true,format:'iife',platform:'browser',nodePaths:[fileURLToPath(new URL('../../../integrations/company-os-chatgpt/node_modules/',import.meta.url))],minify:true});
