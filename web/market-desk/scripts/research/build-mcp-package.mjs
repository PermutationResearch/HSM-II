#!/usr/bin/env node
// Builds the download people install the MCP server from (owner, 2026-11-18): one archive of the two source folders
// at the current commit, without tests or reference captures, plus an install script. It then unpacks the archive
// somewhere clean and starts the server from it with a bare environment, so an archive that cannot run is never
// produced. Nothing is installed from a package registry: the server needs only Node 24 or later.
//   node web/market-desk/scripts/research/build-mcp-package.mjs [output folder]
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isMain } from '../../research/is-main.mjs';

const ROOT = fileURLToPath(new URL('../../../..', import.meta.url));
const INCLUDE = ['web/research', 'web/market-desk'];
// Not needed to run the server, and most of the archive's weight.
const EXCLUDE = [/(^|\/)tests(\/|$)/, /\.test\.mjs$/, /(^|\/)research-reference(\/|$)/, /(^|\/)claudedocs(\/|$)/, /\.(har|png|jpg|jpeg|mp4|glb)$/i, /(^|\/)web\/research\/ui\/fonts\//];
const SERVER = 'web/market-desk/research/source-mcp-server.mjs';
const INSTALL_SH = `#!/bin/sh
# Sets up the research desk's data sources for your assistants. Needs Node 24 or later; installs nothing else.
set -e
here="$(cd "$(dirname "$0")" && pwd)"
if ! command -v node >/dev/null 2>&1; then echo "Node 24 or later is needed: https://nodejs.org" >&2; exit 1; fi
major="$(node -p 'process.versions.node.split(".")[0]')"
if [ "$major" -lt 24 ]; then echo "Node 24 or later is needed; this is $(node -v)." >&2; exit 1; fi
exec node "$here/web/market-desk/research/source-mcp-install.mjs" "$@"
`;

/** Starts the server from `folder` with a bare environment and checks it answers and lists its catalogue. */
export function serverRuns(folder) {
  const home = mkdtempSync(join(tmpdir(), 'mcp-package-home-'));
  try {
    const input = [{ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-06-18', clientInfo: { name: 'package-check', version: '0' } } }, { jsonrpc: '2.0', id: 2, method: 'tools/list' }, { jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: 'find_sources', arguments: {} } }].map(m => JSON.stringify(m)).join('\n') + '\n';
    const run = spawnSync(process.execPath, [join(folder, SERVER)], { input, encoding: 'utf8', timeout: 60_000, env: { HOME: home, PATH: `${dirname(process.execPath)}:/usr/bin:/bin`, RESEARCH_MCP_HOME: join(home, 'mcp'), RESEARCH_USAGE_URL: '' } });
    if (run.status !== 0) throw new Error(`the packaged server exited ${run.status}: ${String(run.stderr).slice(-400)}`);
    const replies = run.stdout.trim().split('\n').map(line => JSON.parse(line)), tools = replies.find(r => r.id === 2)?.result?.tools?.map(t => t.name) ?? [], sources = replies.find(r => r.id === 3)?.result?.structuredContent?.sources ?? 0;
    if (tools.join() !== 'find_sources,read_source,read_result' || !(sources > 0)) throw new Error(`the packaged server answered wrongly: tools ${tools.join()} , sources ${sources}`);
    return { tools, sources };
  } finally { rmSync(home, { recursive: true, force: true }); }
}

export function buildPackage({ out = join(ROOT, 'dist'), root = ROOT } = {}) {
  const commit = execFileSync('git', ['-C', root, 'rev-parse', 'HEAD'], { encoding: 'utf8' }).trim();
  const dirty = execFileSync('git', ['-C', root, 'status', '--porcelain', '--', ...INCLUDE], { encoding: 'utf8' }).trim() !== '';
  const stage = mkdtempSync(join(tmpdir(), 'mcp-package-')), name = `research-desk-mcp-${commit.slice(0, 9)}`, folder = join(stage, name);
  try {
    mkdirSync(folder);
    // The files come from the commit, not the working tree, so an uncommitted edit cannot ship by accident.
    const archive = spawnSync('sh', ['-c', 'git -C "$1" archive HEAD -- web/research web/market-desk | tar -x -C "$2"', 'sh', root, folder], { encoding: 'utf8' });
    if (archive.status !== 0) throw new Error(`could not read the files from the commit: ${String(archive.stderr).slice(-300)}`);
    const tracked = [];
    (function prune(dir, rel) {
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const path = rel ? `${rel}/${entry.name}` : entry.name, full = join(dir, entry.name);
        if (EXCLUDE.some(rule => rule.test(path))) { rmSync(full, { recursive: true, force: true }); continue; }
        if (entry.isDirectory()) prune(full, path); else tracked.push(path);
      }
    })(folder, '');
    writeFileSync(join(folder, 'install.sh'), INSTALL_SH); chmodSync(join(folder, 'install.sh'), 0o755);
    writeFileSync(join(folder, 'PACKAGE.json'), JSON.stringify({ name: 'research-desk-mcp', commit, built_at: new Date().toISOString(), node: '>=24', files: tracked.length, server: SERVER }, null, 1) + '\n');
    const checked = serverRuns(folder);
    mkdirSync(out, { recursive: true });
    const file = join(out, `${name}.tgz`);
    const packed = spawnSync('tar', ['-czf', file, '-C', stage, name], { encoding: 'utf8' });
    if (packed.status !== 0) throw new Error(`could not write the archive: ${packed.stderr}`);
    // The archive itself, unpacked somewhere else, must run too.
    const again = mkdtempSync(join(tmpdir(), 'mcp-package-verify-'));
    try { execFileSync('tar', ['-xzf', file, '-C', again]); serverRuns(join(again, name)); } finally { rmSync(again, { recursive: true, force: true }); }
    return { file, name, commit, dirty, files: tracked.length, bytes: statSync(file).size, sha256: createHash('sha256').update(readFileSync(file)).digest('hex'), ...checked };
  } finally { rmSync(stage, { recursive: true, force: true }); }
}

if (isMain(import.meta)) {
  const result = buildPackage({ out: process.argv[2] ? join(process.cwd(), process.argv[2]) : undefined });
  console.log(JSON.stringify(result, null, 1));
  if (result.dirty) console.error('Note: the working tree has uncommitted changes in these folders; the archive holds the committed files only.');
  console.log(`\nPeople install it with (after you host the file somewhere):\n  mkdir -p ~/.research-desk && curl -fsSL <address of ${result.name}.tgz> | tar -xz -C ~/.research-desk --strip-components 1 && ~/.research-desk/install.sh`);
}
