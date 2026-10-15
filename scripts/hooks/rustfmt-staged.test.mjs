import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const hook = process.env.RUSTFMT_STAGED_HOOK ?? fileURLToPath(new URL('./rustfmt-staged.sh', import.meta.url));
const formatted = spawnSync('rustfmt', ['--edition', '2024', '--emit', 'stdout'], {
  input: 'fn main() { if let Some(value) = Some(1) && value > 0 { println!("{value}"); } }',
  encoding: 'utf8',
});
assert.equal(formatted.status, 0, formatted.stderr);

function fixture(t, files) {
  const root = mkdtempSync(join(tmpdir(), 'rustfmt-staged-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const [path, contents] of Object.entries(files)) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), contents);
  }
  return root;
}

function run(root, ...files) {
  return spawnSync('sh', [hook, ...files], { cwd: root, encoding: 'utf8' });
}

test('formatted Rust 2024 file inherits inline workspace edition', t => {
  const root = fixture(t, {
    'Cargo.toml': '[workspace]\nmembers = ["native"]\n[workspace.package]\nedition = "2024"\n',
    'native/Cargo.toml': '[package]\nname = "native"\nversion = "0.1.0"\nedition = { workspace = true }\n',
    'native/src/main.rs': formatted.stdout,
  });
  const result = run(root, 'native/src/main.rs');
  assert.equal(result.status, 0, result.stderr);
});

test('formatted Rust 2024 file inherits dotted workspace edition', t => {
  const root = fixture(t, {
    'Cargo.toml': '[workspace]\n[workspace.package]\nedition = "2024"\n',
    'member/Cargo.toml': '[package]\nname = "member"\nedition.workspace = true\n',
    'member/src/main.rs': formatted.stdout,
  });
  const result = run(root, 'member/src/main.rs');
  assert.equal(result.status, 0, result.stderr);
});

test('explicit workspace path resolves package edition subtable', t => {
  const root = fixture(t, {
    'workspace/Cargo.toml': '[workspace]\n[workspace.package]\nedition = "2024"\n',
    'member/Cargo.toml': '[package]\nname = "member"\nworkspace = "../workspace"\n[package.edition]\nworkspace = true\n',
    'member/src/main.rs': formatted.stdout,
  });
  const result = run(root, 'member/src/main.rs');
  assert.equal(result.status, 0, result.stderr);
});

test('root crate files resolve the current directory manifest', t => {
  const root = fixture(t, {
    'Cargo.toml': '[package]\nname = "root"\nedition = "2024"\n',
    'main.rs': formatted.stdout,
  });
  for (const path of ['main.rs', join(root, 'main.rs')]) {
    const result = run(root, path);
    assert.equal(result.status, 0, result.stderr);
  }
});

test('package edition wins over an unrelated workspace edition', t => {
  const root = fixture(t, {
    'Cargo.toml': '[workspace.package]\nedition = "2021"\n[package]\nname = "root"\nedition = "2024"\n',
    'src/main.rs': formatted.stdout,
  });
  const result = run(root, 'src/main.rs');
  assert.equal(result.status, 0, result.stderr);
});

test('nearest package edition is respected', t => {
  const root = fixture(t, {
    'Cargo.toml': '[package]\nname = "outer"\nedition = "2024"\n',
    'member/Cargo.toml': '[package]\nname = "member"\nedition = "2021"\n',
    'member/src/main.rs': formatted.stdout,
  });
  const result = run(root, 'member/src/main.rs');
  assert.equal(result.status, 1, 'Rust 2024 let chains must fail under the nearest 2021 package');
});

test('a package sharing its workspace root inherits the root edition', t => {
  const root = fixture(t, {
    'Cargo.toml': '[package]\nname = "root"\nedition.workspace = true\n[workspace]\n[workspace.package]\nedition = \'2024\'\n',
    'main with spaces.rs': formatted.stdout,
  });
  const result = run(root, 'main with spaces.rs');
  assert.equal(result.status, 0, result.stderr);
});

test('unresolved inherited edition fails instead of guessing', t => {
  const root = fixture(t, {
    'Cargo.toml': '[workspace]\n',
    'member/Cargo.toml': '[package]\nname = "member"\nedition.workspace = true\n',
    'member/src/main.rs': 'fn main() {}\n',
  });
  const result = run(root, 'member/src/main.rs');
  assert.equal(result.status, 1);
  assert.match(result.stderr, /cannot resolve (?:inherited )?edition/);
});

test('check-only formatter rejects malformed and unformatted files without writing', t => {
  const root = fixture(t, {
    'Cargo.toml': '[package]\nname = "root"\nedition = "2024"\n',
    'bad.rs': 'fn main( {\n',
    'unformatted.rs': 'fn main(){println!("hello");}\n',
  });
  for (const path of ['bad.rs', 'unformatted.rs']) {
    const before = readFileSync(join(root, path));
    const result = run(root, path);
    assert.equal(result.status, 1, `${path} should fail`);
    assert.deepEqual(readFileSync(join(root, path)), before, `${path} must remain unchanged`);
  }
});

test('checking a parent does not inspect or rewrite child modules', t => {
  const root = fixture(t, {
    'Cargo.toml': '[package]\nname = "root"\nedition = "2024"\n',
    'src/lib.rs': 'mod child;\n',
    'src/child.rs': 'pub fn child( {\n',
  });
  const before = readFileSync(join(root, 'src/child.rs'));
  const result = run(root, 'src/lib.rs');
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(readFileSync(join(root, 'src/child.rs')), before);
});
