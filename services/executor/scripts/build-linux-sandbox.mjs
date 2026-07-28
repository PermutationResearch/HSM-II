#!/usr/bin/env node
import { chmodSync, copyFileSync, mkdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

if (process.platform !== 'linux') {
  process.stdout.write('linux sandbox helper: skipped on non-Linux host\n');
  process.exit(0);
}

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const nativeRoot = resolve(packageRoot, 'native/linux-sandbox');
const targetDir = resolve(nativeRoot, 'target');
const result = spawnSync(
  'cargo',
  ['build', '--locked', '--release', '--manifest-path', resolve(nativeRoot, 'Cargo.toml')],
  {
    cwd: packageRoot,
    env: { ...process.env, CARGO_TARGET_DIR: targetDir },
    encoding: 'utf8',
    stdio: 'inherit',
  },
);
if (result.error || result.status !== 0) {
  throw result.error ?? new Error(`linux sandbox helper build exited ${result.status}`);
}

const destination = resolve(packageRoot, 'dist/hsm-executor-linux-sandbox');
mkdirSync(dirname(destination), { recursive: true });
copyFileSync(resolve(targetDir, 'release/hsm-executor-linux-sandbox'), destination);
// Cargo honors the builder's umask, which may leave the release artifact
// group-writable (for example 0775). The runtime deliberately rejects any
// group/world-writable launcher, so normalize the packaged copy rather than
// shipping an artifact that fails its own trust check.
chmodSync(destination, 0o755);
process.stdout.write(`linux sandbox helper: ${destination}\n`);
