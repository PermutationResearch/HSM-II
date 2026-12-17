import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, cpSync, readdirSync, readFileSync, writeFileSync, rmSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { tmpdir } from 'node:os';

const verifier = resolve('infrastructure/docker/verify-legacy493-release.sh');
const canonical = 'https://github.com/PermutationResearch/HSM-II.git';

function fixture(t) {
  const directory = mkdtempSync(join(tmpdir(), 'legacy493-publication-'));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const published = join(directory, 'published');
  const input = join(directory, 'input');
  mkdirSync(published);
  for (const path of ['migrations', 'migration_profiles/legacy493']) {
    mkdirSync(join(published, path), { recursive: true });
    cpSync(resolve(path), join(published, path), { recursive: true });
  }
  const git = (...args) => execFileSync('git', ['-C', published, ...args], { encoding: 'utf8' }).trim();
  git('init', '--quiet', '--initial-branch=main');
  git('config', 'user.name', 'Owned publication fixture');
  git('config', 'user.email', 'fixture@example.invalid');
  git('add', '.');
  git('commit', '--quiet', '-m', 'published exact profile');
  const commit = git('rev-parse', 'HEAD');
  cpSync(published, input, { recursive: true });
  const output = join(directory, 'manifest');
  const run = (ref = commit) => spawnSync('sh', [verifier, ref, input, output], {
    encoding: 'utf8',
    // Redirect only the external network seam. Fetch/ancestry/file checks are real.
    env: { ...process.env, GIT_CONFIG_COUNT: '1',
      GIT_CONFIG_KEY_0: `url.${published}.insteadOf`, GIT_CONFIG_VALUE_0: canonical },
  });
  return { input, output, run, git };
}

test('published exact profile emits every SQL and descriptor source checksum', t => {
  const f = fixture(t);
  const result = f.run();
  assert.equal(result.status, 0, result.stderr);
  const manifest = readFileSync(f.output, 'utf8');
  assert.ok(manifest.includes('profile\tlegacy493-v1\n'));
  assert.equal(manifest.split('\n').filter(line => line.startsWith('source\t')).length, readdirSync(resolve('migrations')).filter(file => file.endsWith('.sql')).length + 4);
  assert.ok(manifest.includes('source\tmigration_profiles/legacy493/20261013010000__desktop_agent_assignment_scope.sql\t'));
  assert.ok(manifest.includes('source\tmigration_profiles/legacy493/20261013020200__company_erasure_outbox.sql\t'));
  assert.ok(!manifest.includes('source\tmigrations/20261013010000__company_erasure_outbox.sql\t'));
});

for (const name of ['20261013010000__desktop_agent_assignment_scope.sql',
  '20261013020200__company_erasure_outbox.sql', 'baseline-0001-0250.tsv', 'canonical-backfills.tsv']) {
  test(`modified ${name} cannot acquire publication authority`, t => {
    const f = fixture(t);
    writeFileSync(join(f.input, 'migration_profiles/legacy493', name), 'unpublished change\n');
    const result = f.run();
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /differ from the published/);
  });
}

test('an unpublished profile commit is refused', t => {
  const f = fixture(t);
  f.git('checkout', '--quiet', '-b', 'unpublished');
  writeFileSync(join(f.input, 'unused'), 'input is not the authority');
  f.git('commit', '--quiet', '--allow-empty', '-m', 'unpublished');
  const result = f.run(f.git('rev-parse', 'HEAD'));
  assert.notEqual(result.status, 0);
});
