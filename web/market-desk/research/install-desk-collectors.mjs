// Install the two desk collectors as launchd agents so they start at login and
// come back after a crash:
//   com.market-desk.trenches-server    server.mjs on 127.0.0.1:8123 (public Robinhood Chain data;
//                                      chain capture off, as the desk ran it on 2026-11-07)
//   com.market-desk.journal-collector  harness-runner.mjs run (keyless paper journal: quotes,
//                                      pools, stock flow into $MARKET_DESK_HOME/harness.sqlite)
// Output goes to $MARKET_DESK_HOME/logs/<name>.log, not /dev/null.
//
//   node research/install-desk-collectors.mjs install | status | uninstall
//
// Both were children of an agent's shell on 2026-11-07 and died with it at about 21:14; nothing
// restarted them. No keys, no orders: the collector is the paper harness's journal loop.

import { mkdirSync, writeFileSync, unlinkSync, existsSync, chmodSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { spawnSync } from 'node:child_process';

export const LABELS = Object.freeze({ trenches: 'com.market-desk.trenches-server', collector: 'com.market-desk.journal-collector' });

const xml = s => String(s).replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;').replaceAll("'", '&apos;');

/** The launchd jobs, as { label: { plist text, log path } }. Pure. */
export function collectorJobs({ home, deskHome, root, node }) {
  const logs = join(deskHome, 'logs');
  const baseEnv = { HOME: home, MARKET_DESK_HOME: deskHome, PATH: `${dirname(node)}:/usr/bin:/bin` };
  const jobs = {
    [LABELS.trenches]: { script: 'server.mjs', args: [], log: join(logs, 'trenches.log'),
      // An empty CAPTURE_DB_PATH turns chain capture off; unset, server.mjs would capture into
      // runtime/capture.sqlite, which has grown to 13 GB before.
      env: { ...baseEnv, HOST: '127.0.0.1', PORT: '8123', CAPTURE_DB_PATH: '' } },
    [LABELS.collector]: { script: 'harness-runner.mjs', args: ['run'], log: join(logs, 'collector.log'), env: baseEnv },
  };
  return Object.fromEntries(Object.entries(jobs).map(([label, job]) => {
    const environment = Object.entries(job.env).map(([k, v]) => `<key>${xml(k)}</key><string>${xml(v)}</string>`).join('');
    const program = [node, join(root, job.script), ...job.args].map(a => `<string>${xml(a)}</string>`).join('');
    const plist = `<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict>`
      + `<key>Label</key><string>${xml(label)}</string><key>ProgramArguments</key><array>${program}</array>`
      + `<key>WorkingDirectory</key><string>${xml(root)}</string><key>EnvironmentVariables</key><dict>${environment}</dict>`
      + `<key>RunAtLoad</key><true/><key>KeepAlive</key><true/><key>ThrottleInterval</key><integer>30</integer>`
      + `<key>StandardOutPath</key><string>${xml(job.log)}</string><key>StandardErrorPath</key><string>${xml(job.log)}</string>`
      + `</dict></plist>\n`;
    return [label, { plist, log: job.log }];
  }));
}

function main() {
  if (process.platform !== 'darwin') throw new Error('This installer requires macOS launchd');
  const action = process.argv[2] || 'status';
  const home = homedir(), deskHome = process.env.MARKET_DESK_HOME || join(home, '.market-desk');
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '..'), domain = `gui/${process.getuid()}`;
  const ctl = (...args) => spawnSync('/bin/launchctl', args, { encoding: 'utf8' });
  const jobs = collectorJobs({ home, deskHome, root, node: process.execPath });
  const plistPath = label => join(home, 'Library', 'LaunchAgents', `${label}.plist`);
  if (action === 'install') {
    for (const label of Object.keys(jobs)) if (ctl('print', `${domain}/${label}`).status === 0) throw new Error(`${label} is already loaded; inspect it before making changes`);
    mkdirSync(join(deskHome, 'logs'), { recursive: true, mode: 0o700 });
    chmodSync(join(deskHome, 'logs'), 0o700);
    for (const [label, job] of Object.entries(jobs)) {
      writeFileSync(plistPath(label), job.plist, { mode: 0o600, flag: 'wx' });
      const started = ctl('bootstrap', domain, plistPath(label));
      if (started.status !== 0) { unlinkSync(plistPath(label)); throw new Error(`Could not load ${label}: ${started.stderr || started.stdout}`); }
      console.log(`Installed ${label}; log ${job.log}`);
    }
  } else if (action === 'status') {
    for (const label of Object.keys(jobs)) {
      const status = ctl('print', `${domain}/${label}`);
      console.log(`${label}: ${status.status === 0 ? (status.stdout.match(/state = (\S+)/)?.[1] ?? 'loaded') : 'not loaded'}${existsSync(plistPath(label)) ? '' : ' (no plist)'}`);
    }
  } else if (action === 'uninstall') {
    for (const label of Object.keys(jobs)) {
      ctl('bootout', `${domain}/${label}`);
      try { unlinkSync(plistPath(label)); } catch (error) { if (error.code !== 'ENOENT') throw error; }
      console.log(`Removed ${label}; data and logs preserved.`);
    }
  } else throw new Error('Use install, status or uninstall');
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) main();
