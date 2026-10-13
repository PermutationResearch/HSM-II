// Where the desk keeps the owner's broker sign-in (OAuth tokens and client registration). On macOS this is the login
// Keychain; elsewhere, a 0600 file in the 0700 desk home. Secrets never go on a command line: Keychain writes go to
// `security -i` on stdin, base64-encoded so no quoting can break the command.
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, unlinkSync, writeFileSync, chmodSync } from 'node:fs';
import { join } from 'node:path';

const NAME = /^[a-z0-9][a-z0-9._-]{0,63}$/;
const check = name => { if (!NAME.test(name)) throw new Error(`invalid secret name ${name}`); };

function keychain({ service, run }) {
  return {
    kind: 'keychain',
    get(name) {
      check(name);
      const r = run('security', ['find-generic-password', '-a', name, '-s', service, '-w'], { encoding: 'utf8' });
      if (r.status !== 0) return null;
      return JSON.parse(Buffer.from(r.stdout.trim(), 'base64').toString('utf8'));
    },
    set(name, value) {
      check(name);
      const secret = Buffer.from(JSON.stringify(value), 'utf8').toString('base64');
      const r = run('security', ['-i'], { input: `add-generic-password -U -a ${name} -s ${service} -w ${secret}\n`, encoding: 'utf8' });
      if (r.status !== 0) throw new Error(`could not save ${name} to the Keychain: ${(r.stderr || '').trim().slice(0, 200)}`);
    },
    delete(name) {
      check(name);
      run('security', ['delete-generic-password', '-a', name, '-s', service], { encoding: 'utf8' });
    },
  };
}

function file({ home }) {
  const dir = join(home, 'secrets');
  const path = name => { check(name); return join(dir, `${name}.json`); };
  return {
    kind: 'file',
    get(name) { const p = path(name); return existsSync(p) ? JSON.parse(readFileSync(p, 'utf8')) : null; },
    set(name, value) {
      mkdirSync(dir, { recursive: true, mode: 0o700 });
      const p = path(name);
      writeFileSync(p, JSON.stringify(value), { mode: 0o600 });
      chmodSync(p, 0o600);
    },
    delete(name) { const p = path(name); if (existsSync(p)) unlinkSync(p); },
  };
}

/** In-memory store for tests. */
export function memorySecretStore() {
  const map = new Map();
  return { kind: 'memory', get: n => (map.has(n) ? structuredClone(map.get(n)) : null), set: (n, v) => { check(n); map.set(n, structuredClone(v)); }, delete: n => map.delete(n) };
}

export function createSecretStore({ home, kind = process.platform === 'darwin' ? 'keychain' : 'file', service = 'market-desk', run = spawnSync } = {}) {
  if (kind === 'keychain') return keychain({ service, run });
  if (kind === 'file') return file({ home });
  throw new Error(`unknown secret store ${kind}`);
}
