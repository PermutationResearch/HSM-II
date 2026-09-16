import { spawn, spawnSync } from 'node:child_process';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const root = fileURLToPath(new URL('../../', import.meta.url));
export function makeIO(context) {
  const base = ['--context', context, 'compose', '--env-file', '/dev/null',
    '-p', 'hsm-pgrust-proof', '-f', join(root, 'docker-compose.pgrust-proof.yml')];
  function command(args, input, timeout = 180000) {
    const result = spawnSync('docker', [...base, ...args], {
      input, encoding: 'utf8', maxBuffer: 128 * 1024 * 1024, timeout,
    });
    return { status: result.status, stdout: result.stdout ?? '',
      stderr: result.stderr ?? '', error: result.error?.message };
  }
  function checked(result) {
    if (result.status !== 0 || result.error) {
      const error = new Error(result.error ?? result.stderr.trim() ?? 'command failed');
      error.result = result;
      throw error;
    }
    return result.stdout.trim();
  }
  const psqlArgs = (service, db, user) => ['exec', '-T', service, 'psql', '-X', '-qAt',
    '-v', 'ON_ERROR_STOP=1', '-v', 'VERBOSITY=verbose', '-U', user, '-d', db];
  const body = text => `SET statement_timeout='60s'; SET lock_timeout='15s';\n${text}\n`;
  function sql(service, db, text, user = 'pilot') {
    return checked(command(psqlArgs(service, db, user), body(text)));
  }
  function attempt(service, db, text, user = 'pilot') {
    return command(psqlArgs(service, db, user), body(text));
  }
  function startSql(service, db, text, user = 'pilot') {
    const child = spawn('docker', [...base, ...psqlArgs(service, db, user)], { stdio: 'pipe' });
    let stdout = '', stderr = '';
    child.stdout.setEncoding('utf8').on('data', chunk => { stdout += chunk; });
    child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk; });
    const promise = new Promise(resolve => {
      const timer = setTimeout(() => child.kill('SIGKILL'), 90000);
      child.on('error', error => { clearTimeout(timer); resolve({ status: null, stdout, stderr, error: error.message }); });
      child.on('close', status => { clearTimeout(timer); resolve({ status, stdout, stderr }); });
    });
    // A failed child may close stdin early; the joined result reports the failure.
    child.stdin.on('error', () => {});
    child.stdin.end(body(text));
    return { child, promise };
  }
  return { command, checked, sql, attempt, startSql };
}
