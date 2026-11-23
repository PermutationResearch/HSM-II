// Whether the Codex and Claude apps are signed in (owner, 2026-11-22). Measured that day from a clean home: the desk
// marked both "ready" because the programs were installed, and the first question then failed after 17 s with a raw
// 401. Each app reports its own sign-in: `codex login status` and `claude auth status --json` exit 0 when signed in
// and 1 when not (checked against both apps that day). The Claude check took 3.2 s, so the state is read in the
// background, kept for a minute, and never blocks a request: until the first check answers, the state is unknown and
// the app counts as usable, as it did before.
import { execFile, spawn } from 'node:child_process';
import { tmpdir } from 'node:os';

// The Grok app has no status command; `grok models` exits 0 either way and says which on its first line: "You are not
// authenticated." signed out, "You are logged in with grok.com." signed in (both seen 2026-11-22 on the owner's Mac, Grok
// 1.0.30). A listing with neither line is unknown, so changed wording never reads as signed in.
const STATUS = { codex: ['login', 'status'], claude: ['auth', 'status', '--json'], 'grok-cli': ['models'] };
/** What a person runs in a terminal to sign each app in. */
export const SIGN_IN = Object.freeze({ codex: 'codex login', claude: 'claude auth login', 'grok-cli': 'grok login' });
// The desk's plan calls drop the API keys so they use the plan; the checks and sign-ins must see the same.
const planEnv = env => { const childEnv = { ...env }; delete childEnv.ANTHROPIC_API_KEY; delete childEnv.XAI_API_KEY; return childEnv; };

/**
 * `command(name)` is the program to run for 'codex' or 'claude'. `state(name)` returns 'signed_in', 'signed_out' or
 * 'unknown' at once and starts a background check when the last one is older than `ttlMs`; `refresh(name)` checks now.
 */
export function createLoginWatch({ command, env = process.env, ttlMs = 60_000, timeoutMs = 15_000, now = () => Date.now() }) {
  const seen = new Map(), running = new Map();
  function refresh(name) {
    if (!Object.hasOwn(STATUS, name)) return Promise.resolve('unknown');
    if (running.has(name)) return running.get(name);
    const check = new Promise(resolve => execFile(command(name), STATUS[name], { env: planEnv(env), cwd: tmpdir(), timeout: timeoutMs }, (error, stdout) => {
      let state = !error ? 'signed_in' : typeof error.code === 'number' && !error.killed ? 'signed_out' : 'unknown', account = null;
      if (state === 'signed_in' && name === 'claude') { try { const d = JSON.parse(stdout); if (d.loggedIn === false) state = 'signed_out'; else account = { email: d.email ?? null, plan: d.subscriptionType ?? null }; } catch { /* exit code stands */ } }
      if (state === 'signed_in' && name === 'grok-cli') state = /not authenticated/i.test(stdout) ? 'signed_out' : /\blogged in\b/i.test(stdout) ? 'signed_in' : 'unknown';
      if (state === 'signed_in' && name === 'codex') account = { plan: /using (.+)$/m.exec(String(stdout).trim())?.[1] ?? null };
      seen.set(name, { state, account, at: now() }); running.delete(name); resolve(state);
    }));
    running.set(name, check);
    return check;
  }
  function state(name) {
    const last = seen.get(name);
    if (!last || now() - last.at >= ttlMs) refresh(name);
    return last?.state ?? 'unknown';
  }
  /** Who is signed in, as the app reported it: Claude gives an email and plan, Codex the plan kind ("ChatGPT"). */
  const account = name => seen.get(name)?.state === 'signed_in' ? seen.get(name).account : null;
  return { state, refresh, account };
}

