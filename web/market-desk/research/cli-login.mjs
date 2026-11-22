// Whether the Codex and Claude apps are signed in (owner, 2026-11-22). Measured that day from a clean home: the desk
// marked both "ready" because the programs were installed, and the first question then failed after 17 s with a raw
// 401. Each app reports its own sign-in: `codex login status` and `claude auth status --json` exit 0 when signed in
// and 1 when not (checked against both apps that day). The Claude check took 3.2 s, so the state is read in the
// background, kept for a minute, and never blocks a request: until the first check answers, the state is unknown and
// the app counts as usable, as it did before.
import { execFile } from 'node:child_process';
import { tmpdir } from 'node:os';

const STATUS = { codex: ['login', 'status'], claude: ['auth', 'status', '--json'] };
/** What a person runs in a terminal to sign each app in. */
export const SIGN_IN = Object.freeze({ codex: 'codex login', claude: 'claude auth login' });

/**
 * `command(name)` is the program to run for 'codex' or 'claude'. `state(name)` returns 'signed_in', 'signed_out' or
 * 'unknown' at once and starts a background check when the last one is older than `ttlMs`; `refresh(name)` checks now.
 */
export function createLoginWatch({ command, env = process.env, ttlMs = 60_000, timeoutMs = 15_000, now = () => Date.now() }) {
  const seen = new Map(), running = new Map();
  function refresh(name) {
    if (!Object.hasOwn(STATUS, name)) return Promise.resolve('unknown');
    if (running.has(name)) return running.get(name);
    // The desk's Claude calls drop ANTHROPIC_API_KEY so they use the plan, not the key; the check must see the same.
    const childEnv = { ...env }; delete childEnv.ANTHROPIC_API_KEY;
    const check = new Promise(resolve => execFile(command(name), STATUS[name], { env: childEnv, cwd: tmpdir(), timeout: timeoutMs }, (error, stdout) => {
      let state = !error ? 'signed_in' : typeof error.code === 'number' && !error.killed ? 'signed_out' : 'unknown';
      if (state === 'signed_in' && name === 'claude') { try { if (JSON.parse(stdout).loggedIn === false) state = 'signed_out'; } catch { /* exit code stands */ } }
      seen.set(name, { state, at: now() }); running.delete(name); resolve(state);
    }));
    running.set(name, check);
    return check;
  }
  function state(name) {
    const last = seen.get(name);
    if (!last || now() - last.at >= ttlMs) refresh(name);
    return last?.state ?? 'unknown';
  }
  return { state, refresh };
}
