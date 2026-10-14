import { build } from 'esbuild';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
const dir = fileURLToPath(new URL('.', import.meta.url));
await mkdir(new URL('./dist/', import.meta.url), { recursive: true });
const app = await build({ absWorkingDir: dir, entryPoints: ['src/app.mjs'], bundle: true, write: false, format: 'esm', platform: 'browser' });
const script = app.outputFiles[0].text.replace(/<\/script/gi, '<\\/script');
await writeFile(new URL('./dist/app.html', import.meta.url), `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><style>body{font:14px system-ui;color:var(--color-text-primary,inherit);background:var(--color-background-primary,transparent);padding:20px;margin:0}main{max-width:900px;margin:auto}section{border:1px solid var(--color-border-secondary,#8885);border-radius:12px;padding:16px;margin:16px 0}h1{font-size:24px}h2{font-size:18px}pre{white-space:pre-wrap;overflow-wrap:anywhere;max-height:350px;overflow:auto}button,input{font:inherit;padding:10px;border-radius:8px;border:1px solid #8888;background:transparent;color:inherit;margin:6px}label{display:block}button:disabled{opacity:.5}</style></head><body><main aria-live="polite">Connecting to Company OS…</main><script type="module">${script}</script></body></html>`);
await build({ absWorkingDir: dir, entryPoints: ['src/server.mjs'], outfile: 'dist/server.js', bundle: true, format: 'esm', platform: 'node', packages: 'bundle', banner: { js: 'import { createRequire as __createRequire } from "node:module"; const require = __createRequire(import.meta.url);' } });
