import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, relative, resolve } from 'node:path';
import test from 'node:test';

const cli = resolve('scripts/agent-research.mjs');

function fixture(run) {
  const root = mkdtempSync(join(tmpdir(), 'agent-research-test-'));
  try {
    mkdirSync(join(root, 'src'));
    mkdirSync(join(root, 'other'));
    writeFileSync(join(root, 'src', 'pool.ts'),
      'export function closePool() {\n  return "closed";\n}\n');
    writeFileSync(join(root, 'other', 'noise.ts'),
      'export function unrelated() { return true; }\n');
    return run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function research(root, extra = []) {
  const result = spawnSync(process.execPath, [cli, 'Where is pool shutdown?', '--root', root,
    '--backend', 'rg', '--beam', '1', '--max-dirs', '3', ...extra],
  { encoding: 'utf8', timeout: 30_000 });
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
}

test('selective traversal returns a cited source declaration and completion marker', () => {
  fixture((root) => {
    const packet = research(root);
    assert.equal(packet.schema, 'hsm.agent_research.v2');
    assert.match(packet.instructions.join(' '), /cited excerpts/);
    assert.equal(packet.results[0].path, 'src/pool.ts');
    assert.equal(packet.results[0].unit.name, 'closePool');
    assert.match(packet.results[0].excerpt, /return "closed"/);
    assert.match(packet.results[0].content_sha256, /^sha256:[a-f0-9]{64}$/);
    assert.ok(packet.discovery.pruned_directories > 0);
    assert.equal(packet.end_marker, 'END_AGENT_RESEARCH_V1');
  });
});

test('external judge is used and content judgments are cached', () => {
  fixture((root) => {
    const poolPath = join(root, 'src', 'pool.ts');
    const source = ['export function closePool() {',
      ...Array.from({ length: 18 }, (_, index) => `  const filler${index} = ${index};`),
      '  return "closed";', '}'].join('\n');
    writeFileSync(poolPath, source);
    const judge = join(root, 'judge.mjs');
    const cacheDir = join(root, 'cache');
    const calls = join(root, 'judge-calls');
    writeFileSync(join(root, '.gitignore'), 'judge.mjs\njudge-copy.mjs\n');
    writeFileSync(judge, `#!/usr/bin/env node
import { appendFileSync } from 'node:fs';
let input = '';
process.stdin.on('data', chunk => { input += chunk; });
process.stdin.on('end', () => {
  const request = JSON.parse(input);
  appendFileSync(${JSON.stringify(calls)}, request.stage + '\\n');
  process.stdout.write(JSON.stringify({ scores: request.candidates.map(candidate => ({
    id: candidate.id, score: /pool|src/.test(candidate.path + candidate.preview) ? 0.9 : 0.1,
  })) }));
});
`, { mode: 0o644 });
    const args = ['--judge-bin', judge, '--cache-dir', cacheDir];
    const first = research(root, args);
    const movedJudge = join(root, 'judge-copy.mjs');
    copyFileSync(judge, movedJudge);
    const second = research(root, ['--judge-bin', relative(process.cwd(), movedJudge),
      '--cache-dir', cacheDir]);
    writeFileSync(poolPath, source.replace('const filler17 = 17', 'const filler17 = 18'));
    const changed = research(root, ['--judge-bin', movedJudge, '--cache-dir', cacheDir]);
    assert.equal(first.judge, 'command');
    assert.equal(first.results[0].unit.name, 'closePool');
    assert.ok(first.discovery.judgments > 0);
    assert.equal(second.discovery.judgments, 0);
    assert.ok(changed.discovery.judgments > 0);
    assert.deepEqual(readFileSync(calls, 'utf8').trim().split('\n'),
      ['declaration', 'declaration']);
  });
});

test('a bad judge cannot remove a declaration found by the lexical path', () => {
  fixture((root) => {
    writeFileSync(join(root, 'src', 'decoy.ts'),
      'export function decoy() { return "unrelated"; }\n');
    const judge = join(root, 'judge.mjs');
    writeFileSync(join(root, '.gitignore'), 'judge.mjs\n');
    writeFileSync(judge, `#!/usr/bin/env node
let input = '';
process.stdin.on('data', chunk => { input += chunk; });
process.stdin.on('end', () => {
  const request = JSON.parse(input);
  process.stdout.write(JSON.stringify({ scores: request.candidates.map(candidate => ({
    id: candidate.id, score: candidate.preview.includes('decoy') ? 1 : 0,
  })) }));
});
`);
    const lexical = research(root, ['--limit', '1']);
    assert.equal(lexical.results[0].unit?.name, 'closePool');
    const judged = research(root, ['--limit', '1', '--judge-bin', judge,
      '--cache-dir', join(root, 'cache')]);
    assert.equal(judged.results[0].unit?.name, 'closePool');
    assert.equal(judged.results[0].line_start, lexical.results[0].line_start);
  });
});

test('guided research judges directories, file previews, and declarations', () => {
  fixture((root) => {
    mkdirSync(join(root, 'z_engine'));
    writeFileSync(join(root, 'z_engine', 'circuit.ts'),
      'export function drainQueues() { return "drained"; }\n');
    const judge = join(root, 'judge.mjs');
    const calls = join(root, 'judge-calls');
    writeFileSync(join(root, '.gitignore'), 'judge.mjs\njudge-calls\n');
    writeFileSync(judge, `#!/usr/bin/env node
import { appendFileSync } from 'node:fs';
let input = '';
process.stdin.on('data', chunk => { input += chunk; });
process.stdin.on('end', () => {
  const request = JSON.parse(input);
  appendFileSync(${JSON.stringify(calls)}, request.stage + '\\n');
  process.stdout.write(JSON.stringify({ scores: request.candidates.map(candidate => ({
    id: candidate.id, score: candidate.path.includes('z_engine') ? 0.95 : 0.05,
  })) }));
});

`);
    const result = spawnSync(process.execPath, [cli,
      'Where is graceful shutdown handled?', '--root', root, '--backend', 'rg',
      '--beam', '1', '--max-dirs', '3', '--limit', '3', '--judge-bin', judge,
      '--judge-mode', 'research', '--cache-dir', join(root, 'cache')],
    { encoding: 'utf8', timeout: 30_000 });
    assert.equal(result.status, 0, result.stderr);
    const packet = JSON.parse(result.stdout);
    const stages = readFileSync(calls, 'utf8').trim().split('\n');
    assert.ok(stages.includes('directory'), stages.join(', '));
    assert.ok(stages.includes('file-preview'), stages.join(', '));
    assert.ok(stages.includes('declaration'), stages.join(', '));
    assert.ok(packet.results.some((row) => row.path === 'z_engine/circuit.ts'));
    assert.equal(packet.judge, 'command_guided');
  });
});

test('guided research retains a lexical source lead when the model prefers a decoy', () => {
  fixture((root) => {
    writeFileSync(join(root, 'other', 'decoy.ts'),
      'export function decoy() { return "unrelated"; }\n');
    const judge = join(root, 'judge.mjs');
    writeFileSync(join(root, '.gitignore'), 'judge.mjs\n');
    writeFileSync(judge, `#!/usr/bin/env node
let input = '';
process.stdin.on('data', chunk => { input += chunk; });
process.stdin.on('end', () => {
  const request = JSON.parse(input);
  process.stdout.write(JSON.stringify({ scores: request.candidates.map(candidate => ({
    id: candidate.id, score: candidate.path.includes('other') ? 1 : 0,
  })) }));
});
`);
    const packet = research(root, ['--limit', '1', '--judge-bin', judge,
      '--judge-mode', 'research', '--cache-dir', join(root, 'cache')]);
    assert.equal(packet.results[0].path, 'src/pool.ts');
    assert.equal(packet.results[0].matched_by, 'lexical_rescue');
    assert.equal(packet.judge, 'command_guided');
    assert.ok(packet.discovery.lexical_rescue);
  });
});

test('gitignore excludes files even when the root is not a Git checkout', () => {
  fixture((root) => {
    writeFileSync(join(root, '.gitignore'), 'ignored.ts\n');
    writeFileSync(join(root, 'ignored.ts'),
      'export function closePoolSecret() { return "hidden"; }\n');
    const result = spawnSync(process.execPath, [cli, 'closePoolSecret', '--root', root,
      '--backend', 'rg'], { encoding: 'utf8', timeout: 30_000 });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(JSON.parse(result.stdout).result_count, 0);
  });
});

test('include scopes cited results without exposing excluded source paths', () => {
  fixture((root) => {
    writeFileSync(join(root, 'other', 'pool.ts'),
      'export function closePool() { return "other"; }\n');
    const unscoped = research(root);
    assert.ok(unscoped.results.some((result) => result.path === 'other/pool.ts'));
    const scoped = research(root, ['--include', 'src/**']);
    assert.ok(scoped.results.length > 0);
    assert.ok(scoped.results.every((result) => result.path.startsWith('src/')));
    const escaped = spawnSync(process.execPath, [cli, 'Where is pool shutdown?',
      '--root', root, '--backend', 'rg', '--include', '../other/**'],
    { encoding: 'utf8', timeout: 30_000 });
    assert.notEqual(escaped.status, 0);
    assert.match(escaped.stderr, /include glob escapes workspace/);
  });
});
