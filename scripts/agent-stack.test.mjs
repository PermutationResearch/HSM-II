import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const script = fileURLToPath(new URL('./agent-stack.sh', import.meta.url));
const index = process.env.CODE_INDEX_BIN ?? 'code-index';
const missing = ['ovnfs', 'sandbox-exec', index].filter(
  (tool) => spawnSync('sh', ['-c', 'command -v "$1"', 'sh', tool]).status !== 0,
);
const skip = missing.length > 0 && `not installed: ${missing.join(', ')}`;

/** Runs the script on a small repository with a scripted agent. */
function run(t, loop, check) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), 'agent-stack-')));
  const source = join(home, 'source');
  execFileSync('git', ['init', '-q', source]);
  writeFileSync(join(source, 'greet.txt'), 'hello\n');
  const result = spawnSync('bash', [script, '--dir', source, '--check', check, 'Change the greeting'], {
    encoding: 'utf8',
    timeout: 60_000,
    env: {
      ...process.env,
      SOURCE: source,
      AGENT_STACK_LOOP: loop,
      CODE_INDEX_DB: join(home, 'index.sqlite'),
    },
  });
  const name = /ovnfs rm (\S+)/.exec(result.stderr)?.[1];
  t.after(() => {
    if (name) spawnSync('ovnfs', ['rm', name]);
    rmSync(home, { recursive: true, force: true });
  });
  return { ...result, name, greeting: readFileSync(join(source, 'greet.txt'), 'utf8') };
}

test('a passing run prints the diff and leaves the source alone', { skip }, (t) => {
  const result = run(t, 'echo goodbye > greet.txt; :', 'grep -q goodbye greet.txt');
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /-hello\n\+goodbye/);
  assert.match(result.stderr, /apply: +ovnfs apply agent-/);
  assert.equal(result.greeting, 'hello\n');
});

test('a failed check fails the run and keeps the checkout', { skip }, (t) => {
  const result = run(t, ':', 'grep -q goodbye greet.txt');
  assert.equal(result.status, 1, result.stderr);
  assert.doesNotMatch(result.stderr, /ovnfs apply/);
  assert.match(execFileSync('ovnfs', ['ls'], { encoding: 'utf8' }), new RegExp(result.name));
});

test('the agent cannot write to the source folder', { skip }, (t) => {
  const result = run(t, 'echo broken > "$SOURCE/greet.txt"; :', 'true');
  assert.match(result.stderr, /Operation not permitted/);
  assert.equal(result.greeting, 'hello\n');
});

test('the agent can use the index named in its task', { skip }, (t) => {
  const loop = `f() { eval "$(printf '%s' "$1" | sed -n "s/.*exact text, run: \\(.*\\) grep .*/\\1/p") grep hello" > found.txt; }; f`;
  const result = run(t, loop, 'grep -q "greet.txt:1:hello" found.txt');
  assert.equal(result.status, 0, result.stderr);
});
