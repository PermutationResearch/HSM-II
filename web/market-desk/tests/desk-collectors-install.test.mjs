// The collector launchd jobs: valid plists, restart on crash, logs to files,
// chain capture off, loopback only. Pure: nothing is installed.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { collectorJobs, LABELS } from '../research/install-desk-collectors.mjs';

const jobs = collectorJobs({ home: '/Users/example', deskHome: '/Users/example/.market-desk', root: '/repo/web/market-desk', node: '/opt/node/bin/node' });

// plutil turns each plist into JSON, which is also macOS's own validity check.
function parsed(t, label) {
  const dir = mkdtempSync(join(tmpdir(), 'collector-plist-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = join(dir, `${label}.plist`);
  writeFileSync(path, jobs[label].plist);
  const out = spawnSync('/usr/bin/plutil', ['-convert', 'json', '-o', '-', path], { encoding: 'utf8' });
  assert.equal(out.status, 0, out.stderr);
  return JSON.parse(out.stdout);
}

test('both jobs start at load, restart after a crash, and log to files', t => {
  assert.deepEqual(Object.keys(jobs).sort(), [LABELS.collector, LABELS.trenches].sort());
  for (const label of Object.keys(jobs)) {
    const plist = parsed(t, label);
    assert.equal(plist.Label, label);
    assert.equal(plist.RunAtLoad, true);
    assert.equal(plist.KeepAlive, true, 'a crash brings it back');
    assert.equal(plist.ThrottleInterval, 30);
    assert.match(plist.StandardErrorPath, /^\/Users\/example\/\.market-desk\/logs\/\w+\.log$/, 'not /dev/null');
    assert.equal(plist.WorkingDirectory, '/repo/web/market-desk');
    assert.equal(plist.EnvironmentVariables.MARKET_DESK_HOME, '/Users/example/.market-desk');
  }
});

test('the data server listens on loopback with chain capture off', t => {
  const plist = parsed(t, LABELS.trenches);
  assert.deepEqual(plist.ProgramArguments, ['/opt/node/bin/node', '/repo/web/market-desk/server.mjs']);
  assert.equal(plist.EnvironmentVariables.HOST, '127.0.0.1');
  assert.equal(plist.EnvironmentVariables.PORT, '8123');
  assert.equal(plist.EnvironmentVariables.CAPTURE_DB_PATH, '', 'empty turns capture off; unset would capture into runtime/');
});

test('the collector runs the paper journal loop', t => {
  const plist = parsed(t, LABELS.collector);
  assert.deepEqual(plist.ProgramArguments, ['/opt/node/bin/node', '/repo/web/market-desk/harness-runner.mjs', 'run']);
  assert.equal(plist.EnvironmentVariables.PATH.startsWith('/opt/node/bin:'), true);
});
