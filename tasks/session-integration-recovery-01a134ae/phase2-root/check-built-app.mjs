import { readFileSync, lstatSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { join, resolve } from 'node:path';

const receipt = JSON.parse(readFileSync(resolve(process.argv[2])));
const checkout = resolve(process.cwd());
const git = (...args) => execFileSync('git', args, { cwd: checkout, encoding: 'utf8' }).trim();
const digest = path => createHash('sha256').update(readFileSync(path)).digest('hex');
if (receipt.schema !== 'hsm.legacy493.actual_app_build.v1' || receipt.exit_code !== 0 || receipt.source_tree !== git('write-tree') || git('diff', '--name-only')) throw new Error('actual build receipt does not match frozen source');
const binary = resolve(receipt.binary);
if (!lstatSync(binary).isFile() || lstatSync(binary).isSymbolicLink() || digest(binary) !== receipt.binary_sha256) throw new Error('compiled backend differs from actual build receipt');
const rows = readFileSync(receipt.actual_cargo_stdout, 'utf8').split('\n').flatMap(line => { try { return [JSON.parse(line)]; } catch { return []; } });
if (!rows.some(row => row.reason === 'compiler-artifact' && row.target?.name === 'hsm_console' && row.executable === binary) || !rows.some(row => row.reason === 'build-finished' && row.success === true)) throw new Error('actual successful Cargo output is missing');
const consoleBuild = receipt.console;
if (consoleBuild.exit_code !== 0 || !readFileSync(consoleBuild.log).length || consoleBuild.source_subtree !== git('rev-parse', `${receipt.source_tree}:web/company-console`) || consoleBuild.source_subtree !== git('rev-parse', `${consoleBuild.source_tree}:web/company-console`)) throw new Error('production Console source compatibility is unproven');
for (const required of ['.next/BUILD_ID', '.next/build-manifest.json', '.next/prerender-manifest.json']) {
  if (!Object.hasOwn(consoleBuild.production_files_sha256, required)) throw new Error('required Console build artifact is missing');
}
for (const [path, pin] of Object.entries(consoleBuild.production_files_sha256)) {
  if (!path.startsWith('.next/') || path.includes('..') || path.includes('\\') || !/^[a-f0-9]{64}$/.test(pin) || digest(join(consoleBuild.dir, path)) !== pin) throw new Error('production Console artifact changed');
}
if (readFileSync(join(consoleBuild.dir, '.next/BUILD_ID'), 'utf8').trim() !== consoleBuild.build_id) throw new Error('production Console BUILD_ID changed');
console.log(JSON.stringify({ status: 'actual_full_build_and_console_compatibility_attested', tree: receipt.source_tree, backend_sha256: receipt.binary_sha256, console_subtree: consoleBuild.source_subtree, historical_console_build_reused: true, operating_rollout: false }));
