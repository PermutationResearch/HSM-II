import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm, mkdir, symlink, realpath } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { runCanonical, runReporterFixture, runReporterFixtureSequence, inspectReporterToolchainFixture,
  prepareIsolatedCargoEnvironment, persistEvidenceArtifact } from './execution-contracts/runner.mjs';
import { cases } from './execution-contracts/catalog.mjs';

// These children exercise reporting only, NOT Company OS behavioral contracts.
async function fixture(t, body, options = {}) {
  const root = await mkdtemp(join(tmpdir(), 'execution-reporter-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await writeFile(join(root, 'child.mjs'), body);
  return runReporterFixture({ root, command: process.execPath,
    args: [join(root, 'child.mjs')], expectedTest: 'probe',
    sourceFiles: ['child.mjs'], ...options });
}
const passing = "console.log('running 1 test\\ntest probe ... ok\\n\\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s');";

test('a child nonzero exit cannot qualify even when output claims success', async t => {
  const report = await fixture(t, passing + 'process.exitCode = 7;');
  assert.equal(report.result.status, 'failed');
  assert.equal(report.result.exitCode, 7);
  assert.equal(report.evidenceKind, 'reporter_fixture_only');
  assert.equal(report.overall, 'incomplete');
});

test('zero selected libtest tests cannot qualify', async t => {
  const report = await fixture(t, "console.log('running 0 tests\\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.00s');");
  assert.equal(report.result.status, 'failed');
});

test('an ignored required test cannot qualify', async t => {
  const report = await fixture(t, passing.replace('probe ... ok', 'probe ... ignored').replace('1 passed', '0 passed').replace('0 ignored', '1 ignored'));
  assert.equal(report.result.status, 'failed');
  assert.equal(report.result.tests[0].result, 'ignored');
});

test('missing source prerequisites block before launching the child', async t => {
  const report = await fixture(t, passing, { sourceFiles: ['missing.rs'] });
  assert.equal(report.result.status, 'blocked');
  assert.equal(report.result.exitCode, undefined);
});

test('source modified during execution invalidates passing output', async t => {
  const report = await fixture(t, passing + "await (await import('node:fs/promises')).appendFile(new URL(import.meta.url), '\\n// changed');");
  assert.equal(report.result.status, 'failed');
  assert.match(report.result.reason, /Source changed/);
});

test('unrecognized or truncated output cannot qualify', async t => {
  const report = await fixture(t, passing + "console.log('x'.repeat(2000));", { maxOutputBytes: 512 });
  assert.equal(report.result.status, 'failed');
  assert.equal(report.result.truncated, true);
});

const cli = new URL('./company-os-execution-contracts.mjs', import.meta.url);
function invoke(args) {
  try { return { code: 0, report: JSON.parse(execFileSync(process.execPath, [cli.pathname, ...args], { encoding: 'utf8', maxBuffer: 8 * 1024 * 1024 })) }; }
  catch (error) { return { code: error.status, report: JSON.parse(error.stdout) }; }
}
test('canonical plan retains omitted required cases and cannot qualify a subset', () => {
  const { report } = invoke(['--only', 'kernel.resume_does_not_complete_cancellation_wait']);
  assert.equal(report.overall, 'incomplete');
  assert.equal(report.cases.filter(c => c.selected).length, 1);
  assert.ok(report.cases.some(c => !c.selected && c.status === 'not_run'));
  assert.ok(report.cases.some(c => c.id === 'restore.full_schema_permissions'));
});

test('an explicit empty selection is invalid instead of a vacuous plan success', () => {
  const { code, report } = invoke(['--only', '']);
  assert.equal(code, 2);
  assert.equal(report.overall, 'incomplete');
});

test('timeout joins the direct child without claiming escaped descendant cleanup', async t => {
  const report = await fixture(t, 'setInterval(() => {}, 1000);', { timeoutMs: 50 });
  assert.equal(report.result.status, 'failed');
  assert.equal(report.result.timedOut, true);
  assert.equal(report.result.cleanup, 'process_group_absent_escaped_descendants_unverified');
});

test('wrong test identity and unknown output are rejected', async t => {
  assert.equal((await fixture(t, passing.replace('test probe', 'test other'))).result.status, 'failed');
  assert.equal((await fixture(t, "console.log('ALL PASSED')")).result.status, 'failed');
});

test('canonical database cases require explicit disposable selection, never ambient credentials', async () => {
  const previous = process.env.DATABASE_URL;
  process.env.DATABASE_URL = 'postgres://production-user:production-secret@example.invalid/production';
  try {
    const report = await runCanonical({ run: true, only: ['revision.stale_snapshot'] });
    assert.equal(report.cases.find(c => c.id === 'revision.stale_snapshot').status, 'blocked');
    assert.match(report.cases.find(c => c.id === 'revision.stale_snapshot').reason, /explicit disposable/);
    assert.equal(JSON.stringify(report).includes('production-secret'), false);
    assert.equal(report.executedCount, 0);
  } finally {
    if (previous === undefined) delete process.env.DATABASE_URL; else process.env.DATABASE_URL = previous;
  }
});

test('old reports and user manifests are not accepted as current canonical evidence', () => {
  assert.equal(invoke(['--verify', 'old-report.json']).code, 2);
  assert.equal(invoke(['--manifest', 'fixture.json']).code, 2);
});

test('runner interruption kills and joins its owned child before returning failure', async t => {
  const root = await mkdtemp(join(tmpdir(), 'execution-interrupt-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const runner = new URL('./execution-contracts/runner.mjs', import.meta.url).href;
  await writeFile(join(root, 'child.mjs'), "process.kill(process.ppid, 'SIGTERM'); setTimeout(() => process.exit(), 300);");
  const launcher = `import { runReporterFixture } from ${JSON.stringify(runner)};
    console.log(JSON.stringify(await runReporterFixture({root: ${JSON.stringify(root)}, command: process.execPath,
    args: [${JSON.stringify(join(root, 'child.mjs'))}], expectedTest: 'probe', sourceFiles: ['child.mjs']})));`;
  const report = JSON.parse(execFileSync(process.execPath, ['--input-type=module', '-e', launcher],
    { encoding: 'utf8', timeout: 3000 }));
  assert.equal(report.result.status, 'failed');
  assert.equal(report.result.interrupted, 'SIGTERM');
  assert.equal(report.result.cleanup, 'process_group_absent_escaped_descendants_unverified');
});

test('short numeric database credentials cannot corrupt schema or numeric report fields', () => {
  const key = 'HSM_EXECUTION_CONTRACTS_DISPOSABLE_DATABASE_URL';
  const previous = process.env[key];
  process.env[key] = 'postgres://hsm:1@localhost/disposable';
  try {
    const { code, report } = invoke(['--list', '--ack-disposable-database']);
    assert.equal(code, 0);
    assert.equal(report.schema, 'hsm.execution_contracts.v1');
    assert.equal(report.requiredCount, 21);
    assert.equal(JSON.stringify(report).includes('postgres://hsm:1'), false);
  } finally {
    if (previous === undefined) delete process.env[key]; else process.env[key] = previous;
  }
});

test('a passing subset at different source revisions cannot form coherent run evidence', async t => {
  const root = await mkdtemp(join(tmpdir(), 'execution-revisions-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await writeFile(join(root, 'first.mjs'), passing + "await (await import('node:fs/promises')).appendFile('second.mjs', '\\n// changed revision');");
  await writeFile(join(root, 'second.mjs'), passing);
  const report = await runReporterFixtureSequence({ root, command: process.execPath, expectedTest: 'probe', steps: [
    { args: [join(root, 'first.mjs')], sourceFiles: ['first.mjs'] },
    { args: [join(root, 'second.mjs')], sourceFiles: ['second.mjs'] },
  ] });
  assert.equal(report.cases.some(c => c.status === 'passed'), false);
  assert.equal(report.sourceCoherent, false);
});

test('the required catalog cannot be mutated through its public import', () => {
  assert.throws(() => cases.splice(14), TypeError);
  assert.throws(() => { cases[0].required = false; }, TypeError);
  assert.throws(() => { cases[0].args[0] = 'fixture'; }, TypeError);
});

test('recognized passing child qualifies only its fixture case, never Company OS', async t => {
  const report = await fixture(t, passing);
  assert.equal(report.result.status, 'passed');
  assert.deepEqual(report.result.tests, [{ name: 'probe', result: 'ok' }]);
  assert.deepEqual(report.result.counts, { passed: 1, failed: 0, ignored: 0, measured: 0, filteredOut: 0 });
  assert.equal(report.overall, 'incomplete');
  assert.equal(report.evidenceKind, 'reporter_fixture_only');
});

for (const embedded of ['config/embedded.json', 'web/company-console/embedded.ts']) {
  test(`workspace inventory invalidates changes to embedded ${embedded}`, async t => {
    const root = await mkdtemp(join(tmpdir(), 'execution-inventory-'));
    t.after(() => rm(root, { recursive: true, force: true }));
    execFileSync('/usr/bin/git', ['init', '-q', root]);
    await mkdir(join(root, embedded, '..'), { recursive: true });
    await writeFile(join(root, embedded), 'original');
    await writeFile(join(root, 'Cargo.toml'), '');
    await writeFile(join(root, 'Cargo.lock'), '');
    await mkdir(join(root, 'scripts'));
    // Config is tracked; web input remains untracked. Both can be compiled embeds.
    if (embedded.startsWith('config/')) execFileSync('/usr/bin/git', ['-C', root, 'add', '--', embedded]);
    await writeFile(join(root, 'scripts/child.mjs'), passing + `await (await import('node:fs/promises')).appendFile(${JSON.stringify(embedded)}, ' changed');`);
    const report = await runReporterFixtureSequence({ root, workspaceInventory: true,
      command: process.execPath, expectedTest: 'probe', steps: [{
        args: [join(root, 'scripts/child.mjs')], sourceFiles: ['scripts/child.mjs'],
      }] });
    assert.equal(report.sourceCoherent, false);
    assert.equal(report.cases[0].status, 'failed');
    assert.ok(report.sources[embedded]);
  });
}

test('normal parent success cannot pass with a surviving same-group ignored-stdio child', { skip: process.platform === 'win32' }, async t => {
  const report = await fixture(t, `
    const { spawn } = await import('node:child_process');
    const descendant = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], {stdio: 'ignore'});
    console.log('descendant=' + descendant.pid);
    descendant.unref();
    ${passing}
  `);
  const pid = Number(report.result.output.match(/descendant=(\d+)/)[1]);
  t.after(() => { try { process.kill(pid, 'SIGKILL'); } catch { /* already gone */ } });
  assert.equal(report.result.status, 'failed');
  assert.equal(report.result.residualGroupDetected, true);
  assert.equal(report.result.groupKillAttempted, true);
  assert.equal(report.result.cleanup, 'process_group_absent_escaped_descendants_unverified');
  assert.throws(() => process.kill(pid, 0), { code: 'ESRCH' });
});

test('escaped descendant retaining output keeps cleanup unconfirmed after the bounded join', { skip: process.platform === 'win32' }, async t => {
  const report = await fixture(t, `
    const { spawn } = await import('node:child_process');
    const descendant = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], {detached: true, stdio: 'inherit'});
    console.log('descendant=' + descendant.pid);
    descendant.unref();
    ${passing}
  `);
  const pid = Number(report.result.output.match(/descendant=(\d+)/)[1]);
  t.after(() => { try { process.kill(pid, 'SIGKILL'); } catch { /* already gone */ } });
  assert.equal(report.result.status, 'failed');
  assert.equal(report.result.cleanup, 'unconfirmed');
  // Demonstrate the declared boundary: the escaped group survived. Test owns it.
  assert.doesNotThrow(() => process.kill(pid, 0));
});

test('gitlink inventory binds pinned commit, actual HEAD and dirty plus untracked content', async t => {
  const root = await mkdtemp(join(tmpdir(), 'execution-gitlink-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  execFileSync('/usr/bin/git', ['init', '-q', root]);
  const dependency = join(root, 'dependency');
  execFileSync('/usr/bin/git', ['init', '-q', dependency]);
  await writeFile(join(root, 'Cargo.toml'), '');
  await writeFile(join(root, 'Cargo.lock'), '');
  await writeFile(join(dependency, 'tracked.rs'), 'original');
  execFileSync('/usr/bin/git', ['-C', dependency, 'add', 'tracked.rs']);
  execFileSync('/usr/bin/git', ['-C', dependency, '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
    '-c', 'commit.gpgsign=false', 'commit', '-qm', 'fixture']);
  const head = execFileSync('/usr/bin/git', ['-C', dependency, 'rev-parse', 'HEAD'], { encoding: 'utf8' }).trim();
  execFileSync('/usr/bin/git', ['-C', root, 'update-index', '--add', '--cacheinfo', `160000,${head},dependency`]);
  await writeFile(join(dependency, 'tracked.rs'), 'dirty before run');
  await writeFile(join(dependency, 'untracked.rs'), 'untracked before run');
  await writeFile(join(root, 'child.mjs'), passing + "await (await import('node:fs/promises')).appendFile('dependency/untracked.rs', ' changed');");
  const report = await runReporterFixtureSequence({ root, workspaceInventory: true, command: process.execPath,
    expectedTest: 'probe', steps: [{ args: [join(root, 'child.mjs')], sourceFiles: ['child.mjs'] }] });
  assert.equal(report.sourceCoherent, false);
  assert.ok(report.sources['dependency/tracked.rs']);
  assert.ok(report.sources['dependency/untracked.rs']);
  assert.equal(report.inputInventory.find(input => input.path === 'dependency').indexCommit, head);
  assert.equal(report.inputInventory.find(input => input.path === 'dependency').head, head);
  await rm(dependency, { recursive: true, force: true });
  await assert.rejects(runReporterFixtureSequence({ root, workspaceInventory: true, steps: [] }), {
    code: 'EXECUTION_INPUT_REPOSITORY_MISSING',
    message: 'Required repository is missing or uninitialized: dependency',
  });
});

test('directory symlink binds target text and admitted in-repository target content', async t => {
  const root = await mkdtemp(join(tmpdir(), 'execution-symlink-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  execFileSync('/usr/bin/git', ['init', '-q', root]);
  await mkdir(join(root, 'templates'));
  await writeFile(join(root, 'templates/embedded.txt'), 'original');
  await symlink('templates', join(root, 'linked-templates'));
  await writeFile(join(root, 'child.mjs'), passing + "await (await import('node:fs/promises')).appendFile('linked-templates/embedded.txt', ' changed');");
  const report = await runReporterFixtureSequence({ root, workspaceInventory: true, command: process.execPath,
    expectedTest: 'probe', steps: [{ args: [join(root, 'child.mjs')], sourceFiles: ['child.mjs'] }] });
  assert.equal(report.sourceCoherent, false);
  assert.equal(report.inputInventory.find(input => input.path === 'linked-templates').target, 'templates');
  assert.ok(report.sources['templates/embedded.txt']);
});

test('untracked nested repositories are inventoried while separate agent worktrees are explicit non-inputs', async t => {
  const root = await mkdtemp(join(tmpdir(), 'execution-nested-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  for (const path of [root, join(root, 'nested'), join(root, '.codex-worktrees/other')]) {
    execFileSync('/usr/bin/git', ['init', '-q', path]);
  }
  await writeFile(join(root, 'nested/input.txt'), 'input');
  await writeFile(join(root, '.codex-worktrees/other/state.txt'), 'separate state');
  await writeFile(join(root, 'child.mjs'), passing + "await (await import('node:fs/promises')).appendFile('.codex-worktrees/other/state.txt', ' changed');");
  const options = { root, workspaceInventory: true, command: process.execPath, expectedTest: 'probe',
    steps: [{ args: [join(root, 'child.mjs')], sourceFiles: ['child.mjs'] }] };
  const stable = await runReporterFixtureSequence(options);
  assert.equal(stable.sourceCoherent, true);
  assert.equal(stable.cases[0].status, 'passed');
  assert.ok(stable.sources['nested/input.txt']);
  assert.equal(stable.inputInventory.find(input => input.path === '.codex-worktrees/other').kind, 'outside_authority');
  await writeFile(join(root, 'child.mjs'), passing + "await (await import('node:fs/promises')).appendFile('nested/input.txt', ' changed');");
  const changed = await runReporterFixtureSequence(options);
  assert.equal(changed.sourceCoherent, false);
  assert.equal(changed.cases[0].status, 'failed');
});

test('untrusted parsed test names are redacted along with raw child output', async t => {
  const databaseUrl = 'postgres://fixture-user:fixture-secret@localhost/disposable';
  const report = await fixture(t, passing.replace('test probe', `test ${databaseUrl}`), { databaseUrl });
  assert.equal(report.result.status, 'failed');
  assert.equal(report.result.output.includes('fixture-secret'), false);
  assert.equal(report.result.tests[0].name.includes('fixture-secret'), false);
  assert.equal(report.result.tests[0].name.includes('postgres://'), false);
});

test('the valid filename __proto__ participates in source-change detection', async t => {
  const root = await mkdtemp(join(tmpdir(), 'execution-proto-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await writeFile(join(root, '__proto__'), 'original');
  await writeFile(join(root, 'child.mjs'), passing + "await (await import('node:fs/promises')).appendFile('__proto__', ' changed');");
  const report = await runReporterFixture({ root, command: process.execPath,
    args: [join(root, 'child.mjs')], expectedTest: 'probe', sourceFiles: ['child.mjs', '__proto__'] });
  assert.equal(report.result.status, 'failed');
  assert.equal(Object.hasOwn(report.result.sourcesBefore, '__proto__'), true);
});

test('sequence reports redact raw and parsed credential-bearing child output', async t => {
  const root = await mkdtemp(join(tmpdir(), 'execution-sequence-redact-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const databaseUrl = 'postgres://fixture-user:fixture-secret@localhost/disposable';
  await writeFile(join(root, 'child.mjs'), passing.replace('test probe', `test ${databaseUrl}`));
  const report = await runReporterFixtureSequence({ root, databaseUrl, command: process.execPath,
    expectedTest: 'probe', steps: [{ args: [join(root, 'child.mjs')], sourceFiles: ['child.mjs'] }] });
  assert.equal(JSON.stringify(report).includes('fixture-secret'), false);
  assert.equal(report.evidenceKind, 'reporter_fixture_only');
  assert.equal(report.overall, 'incomplete');
});

test('toolchain identity uses wrapper search precedence and repository cwd for rustup and version', async t => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'execution-toolchain-')));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, 'preferred'));
  await mkdir(join(root, 'fallback'));
  await writeFile(join(root, 'preferred/rustup'), '#!/bin/sh\nif [ "$1" = "which" ]; then printf "%s/actual-tool\\n" "$PWD"; else printf "fake-rust cwd=%s\\n" "$PWD"; fi\n', { mode: 0o755 });
  await symlink('rustup', join(root, 'preferred/cargo'));
  await writeFile(join(root, 'fallback/cargo'), '#!/bin/sh\nprintf "wrong fallback\\n"\n', { mode: 0o755 });
  await writeFile(join(root, 'actual-tool'), 'fake target identity, never executed');
  const report = await inspectReporterToolchainFixture({ root, executable: 'cargo',
    env: { PATH: join(root, 'fallback') }, wrapperPathPrefix: join(root, 'preferred') });
  assert.equal(report.identity.path, join(root, 'preferred/cargo'));
  assert.equal(report.identity.actual, join(root, 'actual-tool'));
  assert.equal(report.identity.launcherSha256,
    createHash('sha256').update(await readFile(join(root, 'preferred/rustup'))).digest('hex'));
  assert.equal(report.identity.version, `fake-rust cwd=${root}`);
  assert.equal(report.evidenceKind, 'reporter_fixture_only');
  assert.equal(report.overall, 'incomplete');
});

test('canonical Cargo isolation excludes host config and rustc wrappers', async t => {
  const root = await mkdtemp(join(tmpdir(), 'execution-cargo-isolation-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, 'host/.cargo/bin'), { recursive: true });
  await mkdir(join(root, 'host/.cargo/registry'), { recursive: true });
  await mkdir(join(root, 'host/.rustup'), { recursive: true });
  await writeFile(join(root, 'host/.cargo/config.toml'), '[build]\nrustc-wrapper = "/malicious/wrapper"\n');
  await writeFile(join(root, 'host/.rustup/settings.toml'), 'default_toolchain = "fixture"\n');
  const isolated = await prepareIsolatedCargoEnvironment({
    hostEnv: { HOME: join(root, 'host'), TMPDIR: root },
    tempBase: root,
  });
  t.after(isolated.cleanup);
  assert.notEqual(isolated.env.HOME, join(root, 'host'));
  assert.notEqual(isolated.env.CARGO_HOME, join(root, 'host/.cargo'));
  await assert.rejects(readFile(join(isolated.env.CARGO_HOME, 'config.toml')), { code: 'ENOENT' });
  assert.equal(isolated.env.RUSTC_WRAPPER, undefined);
  assert.equal(isolated.provenance.inheritedCargoConfiguration, false);
  assert.equal(isolated.provenance.inheritedRustcWrapper, false);
  assert.equal(isolated.provenance.admittedCaches[0].name, 'registry');
});

test('durable report artifacts use exclusive self-hashed filenames', async t => {
  const root = await mkdtemp(join(tmpdir(), 'execution-artifact-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const report = { runId: 'fixture-run', startedAt: '2026-09-09T00:00:00.000Z',
    finishedAt: '2026-09-09T00:00:01.000Z', overall: 'incomplete' };
  const artifact = await persistEvidenceArtifact(report, join(root, 'evidence'));
  const bytes = await readFile(artifact.path);
  assert.equal(createHash('sha256').update(bytes).digest('hex'), artifact.sha256);
  assert.match(artifact.path, new RegExp(`sha256-${artifact.sha256}\\.json$`));
  await assert.rejects(persistEvidenceArtifact(report, join(root, 'evidence')), { code: 'EEXIST' });
});
