import {build} from '../../../integrations/company-os-chatgpt/node_modules/esbuild/lib/main.js';
import {fileURLToPath} from 'node:url';
// Builds the client registry in the research package (web/research/core/json-runtime/).
const root=fileURLToPath(new URL('../../research/core/json-runtime/',import.meta.url));
await build({absWorkingDir:root,entryPoints:['research-registry.mjs'],outfile:'research-registry.bundle.js',bundle:true,format:'iife',platform:'browser',minify:true,define:{'process.env.NODE_ENV':'"development"'},loader:{'.css':'text'}});