// Signing in from the page (owner, 2026-11-22: "clicking on a button … like most AI apps"). The desk starts the app's
// own sign-in, the same command a person would run, and the app keeps the credentials where it always does; the desk
// never sees them. Checked that day without a terminal: `codex login` prints its sign-in link and waits on
// localhost:1455 for the browser to come back, then exits 0; `claude auth login` prints its link, then reads the code
// the sign-in page shows from standard input and exits 0, or 1 with "Login failed: …" for a bad code. `grok login
// --device-auth` prints a link that carries a short code (…/device?user_code=XXXX-XXXX) and waits until that code is
// confirmed on the page; it opens no browser and no local port, so it suits a desk the browser may not share.
const LOGIN = { codex: ['login'], claude: ['auth', 'login', '--claudeai'], 'grok-cli': ['login', '--device-auth'] };
const LINK = /https:\/\/[^\s"'<>]+/;

/**
 * `start(name)` runs the app's sign-in (one at a time per app) and resolves to `{ url, needs_code }` once it prints its
 * sign-in link. `code(name, text)` passes the code the sign-in page shows to an app that asks for one and resolves to
 * `{ finished, ok, message }`. `pending(name)` is the open sign-in or null; `cancel(name)` stops it and `cancelAll()`
 * stops every one, so a desk that is shutting down is not kept alive by a sign-in nobody finished. `onExit(name, code)`
 * runs when a sign-in ends, so the caller can re-check the state.
 */
export function createSignIn({ command, env = process.env, linkMs = 20_000, waitMs = 600_000, codeMs = 30_000, onExit = () => {} }) {
  const live = new Map();
  const userCode = url => { try { return new URL(url).searchParams.get('user_code'); } catch { return null; } };
  const view = name => ({ url: live.get(name).url, needs_code: name === 'claude', ...(userCode(live.get(name).url) ? { user_code: userCode(live.get(name).url) } : {}) });
  const lastLine = text => String(text).trim().split('\n').filter(Boolean).at(-1)?.slice(0, 300) ?? '';
  function start(name) {
    if (!Object.hasOwn(LOGIN, name)) return Promise.reject(Error('This app has no sign-in here'));
    if (live.has(name)) return live.get(name).ready;
    const child = spawn(command(name), LOGIN[name], { env: planEnv(env), cwd: tmpdir(), stdio: ['pipe', 'pipe', 'pipe'] });
    const entry = { child, url: null, output: '' };
    live.set(name, entry);
    const limit = setTimeout(() => child.kill('SIGTERM'), waitMs); limit.unref?.();
    entry.ready = new Promise((resolve, reject) => {
      const read = chunk => { entry.output = (entry.output + chunk).slice(-4000); if (!entry.url) { const m = LINK.exec(entry.output); if (m) { entry.url = m[0]; resolve(view(name)); } } };
      child.stdout.on('data', read); child.stderr.on('data', read);
      child.on('error', error => reject(Error(error.code === 'ENOENT' ? `The ${name} command was not found on this computer` : error.message)));
      child.on('close', () => { if (!entry.url) reject(Error(lastLine(entry.output) || 'The sign-in stopped before it started')); });
      setTimeout(() => { if (!entry.url) { child.kill('SIGTERM'); reject(Error('The sign-in did not start')); } }, linkMs).unref?.();
    });
    entry.done = new Promise(resolve => child.on('close', code => { clearTimeout(limit); if (live.get(name) === entry) live.delete(name); onExit(name, code); resolve(code); }));
    entry.ready.catch(() => {});
    return entry.ready;
  }
  async function code(name, text) {
    const entry = live.get(name);
    if (!entry?.url) throw Error('No sign-in is waiting for a code');
    const value = String(text ?? '').replace(/\s+/g, '').slice(0, 2000);
    if (!value) throw Error('Paste the code the sign-in page shows');
    const before = entry.output.length;
    entry.child.stdin.write(`${value}\n`);
    const exit = await Promise.race([entry.done, new Promise(resolve => setTimeout(() => resolve(null), codeMs).unref?.())]);
    if (exit === null) return { finished: false, ok: false, message: 'Still signing in' };
    return { finished: true, ok: exit === 0, message: exit === 0 ? 'Signed in' : lastLine(entry.output.slice(before)) || 'The sign-in failed' };
  }
  const pending = name => live.get(name)?.url ? view(name) : null;
  const cancel = name => { live.get(name)?.child.kill('SIGTERM'); };
  const cancelAll = () => { for (const name of live.keys()) cancel(name); };
  return { start, code, pending, cancel, cancelAll };
}
