import { readFileSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const repo = resolve(dirname(new URL(import.meta.url).pathname), '../../..');
const proof = JSON.parse(readFileSync(join(repo, 'tasks/session-integration-recovery-01a134ae/legacy-profile/proof/private-implementation.json')));
const checkout = proof.candidate;
const out = dirname(checkout);
const git = (...args) => execFileSync('git', ['-C', checkout, ...args], { encoding: 'utf8' }).trim();
if (git('rev-parse', 'HEAD') !== proof.canonical_base_commit || git('write-tree') !== proof.source_tree || git('diff', '--name-only')) throw new Error('candidate source changed');
const { migrations, migrationDelta } = await import(pathToFileURL(join(checkout, 'scripts/company-os-integrate.mjs')));
const names = git('ls-tree', '-r', '--name-only', proof.canonical_base_commit, '--', 'migrations').split('\n').filter(name => name.endsWith('.sql'));
const baseline = names.map(path => ({
  version: BigInt(path.split('/').at(-1).split('__')[0]).toString(),
  name: path.split('/').at(-1),
  checksum: createHash('sha384').update(execFileSync('git', ['-C', checkout, 'show', `${proof.canonical_base_commit}:${path}`])).digest('hex'),
})).sort((a, b) => BigInt(a.version) < BigInt(b.version) ? -1 : 1);
const selected = migrations(join(checkout, 'migrations'));
const added = migrationDelta(baseline, selected);
if (baseline.length !== 542 || selected.length !== 544 || added.length !== 2 || added.map(row => row.version).join(',') !== '20261013110000,20261013120000') throw new Error('unexpected phase-two canonical migration delta');
const manifest = {
  schema: 'hsm.integration_candidate.v1', status: 'prepared', source: repo,
  base: proof.canonical_base_commit, picks: [], tree: proof.source_tree,
  baseline, migrations: selected, added,
  preparation_method: 'separate phase-two candidate derived from the previously verified local integration commit; baseline bytes checked against exact commit objects',
  publication_evidence: 'private candidate only; no remote publication or operating cutover',
};
writeFileSync(join(out, 'candidate.json'), `${JSON.stringify(manifest, null, 2)}\n`, { mode: 0o600, flag: 'wx' });
console.log(JSON.stringify({ tree: proof.source_tree, baseline: baseline.length, selected: selected.length, added: added.map(row => row.name), manifest: join(out, 'candidate.json') }));
