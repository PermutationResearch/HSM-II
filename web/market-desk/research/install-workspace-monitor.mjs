// Install only this private, bounded launchd monitor. No trading or public publication.
// Its output goes to $MARKET_DESK_HOME/logs/monitor.log, never /dev/null: a monitor whose own
// failures are invisible is worse than none (owner decision, 2026-11-08). workspace-monitor.mjs
// caps that file at each run (MONITOR_LOG_MAX_BYTES, one previous file kept as monitor.log.1).
import { mkdirSync, writeFileSync, unlinkSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { spawnSync } from 'node:child_process';
import { monitorLogPath } from './monitor-alerts.mjs';

export const LABEL = 'com.market-desk.research-workspace-monitor';
const xml=s=>String(s).replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;').replaceAll("'",'&apos;');

/** The launchd job as plist text. Pure. */
export function monitorPlist({ home, deskHome, root, node, env: given = {} }) {
  const env={MARKET_DESK_HOME:deskHome,MARKET_DESK_RESEARCH_STORE:given.MARKET_DESK_RESEARCH_STORE||join(deskHome,'harness.sqlite'),MARKET_DESK_ARCHIVE_SOURCE:given.MARKET_DESK_ARCHIVE_SOURCE||join(deskHome,'harness.sqlite'),MARKET_DESK_PIT_DB:given.MARKET_DESK_PIT_DB||join(deskHome,'research-observations.sqlite'),PINECHART_RESEARCH_PROJECT:given.PINECHART_RESEARCH_PROJECT||join(home,'pinechart'),PINECHART_PAPER_DIR:given.PINECHART_PAPER_DIR||join(home,'.pinechart'),PINECHART_RESEARCH_STUDY:given.PINECHART_RESEARCH_STUDY||join(deskHome,'pinechart-research-study.json'),THELMA_RESEARCH_LEDGER:given.THELMA_RESEARCH_LEDGER||join(home,'alloiq-replica','data','state','decision_ledger.json')};
  const environment=Object.entries(env).map(([k,v])=>`<key>${xml(k)}</key><string>${xml(v)}</string>`).join('');
  const log=xml(monitorLogPath(deskHome));
  return `<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>Label</key><string>${LABEL}</string><key>ProgramArguments</key><array><string>${xml(node)}</string><string>${xml(join(root,'research','workspace-monitor.mjs'))}</string></array><key>WorkingDirectory</key><string>${xml(root)}</string><key>EnvironmentVariables</key><dict>${environment}</dict><key>RunAtLoad</key><true/><key>StartInterval</key><integer>300</integer><key>StandardOutPath</key><string>${log}</string><key>StandardErrorPath</key><string>${log}</string></dict></plist>`;
}

if (process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  if(['--help','-h'].includes(process.argv[2])) {console.log('Usage: node install-workspace-monitor.mjs [install|status|uninstall]\nManages the private five-minute macOS research monitor.');process.exit(0);}
  if(process.platform!=='darwin')throw new Error('This installer requires macOS launchd');
  const action=process.argv[2]||'install',domain=`gui/${process.getuid()}`,home=homedir(),root=resolve(dirname(fileURLToPath(import.meta.url)),'..');
  const plist=join(home,'Library','LaunchAgents',`${LABEL}.plist`), deskHome=process.env.MARKET_DESK_HOME||join(home,'.market-desk');
  const ctl=(...args)=>spawnSync('/bin/launchctl',args,{encoding:'utf8'});
  if(action==='install') {
    if(ctl('print',`${domain}/${LABEL}`).status===0)throw new Error('Monitor already loaded; inspect it before making changes');
    mkdirSync(dirname(plist),{recursive:true});
    mkdirSync(dirname(monitorLogPath(deskHome)),{recursive:true,mode:0o700});
    writeFileSync(plist,monitorPlist({home,deskHome,root,node:process.execPath,env:process.env}),{mode:0o600,flag:'wx'});
    const started=ctl('bootstrap',domain,plist);
    if(started.status!==0){unlinkSync(plist);throw new Error(`Could not load monitor: ${started.stderr || started.stdout}`);}
    console.log(`Installed ${LABEL}; runs every 5 minutes. Results stay in the private research database; output in ${monitorLogPath(deskHome)}.`);
  } else if(action==='status') {
    const status=ctl('print',`${domain}/${LABEL}`);if(status.status!==0){console.error('Monitor is not loaded');process.exitCode=1;}else console.log(status.stdout);
  } else if(action==='uninstall') {
    const result=ctl('bootout',`${domain}/${LABEL}`);if(result.status!==0)throw new Error(`Could not unload monitor: ${result.stderr || result.stdout}`);
    try{unlinkSync(plist);}catch(error){if(error.code!=='ENOENT')throw error;}console.log('Monitor removed; research data preserved.');
  } else throw new Error('Use install, status or uninstall');
}
