import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdtemp, mkdir, readFile, rm, writeFile, copyFile, realpath, stat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import test from 'node:test';

const execute = promisify(execFile);
const runnerUrl = new URL('./runner.ts', import.meta.url).href;
const tsxLoader = fileURLToPath(new URL('../node_modules/tsx/dist/loader.mjs', import.meta.url));

async function subprocess(cwd: string, home: string, action: string, override?: string): Promise<string> {
  const env: NodeJS.ProcessEnv = { ...process.env, HOME: home, HSM_AGENT_CHAT_DIALOGUE_INGEST: '0' };
  delete env['HSM_CLAUDE_HARNESS_SESSION_DIR'];
  if (override !== undefined) env['HSM_CLAUDE_HARNESS_SESSION_DIR'] = override;
  const result = await execute(process.execPath, ['--import', tsxLoader, '--input-type=module', '-e',
    `const runner = await import(${JSON.stringify(runnerUrl)}); ${action}`], { cwd, env });
  return result.stdout.trim().split('\n').at(-1) ?? '';
}

const writeSession = `await runner.clearPendingInteraction('retained-run', 'unused');`;
const readSession = `console.log(JSON.stringify(await runner.getSessionHistory('retained-run')));`;

test('default history survives removal of its worktree and is visible from another checkout', async () => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'harness-storage-')));
  try {
    const home = join(root, 'home');
    const disposable = join(root, 'worktree');
    const replacement = join(root, 'replacement');
    await Promise.all([mkdir(home), mkdir(disposable), mkdir(replacement)]);
    await subprocess(disposable, home, writeSession);
    const savedPath = join(home, '.hsmii', 'company-os', 'claude-harness', 'sessions', 'retained-run.json');
    assert.equal(JSON.parse(await readFile(savedPath, 'utf8')).task_id, 'retained-run');
    assert.equal((await stat(savedPath)).mode & 0o777, 0o600);
    await rm(disposable, { recursive: true });
    const retained = JSON.parse(await subprocess(replacement, home, readSession));
    assert.equal(retained.task_id, 'retained-run');
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test('explicit relative directory override remains relative to the startup checkout', async () => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'harness-override-')));
  try {
    const home = join(root, 'home');
    await mkdir(home);
    await subprocess(root, home, writeSession, 'custom-sessions');
    const record = JSON.parse(await readFile(join(root, 'custom-sessions', 'retained-run.json'), 'utf8'));
    assert.equal(record.task_id, 'retained-run');
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

const health = `
  process.env['HSM_CLAUDE_HARNESS_PORT'] = '0';
  const { buildHealthResponse } = await import(${JSON.stringify(new URL('./server.ts', import.meta.url).href)});
  console.log(JSON.stringify(buildHealthResponse()));
`;

test('health exposes the resolved store and legacy recovery; recovery preserves the source', async () => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'harness-legacy-')));
  try {
    const home = join(root, 'home');
    const legacy = join(root, '.hsmii', 'claude-harness-sessions');
    await Promise.all([mkdir(home), mkdir(legacy, { recursive: true })]);
    const legacyFile = join(legacy, 'retained-run.json');
    const original = JSON.stringify({ task_id: 'retained-run', raw_lines: ['intermediate evidence'], events: [], pending: [] });
    await writeFile(legacyFile, original);
    const status = JSON.parse(await subprocess(root, home, health));
    const destination = join(home, '.hsmii', 'company-os', 'claude-harness', 'sessions');
    assert.equal(status.session_dir, destination);
    assert.equal(status.session_dir_source, 'user_home');
    assert.equal(status.legacy_session_dir, legacy);
    assert.equal(status.legacy_session_count, 1);
    assert.match(status.legacy_recovery, /without overwriting/);
    await assert.rejects(subprocess(root, home, readSession), /Legacy session remains/);
    assert.equal(await readFile(legacyFile, 'utf8'), original);
    await mkdir(destination, { recursive: true });
    // COPYFILE_EXCL prevents an operator recovery from replacing retained history.
    const { constants } = await import('node:fs');
    await copyFile(legacyFile, join(destination, 'retained-run.json'), constants.COPYFILE_EXCL);
    const recovered = JSON.parse(await subprocess(root, home, readSession));
    assert.deepEqual(recovered.raw_lines, ['intermediate evidence']);
    assert.equal(await readFile(legacyFile, 'utf8'), original);
    const overridden = JSON.parse(await subprocess(root, home, health, 'custom-sessions'));
    assert.equal(overridden.session_dir, join(root, 'custom-sessions'));
    assert.equal(overridden.session_dir_source, 'HSM_CLAUDE_HARNESS_SESSION_DIR');
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});


test('malformed and mismatched snapshots are preserved instead of being replaced', async () => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'harness-preserve-')));
  try {
    const home = join(root, 'home');
    await mkdir(home);
    await subprocess(root, home, writeSession);
    const path = join(home, '.hsmii', 'company-os', 'claude-harness', 'sessions', 'retained-run.json');
    for (const original of ['{broken', JSON.stringify({ task_id: 'another-run' })]) {
      await writeFile(path, original);
      await assert.rejects(subprocess(root, home, readSession));
      await assert.rejects(subprocess(root, home, writeSession));
      assert.equal(await readFile(path, 'utf8'), original);
    }
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
