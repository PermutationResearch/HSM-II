import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
const path = fileURLToPath(new URL('../research-cli.mjs', import.meta.url));
const run = (...args) => spawnSync(process.execPath, [path, ...args], { encoding: 'utf8' });
const help = run('--help'); assert.equal(help.status, 0); assert.match(help.stdout, /SENSITIVITY_JSON/); assert.equal(help.stderr, '');
const invalid = run('--wat'); assert.equal(invalid.status, 2); assert.equal(invalid.stdout, ''); assert.doesNotMatch(invalid.stderr, /\n\s+at /);
const missing = run('/definitely/missing/research.sqlite', 'NVDA', '1', '2'); assert.equal(missing.status, 1); assert.equal(missing.stdout, ''); assert.doesNotMatch(missing.stderr, /\n\s+at /);
console.log('research CLI: help, usage and errors passed');
