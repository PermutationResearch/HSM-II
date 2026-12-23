// Compatibility command; build-time tooling lives outside the runtime core.
import { fileURLToPath } from 'node:url';
import { buildSourceIndex } from '../scripts/build-source-index.mjs';
export { readManifests, renderIndex } from '../scripts/build-source-index.mjs';
if (process.argv[1] === fileURLToPath(import.meta.url)) console.log(buildSourceIndex({check:process.argv.includes('--check')}));
