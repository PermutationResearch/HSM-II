import {build} from '../../../../integrations/company-os-chatgpt/node_modules/esbuild/lib/main.js';
import {fileURLToPath} from 'node:url';
const root=fileURLToPath(new URL('.',import.meta.url));
await build({absWorkingDir:root,entryPoints:['research-registry.mjs'],outfile:'research-registry.bundle.js',bundle:true,format:'iife',platform:'browser',minify:true,define:{'process.env.NODE_ENV':'"development"'},loader:{'.css':'text'}});
