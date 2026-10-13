// One command for the whole Market Desk stack on this Mac (`./desk up`, `down`, `status`, `logs`). It runs four
// services as detached processes, each with a pid file and log under the desk home:
//
//   trenches   Robinhood Chain / Hyperliquid data service and its public /mcp      127.0.0.1:8123
//   collector  harness collector feeding the journal (no port)
//   radar      Arb Radar with [gateway]: ONE /mcp for agents, its tools + trenches  127.0.0.1:8787
//   connect    the owner's Connect page                                           127.0.0.1:8776
//
// It never starts a second copy of something already running elsewhere, and it refuses to start a data-writing
// service when its data volume is short on space (a full disk wedges every tool on this Mac).
import { spawn, spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, statfsSync, unlinkSync, writeFileSync, chmodSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = dirname(fileURLToPath(import.meta.url));
const REPO = join(ROOT, '..', '..');
export const MIN_FREE_BYTES = 2 * 1024 ** 3;

/** Where the radar binary may be: an explicit path, then the usual cargo target directories. */
export function radarBinary(env = process.env) {
  const candidates = [env.MARKET_DESK_RADAR_BIN, env.CARGO_TARGET_DIR && join(env.CARGO_TARGET_DIR, 'release', 'perps-arb-scanner'),
    env.HSM_CARGO_TARGET_DIR && join(env.HSM_CARGO_TARGET_DIR, 'release', 'perps-arb-scanner'),
    '/Volumes/HSMAuditBuildCache/market-desk-target/release/perps-arb-scanner', join(REPO, 'target', 'release', 'perps-arb-scanner')].filter(Boolean);
  return candidates.find(p => existsSync(p)) ?? null;
}

/** The service table for a desk home. Pure apart from reading the environment. */
export function services({ home, env = process.env }) {
  const data = env.MARKET_DESK_DATA || join(home, 'data');
  const ports = { trenches: Number(env.MARKET_DESK_TRENCHES_PORT) || 8123, radar: Number(env.MARKET_DESK_RADAR_PORT) || 8787, connect: Number(env.MARKET_DESK_PORT) || 8776 };
  const radar = radarBinary(env);
  return {
    trenches: {
      title: 'Robinhood Chain data', port: ports.trenches, url: `http://127.0.0.1:${ports.trenches}`, health: `http://127.0.0.1:${ports.trenches}/api/health`,
      cmd: process.execPath, args: ['server.mjs'], cwd: ROOT, writes: data, match: 'server.mjs',
      env: { HOST: '127.0.0.1', PORT: String(ports.trenches), CAPTURE_DB_PATH: join(data, 'trenches', 'capture.sqlite'),
        CAPTURE_RETENTION_BLOCKS: env.CAPTURE_RETENTION_BLOCKS || '20000' },
    },
    collector: {
      title: 'Journal collector', port: null, url: null, health: null,
      cmd: process.execPath, args: ['harness-runner.mjs', 'run'], cwd: ROOT, writes: home, match: 'harness-runner.mjs run', env: {},
    },
    radar: {
      title: 'Arb Radar + agent gateway', port: ports.radar, url: `http://127.0.0.1:${ports.radar}`, health: `http://127.0.0.1:${ports.radar}/v1/status`,
      mcp: `http://127.0.0.1:${ports.radar}/mcp`,
      cmd: radar, args: ['--listen', `127.0.0.1:${ports.radar}`, '--config', join(home, 'radar.toml'), '--record-dir', join(data, 'radar'), '--quiet'],
      cwd: REPO, writes: data, match: `--listen 127.0.0.1:${ports.radar}`, env: {},
      missing: radar ? null : 'not built yet: bash scripts/cargo-reliable.sh build --release --manifest-path tools/perps-arb-scanner/Cargo.toml (one Rust build at a time)',
    },
    connect: {
      title: 'Connect page (owner only)', port: ports.connect, url: `http://127.0.0.1:${ports.connect}`, health: `http://127.0.0.1:${ports.connect}/connect.css`,
      cmd: process.execPath, args: ['desk.mjs', 'ui', '--no-open'], cwd: ROOT, writes: home, match: 'desk.mjs ui', env: {},
    },
  };
}

const runDir = home => join(home, 'run');
const logPath = (home, name) => join(home, 'logs', `${name}.log`);
const pidPath = (home, name) => join(runDir(home), `${name}.pid`);

function alive(pid, match) {
  try { process.kill(pid, 0); } catch { return false; }
  const cmd = spawnSync('ps', ['-o', 'command=', '-p', String(pid)], { encoding: 'utf8' }).stdout ?? '';
  return cmd.includes(match); // a reused pid running something else is not ours
}
const elsewhere = match => (spawnSync('pgrep', ['-f', match], { encoding: 'utf8' }).stdout ?? '').split('\n').map(Number).filter(p => p && p !== process.pid);
async function probe(url, timeoutMs = 1500) {
  if (!url) return null;
  try { const r = await fetch(url, { signal: AbortSignal.timeout(timeoutMs) }); return r.status < 500; } catch { return false; }
}
function freeBytes(dir) {
  let d = dir;
  while (!existsSync(d)) d = dirname(d);
  const s = statfsSync(d);
  return s.bavail * s.bsize;
}

/** Writes the radar config once: the gateway in front of the trenches service. Never overwrites an edited file. */
export function ensureRadarConfig(home, trenchesUrl) {
  const path = join(home, 'radar.toml');
  if (!existsSync(path)) {
    writeFileSync(path, `# Written by ./desk up. Arb Radar fronts the Robinhood Chain data service, so agents use one /mcp.\n[gateway]\ntrenches_url = "${trenchesUrl}"\n`, { mode: 0o600 });
  }
  return path;
}

/** The Connect page token for this run, kept 0600 so `./desk open` can print the link. */
export function connectToken(home, { fresh = false } = {}) {
  const path = join(runDir(home), 'connect.token');
  if (!fresh && existsSync(path)) return readFileSync(path, 'utf8').trim();
  mkdirSync(runDir(home), { recursive: true, mode: 0o700 });
  const token = randomBytes(24).toString('hex');
  writeFileSync(path, token, { mode: 0o600 });
  chmodSync(path, 0o600);
  return token;
}

export async function status({ home, env = process.env }) {
  const table = services({ home, env });
  const out = {};
  for (const [name, s] of Object.entries(table)) {
    const pid = existsSync(pidPath(home, name)) ? Number(readFileSync(pidPath(home, name), 'utf8')) : null;
    const ours = pid && alive(pid, s.match) ? pid : null;
    const healthy = await probe(s.health);
    // A served port that is not ours means another copy runs it; process names are too loose for `node server.mjs`.
    const others = ours ? [] : s.port ? (healthy ? [`port ${s.port}`] : []) : elsewhere(s.match).map(p => `pid ${p}`);
    out[name] = { title: s.title, url: s.url, mcp: s.mcp ?? null, pid: ours, elsewhere: others, healthy, missing: s.missing ?? null,
      log: logPath(home, name) };
  }
  return out;
}

/** Starts the named services (default: all) that are not already running here or elsewhere. */
export async function up({ home, env = process.env, names = null, print = console.log }) {
  const table = services({ home, env });
  const order = ['trenches', 'collector', 'radar', 'connect'].filter(n => !names || names.includes(n));
  mkdirSync(runDir(home), { recursive: true, mode: 0o700 });
  mkdirSync(join(home, 'logs'), { recursive: true, mode: 0o700 });
  const now = await status({ home, env });
  const started = [];
  for (const name of order) {
    const s = table[name];
    if (now[name].pid) { print(`• ${s.title}: already running (pid ${now[name].pid})`); continue; }
    if (now[name].elsewhere.length) { print(`• ${s.title}: already running outside ./desk (${now[name].elsewhere.join(', ')}); left alone`); continue; }
    if (s.missing) { print(`• ${s.title}: ${s.missing}`); continue; }
    const minFree = Number(env.MARKET_DESK_MIN_FREE_BYTES) || MIN_FREE_BYTES;
    if (freeBytes(s.writes) < minFree) {
      print(`! ${s.title}: not started, under ${(minFree / 1024 ** 3).toFixed(1)} GiB free where it writes (${s.writes}). Set MARKET_DESK_DATA to a roomier volume.`);
      continue;
    }
    const extra = { ...s.env };
    if (name === 'radar') ensureRadarConfig(home, table.trenches.url);
    if (name === 'connect') extra.MARKET_DESK_UI_TOKEN = connectToken(home, { fresh: true });
    if (s.writes && name === 'trenches') mkdirSync(join(env.MARKET_DESK_DATA || join(home, 'data'), 'trenches'), { recursive: true });
    const log = openSync(logPath(home, name), 'a');
    const child = spawn(s.cmd, s.args, { cwd: s.cwd, env: { ...env, ...extra }, detached: true, stdio: ['ignore', log, log] });
    closeSync(log);
    child.unref();
    writeFileSync(pidPath(home, name), String(child.pid), { mode: 0o600 });
    started.push(name);
    print(`✓ ${s.title}: started (pid ${child.pid})${s.url ? ` ${s.url}` : ''}`);
  }
  return started;
}

/** Stops services this command started (never ones running elsewhere). */
export async function down({ home, env = process.env, names = null, print = console.log }) {
  const table = services({ home, env });
  for (const name of ['connect', 'radar', 'collector', 'trenches'].filter(n => !names || names.includes(n))) {
    const file = pidPath(home, name);
    if (!existsSync(file)) continue;
    const pid = Number(readFileSync(file, 'utf8'));
    if (alive(pid, table[name].match)) {
      try { process.kill(-pid, 'SIGTERM'); } catch { try { process.kill(pid, 'SIGTERM'); } catch { /* already gone */ } }
      for (let i = 0; i < 50 && alive(pid, table[name].match); i++) await new Promise(r => setTimeout(r, 100));
      if (alive(pid, table[name].match)) { try { process.kill(-pid, 'SIGKILL'); } catch { /* gone */ } }
      print(`✓ ${table[name].title}: stopped`);
    }
    unlinkSync(file);
  }
}

export function tail(home, name, lines = 40) {
  const path = logPath(home, name);
  if (!existsSync(path)) return `(no log yet for ${name})`;
  return readFileSync(path, 'utf8').split('\n').slice(-lines).join('\n');
}
