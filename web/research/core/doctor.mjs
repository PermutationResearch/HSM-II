#!/usr/bin/env node
// research doctor (2026-11-08): checks what the research desk needs and says what to fix. Node version and the
// permission model run_code relies on, the home and its permissions, every store's integrity, which model providers
// are set up, and (unless --offline) one live read per data source. Exit 1 when anything required fails.
//   node web/research/core/doctor.mjs [--offline] [--json]
import { existsSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { DatabaseSync } from 'node:sqlite';
import { researchHome } from './research-home.mjs';
import { createProviders, PROVIDER_INFO, API_PROVIDERS } from '../models/providers.mjs';

export async function runDoctor({ env = process.env, offline = false, home = researchHome(env), sourceCheck } = {}) {
  const checks = [];
  const add = (area, name, status, detail, fix) => checks.push({ area, name, status, detail, ...(fix ? { fix } : {}) });
  const [major] = process.versions.node.split('.').map(Number);
  add('runtime', 'Node version', major >= 24 ? 'ok' : 'fail', `Node ${process.versions.node}`, major >= 24 ? null : 'Install Node 24 or later (node:sqlite and --permission are required).');
  const perm = spawnSync(process.execPath, ['--permission', '-e', "try{require('fs').readFileSync('/etc/hosts');console.log('open')}catch(e){console.log(e.code)}"], { encoding: 'utf8', env: {} });
  add('runtime', 'Permission model for run_code', perm.stdout.trim() === 'ERR_ACCESS_DENIED' ? 'ok' : 'fail', perm.stdout.trim() || perm.stderr.trim().slice(0, 120), 'run_code needs `node --permission` to deny file access; upgrade Node.');

  if (!existsSync(home)) add('home', 'Research home', 'warn', `${home} does not exist yet`, 'It is created on first start.');
  else {
    const mode = statSync(home).mode & 0o777;
    add('home', 'Research home', mode & 0o077 ? 'fail' : 'ok', `${home} (mode ${mode.toString(8)})`, mode & 0o077 ? `chmod 700 ${home}` : null);
    const stores = readdirSync(home).filter(f => f.endsWith('.sqlite'));
    for (const f of stores) {
      let db;
      try { db = new DatabaseSync(join(home, f), { readOnly: true }); const r = db.prepare('PRAGMA quick_check').get(); const v = Object.values(r)[0]; add('stores', f, v === 'ok' ? 'ok' : 'fail', v === 'ok' ? `${Math.round(statSync(join(home, f)).size / 1024)} KB, intact` : String(v).slice(0, 160), v === 'ok' ? null : 'Restore it from <home>/research-backups or move it aside.'); }
      catch (e) { add('stores', f, 'warn', String(e.message).slice(0, 160)); }
      finally { db?.close(); }
    }
    const loose = stores.map(f => [f, statSync(join(home, f)).mode & 0o077]).filter(([, m]) => m);
    if (loose.length) add('home', 'Store permissions', 'fail', loose.map(([f]) => f).join(', '), 'chmod 600 the listed files.');
  }

  const codex = spawnSync(env.RESEARCH_CODEX_BIN || 'codex', ['--version'], { encoding: 'utf8' });
  add('providers', 'Codex', codex.status === 0 ? 'ok' : 'warn', codex.status === 0 ? codex.stdout.trim().slice(0, 60) : 'codex CLI not found', codex.status === 0 ? null : 'Install the Codex CLI and run `codex login`.');
  const second = env.RESEARCH_CODEX_HOME_2 || join(home, 'codex-home-2');
  add('providers', 'Codex second account', existsSync(join(second, 'auth.json')) ? 'ok' : 'info', existsSync(join(second, 'auth.json')) ? 'signed in' : 'not set up', `Optional: CODEX_HOME=${second} codex login`);
  const claude = spawnSync(env.RESEARCH_CLAUDE_BIN || 'claude', ['--version'], { encoding: 'utf8' });
  add('providers', 'Claude (subscription)', claude.status === 0 ? 'ok' : 'warn', claude.status === 0 ? claude.stdout.trim().slice(0, 60) : 'claude CLI not found', claude.status === 0 ? null : 'Install Claude Code and sign in.');
  const providers = createProviders({ env });
  for (const name of API_PROVIDERS) { const r = await providers.configured(name); add('providers', PROVIDER_INFO[name].label, r.ok ? 'ok' : 'info', r.ok ? 'set up' : 'not set up', r.ok ? null : r.why); }

  if (!offline) {
    const result = sourceCheck ? await sourceCheck() : await (async () => {
      const { createDeskExtensions } = await import('./desk-extensions.mjs');
      const { mkdtempSync, rmSync } = await import('node:fs'), { tmpdir } = await import('node:os');
      const scratch = mkdtempSync(join(tmpdir(), 'research-doctor-')), desk = createDeskExtensions({ home: scratch });
      try { return await desk.health.check(); } finally { desk.close(); rmSync(scratch, { recursive: true, force: true }); }
    })();
    for (const s of result.sources) add('sources', s.source, s.status === 'failed' ? 'warn' : s.status === 'slow' ? 'warn' : 'ok', s.status === 'failed' ? s.error : `${s.status} in ${(s.ms / 1000).toFixed(1)} s`);
  }
  const failed = checks.filter(c => c.status === 'fail');
  return { ok: !failed.length, home, checks, summary: { ok: checks.filter(c => c.status === 'ok').length, warn: checks.filter(c => c.status === 'warn').length, fail: failed.length } };
}

if (import.meta.url === `file://${process.argv[1]}` || process.argv[1]?.endsWith('/doctor.mjs')) {
  const report = await runDoctor({ offline: process.argv.includes('--offline') });
  if (process.argv.includes('--json')) console.log(JSON.stringify(report, null, 1));
  else {
    const mark = { ok: '✓', warn: '!', fail: '✗', info: '·' };
    let area = '';
    for (const c of report.checks) { if (c.area !== area) { area = c.area; console.log(`\n${area}`); } console.log(`  ${mark[c.status]} ${c.name}: ${c.detail}${c.fix && c.status !== 'ok' ? `\n      → ${c.fix}` : ''}`); }
    console.log(`\n${report.summary.ok} ok, ${report.summary.warn} warnings, ${report.summary.fail} failing`);
  }
  process.exitCode = report.ok ? 0 : 1;
}
