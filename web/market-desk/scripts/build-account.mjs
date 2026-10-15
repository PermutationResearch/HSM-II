// Bundles the Privy login surface into a single same-origin ES module so the
// page's script-src 'self' policy can load it. Run after changing account-privy.jsx
// or upgrading @privy-io/react-auth. The bundle is generated and git-ignored (5 MB, over the repo's 2 MB limit);
// the chain image builds it (tools/perps-arb-scanner/deploy/Dockerfile.chain).
import { build } from 'esbuild';
import { statSync } from 'node:fs';
const result = await build({
  entryPoints: ['account-privy.jsx'], outfile: 'account-privy.js', bundle: true, format: 'esm', platform: 'browser', target: ['es2022'],
  minify: true, sourcemap: false, jsx: 'automatic', legalComments: 'none', logLevel: 'warning',
  define: { 'process.env.NODE_ENV': '"production"', global: 'globalThis' },
  metafile: true,
});
const bytes = statSync('account-privy.js').size;
console.log(`account-privy.js: ${(bytes / 1024 / 1024).toFixed(2)} MB, ${Object.keys(result.metafile.inputs).length} modules, ${result.warnings.length} warnings`);
