// What a person sees from the monitor: one notification per THELMA weekly run and per change in
// the pipeline's state, each with the data's age; the monitor's own log, bounded and not
// /dev/null; and the pipeline reader's last good run.
import test from 'node:test';
import assert from 'node:assert/strict';
import { closeSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync, writeSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { alertThelma, capLog, capOpenLogs, monitorLogPath, notifyMac, thelmaAlert } from '../research/monitor-alerts.mjs';
import { monitorPlist } from '../research/install-workspace-monitor.mjs';
import { readThelmaPipelineHealth } from '../research/thelma-pipeline-health.mjs';

const failed = (filename, kind = 'postmarket') => ({ status: 'failed', filename, kind, failure: 'missing_python_dependency', missing_module: 'yaml',
  last_success: { filename: 'pipeline-postmarket-20261022T203003Z.log', started_at: '2026-10-22T20:30:03Z' }, days_since_success: 16 });
const ok = (filename, kind = 'weekly') => ({ status: 'ok', filename, kind, last_success: { filename, started_at: '2026-11-08T14:00:01Z' }, days_since_success: 0 });

test('each weekly run is reported once, success or failure, with the age of the data', () => {
  const first = thelmaAlert(failed('pipeline-weekly-20261101T140001Z.log', 'weekly'), {});
  assert.equal(first.alert.title, 'THELMA weekly run');
  assert.equal(first.alert.message, 'THELMA weekly run failed: a Python module is missing (yaml). Data last refreshed 2026-10-22 (16 days ago).');
  assert.equal(thelmaAlert(failed('pipeline-weekly-20261101T140001Z.log', 'weekly'), first.state).alert, null, 'the same run is not reported twice');
  const next = thelmaAlert(ok('pipeline-weekly-20261108T140001Z.log'), first.state);
  assert.equal(next.alert.message, 'THELMA weekly run finished. Data last refreshed 2026-11-08 (today).');
});

test('the pipeline alerts when it starts failing and when it works again, not on every failed run', () => {
  const start = thelmaAlert(failed('pipeline-premarket-20261106T130001Z.log'), { status: 'ok' });
  assert.match(start.alert.message, /^THELMA pipeline is failing: a Python module is missing \(yaml\)\. Data last refreshed 2026-10-22/);
  assert.equal(thelmaAlert(failed('pipeline-postmarket-20261106T221308Z.log'), start.state).alert, null);
  const back = thelmaAlert(ok('pipeline-premarket-20261109T130001Z.log', 'premarket'), start.state);
  assert.match(back.alert.message, /^THELMA pipeline is working again\./);
  assert.equal(thelmaAlert(ok('pipeline-postmarket-20261109T213001Z.log', 'postmarket'), back.state).alert, null);
});

test('a run in progress or unreadable logs change nothing', () => {
  const state = { status: 'failed', weekly: 'w' };
  for (const report of [{ status: 'incomplete', kind: 'weekly', filename: 'x' }, { status: 'unavailable' }, { status: 'no_runs' }, null])
    assert.deepEqual(thelmaAlert(report, state), { alert: null, state });
});

test('the notification text reaches osascript as arguments, never as script source', () => {
  const calls = [];
  const message = 'x" & (do shell script "touch /tmp/pwned") & "';
  assert.equal(notifyMac({ title: 'THELMA weekly run', message }, (cmd, args) => { calls.push({ cmd, args }); return { status: 0 }; }), true);
  assert.equal(calls[0].cmd, '/usr/bin/osascript');
  const scripts = calls[0].args.filter((a, i) => calls[0].args[i - 1] === '-e');
  assert.ok(scripts.every(s => !s.includes(message) && !s.includes('THELMA')), scripts.join('|'));
  assert.deepEqual(calls[0].args.slice(-2), ['THELMA weekly run', message]);
});

test('an alert is recorded only after it was posted, so a failed post is tried again', () => {
  const dir = mkdtempSync(join(tmpdir(), 'monitor-alerts-'));
  try {
    const statePath = join(dir, 'monitor-alerts.json');
    const report = failed('pipeline-weekly-20261101T140001Z.log', 'weekly');
    assert.equal(alertThelma(report, statePath, () => false).posted, false);
    assert.equal(existsSync(statePath), false);
    const posted = [];
    assert.equal(alertThelma(report, statePath, a => { posted.push(a); return true; }).posted, true);
    assert.equal(alertThelma(report, statePath, a => { posted.push(a); return true; }).alert, null);
    assert.equal(posted.length, 1);
    assert.equal(JSON.parse(readFileSync(statePath, 'utf8')).thelma_pipeline.weekly, 'pipeline-weekly-20261101T140001Z.log');
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('the monitor log is capped: over the limit it moves to .1, replacing the older one', () => {
  const dir = mkdtempSync(join(tmpdir(), 'monitor-log-'));
  try {
    const log = join(dir, 'monitor.log');
    assert.equal(capLog(log, 10), false, 'a missing log is fine');
    writeFileSync(log, '12345');
    assert.equal(capLog(log, 10), false);
    writeFileSync(log, 'x'.repeat(11));
    writeFileSync(`${log}.1`, 'older');
    assert.equal(capLog(log, 10), true);
    assert.equal(existsSync(log), false);
    assert.equal(readFileSync(`${log}.1`, 'utf8'), 'x'.repeat(11));
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

// The workspace and the collectors keep their log open in append mode, as the live processes did on 2026-11-18.
test('a log a running process holds open is capped in place, and the process keeps writing to it', () => {
  const home = mkdtempSync(join(tmpdir(), 'open-logs-')), logs = join(home, 'logs'), chat = join(logs, 'research-chat.log');
  mkdirSync(logs);
  const writer = openSync(chat, 'a');
  try {
    writeSync(writer, 'short\n');
    writeFileSync(join(logs, 'trenches.log'), 'small');
    writeFileSync(join(logs, 'someone-elses.log'), 'y'.repeat(50));
    assert.deepEqual(capOpenLogs(home, 20), [], 'nothing is over the limit yet');
    writeSync(writer, 'x'.repeat(30) + '\n');
    assert.deepEqual(capOpenLogs(home, 20), ['research-chat.log'], 'only the named log over the limit');
    assert.equal(readFileSync(`${chat}.1`, 'utf8'), `short\n${'x'.repeat(30)}\n`, 'the earlier lines are kept beside it');
    assert.equal(statSync(`${chat}.1`).mode & 0o777, 0o600);
    assert.equal(statSync(chat).size, 0);
    writeSync(writer, 'after the cap\n');
    assert.equal(readFileSync(chat, 'utf8'), 'after the cap\n', 'the open writer carries on in the same file, with no gap');
    assert.equal(readFileSync(join(logs, 'someone-elses.log'), 'utf8').length, 50, 'a log this desk does not own is left alone');
    assert.deepEqual(capOpenLogs(join(home, 'missing'), 20), [], 'a missing folder is fine');
  } finally { closeSync(writer); rmSync(home, { recursive: true, force: true }); }
});

test('the launchd job writes to the desk log, not /dev/null, and is a valid plist', () => {
  const text = monitorPlist({ home: '/Users/me', deskHome: '/Users/me/.market-desk', root: '/repo/web/market-desk', node: '/bin/node' });
  assert.equal(text.includes('/dev/null'), false);
  assert.equal((text.match(/<string>\/Users\/me\/\.market-desk\/logs\/monitor\.log<\/string>/g) || []).length, 2, 'stdout and stderr');
  assert.equal(monitorLogPath('/Users/me/.market-desk'), '/Users/me/.market-desk/logs/monitor.log');
  if (process.platform === 'darwin') {
    const dir = mkdtempSync(join(tmpdir(), 'monitor-plist-'));
    try { writeFileSync(join(dir, 'm.plist'), text); assert.equal(spawnSync('/usr/bin/plutil', ['-lint', join(dir, 'm.plist')]).status, 0); }
    finally { rmSync(dir, { recursive: true, force: true }); }
  }
});

test('the pipeline reader names the last good run, and a run that stopped without finishing failed', () => {
  const dir = mkdtempSync(join(tmpdir(), 'thelma-last-good-'));
  try {
    const now = Date.parse('2026-11-08T05:00:00Z') / 1000;
    writeFileSync(join(dir, 'pipeline-postmarket-20261022T203003Z.log'), '=== Thelma Finance pipeline done at 2026-10-22T20:40:00Z ===\n');
    writeFileSync(join(dir, 'pipeline-weekly-20261101T140001Z.log'), "Traceback (most recent call last):\nModuleNotFoundError: No module named 'yaml'\n");
    const report = readThelmaPipelineHealth(dir, now);
    assert.equal(report.status, 'failed');
    assert.equal(report.kind, 'weekly');
    assert.deepEqual(report.last_success, { filename: 'pipeline-postmarket-20261022T203003Z.log', kind: 'postmarket', started_at: '2026-10-22T20:30:03Z' });
    assert.equal(report.days_since_success, 16);
    const stopped = join(dir, 'pipeline-weekly-20261108T040000Z.log');
    writeFileSync(stopped, '=== Thelma Finance pipeline start ===\nnpm ERR! build failed\n');
    assert.equal(readThelmaPipelineHealth(dir, now).status, 'incomplete', 'a run an hour old may still be going');
    utimesSync(stopped, now - 7 * 3600 - 60, now - 7 * 3600 - 60);
    const late = readThelmaPipelineHealth(dir, now + 3 * 3600);
    assert.equal(late.status, 'failed');
    assert.equal(late.failure, 'stopped_without_finishing');
    assert.equal(JSON.stringify(late).includes('npm'), false, 'no log text');
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
