// Alerts a person sees, from the five-minute monitor, and the cap on the monitor's own log.
//
// THELMA's pipeline runs from launchd and its result used to land only in a private status row:
// from Oct 22 to Nov 7, 2026 it failed 38 of 40 runs and nobody saw it. The owner's condition for
// the Sunday weekly run (2026-11-08): its freshness result must reach somewhere they will see it.
// So the monitor posts a macOS notification:
//   - after every weekly run, success or failure, once per run;
//   - when the pipeline turns from working to failing, or back, once per change.
// Each says how old THELMA's data is (the last good run). Messages carry categories and dates
// only, never log text, and reach osascript as arguments, not as script source.
import { chmodSync, copyFileSync, readFileSync, renameSync, statSync, truncateSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';

// About a week of five-minute runs, with one previous file kept beside it.
export const MONITOR_LOG_MAX_BYTES = 2 * 1024 * 1024;
/** The monitor's log file under the desk home (launchd's StandardOutPath and StandardErrorPath). */
export const monitorLogPath = deskHome => join(deskHome, 'logs', 'monitor.log');

/**
 * Keeps a log under `maxBytes`: a larger file becomes `<path>.1`, replacing the previous one, so
 * the pair stays near twice the cap. Never throws: a monitor must not stop over its own log.
 */
export function capLog(path, maxBytes = MONITOR_LOG_MAX_BYTES) {
  try {
    if (statSync(path).size <= maxBytes) return false;
    renameSync(path, `${path}.1`);
    return true;
  } catch { return false; }
}

// Logs a running process holds open in append mode: the workspace (started with its output appended to this file) and
// the two launchd collectors. They had no bound before 2026-11-18.
export const OPEN_LOGS = Object.freeze(['research-chat.log', 'trenches.log', 'collector.log']);

/**
 * The same bound for those logs, at each monitor run. A renamed file would keep growing under the writer's open
 * descriptor, so the file is copied to `<path>.1` (0600) and emptied in place; an appending writer carries on at the
 * new end. Lines written between the copy and the truncation are lost. Never throws. Returns the names it capped.
 */
export function capOpenLogs(deskHome, maxBytes = MONITOR_LOG_MAX_BYTES) {
  return OPEN_LOGS.filter(name => {
    const path = join(deskHome, 'logs', name);
    try {
      if (statSync(path).size <= maxBytes) return false;
      copyFileSync(path, `${path}.1`);
      chmodSync(`${path}.1`, 0o600);
      truncateSync(path, 0);
      return true;
    } catch { return false; }
  });
}

const FAILURE_TEXT = {
  missing_python_dependency: 'a Python module is missing',
  python_exception: 'a Python error',
  stopped_without_finishing: 'it stopped before finishing',
};

function dataAge(report) {
  if (!report.last_success) return 'No successful run found in the logs.';
  const day = report.last_success.started_at.slice(0, 10);
  const days = report.days_since_success;
  return `Data last refreshed ${day}${days === null ? '' : days === 0 ? ' (today)' : ` (${days} day${days === 1 ? '' : 's'} ago)`}.`;
}

function failureText(report) {
  const why = FAILURE_TEXT[report.failure] ?? 'an unknown error';
  return report.missing_module ? `${why} (${report.missing_module})` : why;
}

/**
 * Pure. From the latest `readThelmaPipelineHealth` report and what was alerted before, the
 * notification to post (or null) and the state to keep. Runs still in progress, and readers
 * that could not see the logs, change nothing.
 */
export function thelmaAlert(report, previous = {}) {
  if (!report || !['ok', 'failed'].includes(report.status)) return { alert: null, state: previous };
  const state = { status: report.status, weekly: previous.weekly ?? null };
  if (report.kind === 'weekly' && report.filename !== previous.weekly) {
    state.weekly = report.filename;
    const message = report.status === 'ok'
      ? `THELMA weekly run finished. ${dataAge(report)}`
      : `THELMA weekly run failed: ${failureText(report)}. ${dataAge(report)}`;
    return { alert: { title: 'THELMA weekly run', message }, state };
  }
  if (report.status === previous.status) return { alert: null, state };
  const message = report.status === 'failed'
    ? `THELMA pipeline is failing: ${failureText(report)}. ${dataAge(report)}`
    : `THELMA pipeline is working again. ${dataAge(report)}`;
  return { alert: { title: 'THELMA pipeline', message }, state };
}

/** Posts a macOS notification. Title and message are osascript arguments, never script text. */
export function notifyMac({ title, message }, run = spawnSync) {
  const result = run('/usr/bin/osascript', ['-e', 'on run argv', '-e', 'display notification (item 2 of argv) with title (item 1 of argv)', '-e', 'end run', title, message], { encoding: 'utf8', timeout: 10000 });
  return result.status === 0;
}

/**
 * Reads the alert state file, decides, notifies, and records what was alerted only after the
 * notification went out, so a failed post is tried again on the next run.
 */
export function alertThelma(report, statePath, notify = notifyMac) {
  let saved = {};
  try { saved = JSON.parse(readFileSync(statePath, 'utf8')); } catch {}
  const { alert, state } = thelmaAlert(report, saved.thelma_pipeline ?? {});
  if (alert && !notify(alert)) return { alert, posted: false };
  try { writeFileSync(statePath, JSON.stringify({ ...saved, thelma_pipeline: state }), { mode: 0o600 }); } catch {}
  return { alert, posted: Boolean(alert) };
}
