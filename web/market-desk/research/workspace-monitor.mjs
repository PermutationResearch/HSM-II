// One bounded scheduled review; state contains only the latest report per product.
import { existsSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { deskHome, resolveStorePath } from '../desk-home.mjs';
import { createResearchJobs } from '../research-jobs.mjs';
import { researchTools } from '../research-mcp.mjs';
import { archiveJournalCatchUp } from './archive-journal.mjs';
import { checkSourceHeartbeat } from './source-heartbeat.mjs';
import { dailyResearchBackup } from './research-backup.mjs';
import { refreshPinechartStudy } from './pinechart-study.mjs';
import { loadDataset } from './common-data.mjs';
import { monitorPolymarketBooks } from './polymarket-forward-monitor.mjs';
import { monitorPolymarketRules } from './polymarket-rule-monitor.mjs';
import { monitorShadowRules } from './shadow-forward-monitor.mjs';
import { readThelmaPipelineHealth } from './thelma-pipeline-health.mjs';
import { MONITOR_LOG_MAX_BYTES, alertThelma, capLog, capOpenLogs, monitorLogPath } from './monitor-alerts.mjs';

export function runThelmaCollector(jobs,paths,now=Math.floor(Date.now()/1000),run=spawnSync) {
  if(!paths.thelma||!paths.thelmaPython||!paths.thelmaOutcomes)return {status:'not_configured'};
  const previous=jobs.monitorStatus().find(item=>item.product==='thelma_collector');
  const retryInterval=previous&&['error','partial','catching_up','paused_low_disk'].includes(previous.status)?3600:86400;
  let changed=false;
  if(previous&&['ok','no_due_decisions','no_eligible_decisions'].includes(previous.status))try{const modified=statSync(paths.thelma).mtimeMs;changed=modified>previous.checked_at*1000&&modified<=now*1000;}catch{}
  if(previous && now>=previous.checked_at && now-previous.checked_at<retryInterval&&!changed)return {status:'not_due'};
  let report=null,error=null,status='error';
  try {
    const result=run(paths.thelmaPython,[fileURLToPath(new URL('./thelma_outcomes.py',import.meta.url))],{encoding:'utf8',timeout:120000,maxBuffer:100000,env:{...process.env,THELMA_RESEARCH_LEDGER:paths.thelma,THELMA_RESEARCH_OUTCOMES:paths.thelmaOutcomes}});
    if(result.error||result.status!==0)throw new Error(result.error?.message||result.stderr||'Collector failed');
    report=JSON.parse(result.stdout);if(!['ok','partial','catching_up','no_due_decisions','no_eligible_decisions','paused_low_disk'].includes(report.status))throw new Error('Collector returned an invalid status');status=report.status;
  } catch(e){error=String(e.message).slice(0,500);}
  jobs.recordMonitor('thelma_collector',status,report,error,now);
  return {status};
}

function sourceReadiness(product, paths, now) {
  const dataset=loadDataset(product,{},paths);
  const exclusions={missing_time:0,future_time:0,missing_entity:0,no_available_facts:0},outcomes={missing:0,invalid_timing:0,pending:0,matured:0};let timed=0,available=0;
  for(const row of dataset.rows){
    if(!Number.isFinite(row.at)){exclusions.missing_time++;continue}
    if(row.at>now){exclusions.future_time++;continue}
    if(!row.entity){exclusions.missing_entity++;continue}
    timed++;
    if(!Object.values(row.facts||{}).some(f=>Number.isFinite(f?.value)&&Number.isFinite(f?.available_at)&&f.available_at<=row.at&&f.source)){exclusions.no_available_facts++;continue}
    available++;const outcome=row.outcome||{};
    if(!Number.isFinite(outcome.value)||!Number.isFinite(outcome.end_at)||!Number.isFinite(outcome.available_at))outcomes.missing++;
    else if(outcome.end_at<=row.at||outcome.available_at<outcome.end_at)outcomes.invalid_timing++;
    else if(outcome.available_at>now)outcomes.pending++;
    else outcomes.matured++;
  }
  const next_step=product==='thelma'&&exclusions.missing_time?'Capture new decisions with a timezone-aware decision_at and factors with source and available_at no later than the decision. Date-only records remain excluded.':undefined;
  return {rows:dataset.rows.length,timestamped_rows:timed,rows_with_available_facts:available,matured_outcome_rows:outcomes.matured,exclusions,outcomes,source_schema:dataset.provenance.source_schema,...(next_step?{next_step}:{}),note:'Readiness is descriptive; it does not establish coverage for a particular rule or a verified portfolio ledger. Outcome counts cover only rows with at least one available fact.'};
}

export function monitorReviewStatus(report, readiness) {
  if (report.signals.some(signal => ['error', 'source_changed', 'assumptions_changed', 'engine_changed'].includes(signal.status))) return 'partial';
  if (readiness && !readiness.rows_with_available_facts) return 'source_no_usable_observations';
  if (report.signals.some(signal => signal.observation_freshness?.status === 'stale')) return 'observation_stale';
  const waiting=report.signals.filter(signal=>signal.status==='awaiting_forward_data').length;
  if (waiting) return waiting===report.signals.length?'awaiting_forward_data':'partial';
  if (report.signals.some(signal=>signal.calculation_version==='unverified_legacy')) return 'unverified_legacy';
  return report.signals.length ? 'ok' : 'no_saved_signals';
}

export function monitorOnce(jobs, paths, now=Math.floor(Date.now()/1000)) {
  const review=researchTools(jobs,paths).find(tool=>tool.name==='review_workspace_catalog');
  const results=[];
  if(paths.thelmaPipelineLogs) {
    const report=readThelmaPipelineHealth(paths.thelmaPipelineLogs);
    jobs.recordMonitor('thelma_pipeline',report.status,report,null,now);
    results.push({product:'thelma_pipeline',status:report.status});
  }
  if(paths.pineProject&&paths.paperDir&&paths.pinechart) {
    let report,status,error=null;
    try {report=refreshPinechartStudy({project:paths.pineProject,paperDir:paths.paperDir,output:paths.pinechart});status=report.status;}catch(e){status='error';error=String(e.message).slice(0,500);report=null;}
    jobs.recordMonitor('pinechart_collector',status,report,error,now);results.push({product:'pinechart_collector',status});
  }
  for(const product of ['trenches','pinechart','thelma']) {
    let status,report=null,error=null;
    if(!paths[product]) {status='not_configured';error='Source path is not configured';}
    else if(!existsSync(paths[product])) {status='source_unavailable';error='Configured source is not present';}
    else {try {const readiness=product==='trenches'?null:sourceReadiness(product,paths,now);report=review.handler({product});if(readiness)report.source_readiness=readiness;status=monitorReviewStatus(report,readiness);if(JSON.stringify(report).length>1_000_000){status='error';error='Review exceeds the 1 MB status limit';report=null;}}catch(e){status='error';error=String(e.message).slice(0,500);}}
    jobs.recordMonitor(product,status,report,error,now);results.push({product,status,signals:report?.signals.length ?? 0});
  }
  if(paths.archive) {
    let report,status,error=null;
    try {report=archiveJournalCatchUp({source:paths.journal || paths.trenches,archive:paths.archive});status=report.status;} catch(e){status='error';error=String(e.message).slice(0,500);report=null;}
    jobs.recordMonitor('trenches_archive',status,report,error,now);results.push({product:'trenches_archive',status});
  }
  // The archive cannot tell a quiet journal from a stopped collector; the heartbeat can.
  if(paths.journal || paths.trenches) {
    let report=null,status,error=null;
    try {report=checkSourceHeartbeat({source:paths.journal || paths.trenches,now});status=report.status;} catch(e){status='error';error=String(e.message).slice(0,500);}
    jobs.recordMonitor('trenches_collector',status,report,error,now);results.push({product:'trenches_collector',status});
  }
  return {checked_at:now,products:results};
}

// Keep source failures independent while preserving the sampling-before-review order.
export async function runScheduledReview(jobs,paths,{now=Math.floor(Date.now()/1000),collectThelma=runThelmaCollector,reviewProducts=monitorOnce,collectBooks=monitorPolymarketBooks,reviewRules=monitorPolymarketRules,reviewShadow=monitorShadowRules,backupResearch=dailyResearchBackup}={}) {
  async function stage(product,run) {
    try {return await run();}
    catch(e){const error=String(e?.message||e).slice(0,500);jobs.recordMonitor(product,'error',null,error,now);return {status:'error'};}
  }
  const thelmaCollector=await stage('thelma_collector',()=>collectThelma(jobs,paths,now));
  const review=await stage('workspace',async()=>{const result=await reviewProducts(jobs,paths,now);jobs.recordMonitor('workspace','ok',null,null,now);return result;});
  const polymarket=await stage('polymarket',()=>collectBooks(jobs));
  const polyRules=await stage('polymarket_watch_rules',()=>reviewRules(jobs));
  const shadow=await stage('pinechart_shadow_history',()=>reviewShadow(jobs,{shadowDir:paths.paperDir?join(paths.paperDir,'hip4-shadow'):null}));
  // Only when the desk home is known; without it the backup is not part of the review.
  const backup=paths.home?await stage('research_backup',()=>backupResearch(jobs,paths,now)):null;
  return {checked_at:review.checked_at??now,products:[...(review.products||[{product:'workspace',status:review.status}]),{product:'thelma_collector',status:thelmaCollector.status},{product:'polymarket',status:polymarket.status},{product:'polymarket_watch_rules',status:polyRules.status},{product:'pinechart_shadow_history',status:shadow.status},...(backup?[{product:'research_backup',status:backup.status}]:[])]};
}

if (process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  // launchd appends this run's output to the log; keep it bounded (monitor-alerts.mjs).
  capLog(process.env.MONITOR_LOG_PATH || monitorLogPath(deskHome()), Number(process.env.MONITOR_LOG_MAX_BYTES) || MONITOR_LOG_MAX_BYTES);
  capOpenLogs(deskHome(), Number(process.env.MONITOR_LOG_MAX_BYTES) || MONITOR_LOG_MAX_BYTES);
  const root=fileURLToPath(new URL('..',import.meta.url)), path=process.env.MARKET_DESK_RESEARCH_STORE || resolveStorePath({root});
  const paths={trenches:path,journal:process.env.MARKET_DESK_ARCHIVE_SOURCE || resolveStorePath({root}),pinechart:process.env.PINECHART_RESEARCH_STUDY,pineProject:process.env.PINECHART_RESEARCH_PROJECT,paperDir:process.env.PINECHART_PAPER_DIR,thelma:process.env.THELMA_RESEARCH_LEDGER,thelmaOutcomes:process.env.THELMA_RESEARCH_OUTCOMES || join(deskHome(),'thelma-outcomes.json'),thelmaPython:process.env.THELMA_RESEARCH_PYTHON || join(process.env.HOME,'alloiq-replica','.venv','bin','python3'),thelmaPipelineLogs:process.env.THELMA_PIPELINE_LOGS || join(process.env.HOME,'alloiq-replica','logs'),archive:process.env.MARKET_DESK_PIT_DB,home:deskHome()};
  const jobs=createResearchJobs({dbPath:join(deskHome(),'research.sqlite'),storePath:path});
  try {console.log(JSON.stringify(await runScheduledReview(jobs,paths)));} finally {await jobs.close();}
  // THELMA's run result, where the owner sees it: a notification per weekly run and per change.
  if (paths.thelmaPipelineLogs && process.env.MARKET_DESK_ALERTS!=='off') {
    const result=alertThelma(readThelmaPipelineHealth(paths.thelmaPipelineLogs),join(deskHome(),'monitor-alerts.json'));
    if (result.alert) console.log(JSON.stringify({alert:result.alert.title,message:result.alert.message,posted:result.posted}));
  }
}
