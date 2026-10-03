import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync, cpSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { tmpdir } from 'node:os';
import { createHash } from 'node:crypto';

const verifier = process.env.PROVENANCE_VERIFIER || resolve('infrastructure/docker/verify-migration-release.sh');
const canonical = 'https://github.com/PermutationResearch/HSM-II.git';
function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'migration-release-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const published = join(root, 'published');
  const input = join(root, 'input');
  mkdirSync(join(published, 'migrations'), { recursive: true });
  const git = (...args) => execFileSync('git', ['-C', published, ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
  git('init', '--quiet', '--initial-branch=main');
  git('config', 'user.email', 'release-test@example.invalid');
  git('config', 'user.name', 'Release test');
  const filename = '20260101000000__a.sql';
  const sql = 'select 1;\n';
  writeFileSync(join(published, 'migrations', filename), sql);
  git('add', '.'); git('commit', '--quiet', '-m', 'published release');
  const commit = git('rev-parse', 'HEAD');
  cpSync(join(published, 'migrations'), input, { recursive: true });
  const manifest = join(root, 'manifest');
  const verify = (ref = commit) => spawnSync('sh', [verifier, ref, input, manifest], {
    encoding: 'utf8',
    // Exercise real Git fetch/ancestry/blob checks against an isolated remote.
    // Only the nondeterministic network endpoint is redirected for this test.
    env: { ...process.env, GIT_CONFIG_COUNT: '1', GIT_CONFIG_KEY_0: `url.${published}.insteadOf`, GIT_CONFIG_VALUE_0: canonical },
  });
  return { root, published, input, filename, sql, commit, manifest, git, verify };
}

test('published release emits commit and exact SQLx SHA384 checksum without a source checkout', t => {
  const f = fixture(t);
  const result = f.verify();
  assert.equal(result.status, 0, result.stderr);
  const manifest = readFileSync(f.manifest, 'utf8');
  assert.ok(manifest.includes(`release_commit\t${f.commit}\n`));
  assert.ok(manifest.includes(`published_main\t${f.commit}\n`));
  assert.ok(manifest.includes(`migration\t20260101000000\t${f.filename}\t${createHash('sha384').update(f.sql).digest('hex')}\n`));
});

test('unpublished commit cannot attest a release', t => {
  const f = fixture(t);
  f.git('checkout', '--quiet', '-b', 'unpublished');
  writeFileSync(join(f.published, 'migrations', f.filename), 'select 2;');
  f.git('add', '.'); f.git('commit', '--quiet', '-m', 'unpublished');
  const result = f.verify(f.git('rev-parse', 'HEAD'));
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /not published/);
});

for (const change of ['modified', 'extra', 'deleted']) {
  test(`${change} build migration is refused`, t => {
    const f = fixture(t);
    if (change === 'modified') writeFileSync(join(f.input, f.filename), 'select 2;');
    if (change === 'extra') writeFileSync(join(f.input, '20260102000000__b.sql'), 'select 2;');
    if (change === 'deleted') rmSync(join(f.input, f.filename));
    const result = f.verify();
    assert.notEqual(result.status, 0, `${change} SQL must not acquire release provenance`);
    assert.match(result.stderr, /differ from the published release/);
  });
}
