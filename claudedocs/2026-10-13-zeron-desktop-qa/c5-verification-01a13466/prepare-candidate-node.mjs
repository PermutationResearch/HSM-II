#!/usr/bin/env node
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { cp, readFile, lstat, realpath, readdir, mkdir, writeFile, access } from 'node:fs/promises';
import { isAbsolute, join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';
const [candidateInput, receiptInput, ...flags] = process.argv.slice(2);
assert.ok(candidateInput && receiptInput && isAbsolute(candidateInput) && isAbsolute(receiptInput), 'usage: node helper ABS_CANDIDATE ABS_RECEIPT [--desktop]');
assert.ok(flags.every(flag => flag === '--desktop'));
const candidate = await realpath(candidateInput);
assert.ok(candidate.startsWith('/private/tmp/zeron-private-') || candidate === '/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout', 'only explicitly owned private integration source/candidate accepted');
const original = '/Users/cno/hyper-stigmergic-morphogenesisII';
const services = ['company-os-mcp-server', ...(flags.includes('--desktop') ? ['company-os-desktop-mcp-server'] : [])];
const results = [];
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const run = (argv, cwd) => {
  const result = spawnSync(argv[0], argv.slice(1), { cwd, env: { PATH: '/usr/local/bin:/usr/bin:/bin', HOME: '/private/tmp', HSM_COMPANY_OS_IGNORE_ENV_FILES: '1' }, encoding: 'utf8', timeout: 120000, maxBuffer: 1024 * 1024 });
  assert.equal(result.status, 0, `${argv[0]}: ${result.error?.message ?? ''}${result.stderr ?? ''}`);
  return (result.stdout ?? '') + (result.stderr ?? '');
};
for (const service of services) {
  const destination = join(candidate, 'services', service);
  const source = join(original, 'services', service);
  const lockedBytes = await readFile(join(destination, 'package-lock.json'));
  const locked = JSON.parse(lockedBytes);
  const originalLock = JSON.parse(await readFile(join(source, 'package-lock.json')));
  for (const [path, pkg] of Object.entries(locked.packages)) {
    if (!path) continue;
    assert.deepEqual({ version: originalLock.packages[path]?.version, integrity: originalLock.packages[path]?.integrity }, { version: pkg.version, integrity: pkg.integrity }, `local dependency lock drift at ${service}/${path}`);
    const selected = (choices, value) => !choices || ((!choices.some(choice => !choice.startsWith('!')) || choices.includes(value)) && !choices.includes(`!${value}`));
    const excludedPlatform = !selected(pkg.os, process.platform) || !selected(pkg.cpu, process.arch);
    if (pkg.optional && excludedPlatform) continue;
    const installed = JSON.parse(await readFile(join(source, path, 'package.json')));
    assert.equal(installed.version, pkg.version, `installed dependency version drift ${service}/${path}`);
  }
  const sourceModules = await realpath(join(source, 'node_modules'));
  const destinationModules = join(destination, 'node_modules');
  try { await lstat(destinationModules); throw new Error(`refusing to replace existing candidate modules: ${destinationModules}`); }
  catch (error) { if (error.code !== 'ENOENT') throw error; }
  // A macOS clone copies each file independently with APFS COW; no hardlinks or
  // runtime symlinks back to the shared source. It performs no package install.
  run(['/bin/cp', '-cR', sourceModules, destinationModules], destination);
  const listing = [];
  async function digestTree(directory, prefix = '') {
    for (const entry of (await readdir(directory)).sort()) {
      const relative = prefix ? `${prefix}/${entry}` : entry;
      const file = join(directory, entry); const info = await lstat(file);
      if (info.isDirectory()) await digestTree(file, relative);
      else if (info.isSymbolicLink()) {
        const target = await realpath(file);
        assert.ok(target.startsWith(`${destinationModules}/`), `dependency symlink escapes candidate ${relative}`);
        listing.push(`${relative}\0link\0${target.slice(destinationModules.length)}\n`);
      } else if (info.isFile()) listing.push(`${relative}\0${hash(await readFile(file))}\n`);
      else throw new Error(`unsupported dependency file ${relative}`);
    }
  }
  await digestTree(destinationModules);
  const compiler = join(destinationModules, 'typescript/bin/tsc');
  await access(compiler);
  const buildOutput = run(['/usr/local/bin/node', compiler, '--project', join(destination, 'tsconfig.json')], destination);
  if (service === 'company-os-mcp-server') run(['/usr/local/bin/node', join(destination, 'scripts/copy-runtime-assets.mjs')], destination);
  await access(join(destination, 'dist/mcp-server.js'));
  const adapter = service === 'company-os-mcp-server' ? JSON.parse(await readFile(join(destinationModules, 'pi-mcp-adapter/package.json'))).version : undefined;
  if (adapter) { assert.equal(adapter, '2.5.4'); await access(join(destinationModules, 'pi-mcp-adapter/index.ts')); }
  results.push({ service, source: sourceModules, destination: destinationModules, lock_sha256: hash(lockedBytes), dependency_tree_sha256: hash(listing.join('')), files: listing.length, pi_mcp_adapter: adapter, build_output: buildOutput, dist_mcp_sha256: hash(await readFile(join(destination, 'dist/mcp-server.js'))) });
}
await mkdir(resolve(receiptInput, '..'), { recursive: true, mode: 0o700 });
const report = { schema: 'hsm.private_candidate_node_preparation.v1', candidate, no_network: true, package_install: false, hardlinks: false, services: results };
await writeFile(receiptInput, JSON.stringify(report, null, 2) + '\n', { mode: 0o600 });
console.log(JSON.stringify(report, null, 2));
