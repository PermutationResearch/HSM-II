import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {syncBuiltinESMExports} from 'node:module';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createEvidenceStore} from '../../research/core/evidence-store.mjs';
import {createAsyncTasks} from '../../research/latency/async-tasks.mjs';

for (const mode of ['start', 'detach']) {
  test(`${mode}: failed evidence publication is terminal after reopening and does not stall queued work`, async () => {
    const home = fs.mkdtempSync(join(tmpdir(), 'async-evidence-failure-'));
    const evidence = createEvidenceStore({home, maxBytes: 10});
    let tasks = createAsyncTasks({home, limit: 1}), resolve;
    const original = {open: fs.openSync, sync: fs.fsyncSync}, paths = new Map();
    let fail = true, calls = 0;
    fs.openSync = function(path, ...args) {const fd = original.open(path, ...args); paths.set(fd, String(path)); return fd;};
    fs.fsyncSync = function(fd) {
      if (fail && paths.get(fd)?.endsWith('/evidence-blobs') && fs.fstatSync(fd).isDirectory()) {
        fail = false;
        throw Object.assign(Error('injected evidence directory EIO'), {code: 'EIO'});
      }
      return original.sync(fd);
    };
    syncBuiltinESMExports();
    try {
      const promise = new Promise(r => {resolve = r;}), options = {
        tool: 'fixture', args: {asset: 'ETH'}, provenance: {class: 'orchestrator'},
        threadId: 'retention-failure', trigger: {kind: 'user_message'}, evidence,
      };
      const id = mode === 'start' ? tasks.start({...options, run: () => promise}).id : tasks.detach({...options, promise});
      const next = tasks.start({...options, tool: 'following', run: async () => {calls++; return {retained: true};}});
      assert.equal(next.status, 'queued');
      resolve({observations: 'this result cannot be durably published'});
      const failed = await tasks.settled(id);
      assert.equal(failed.status, 'failed');
      assert.match(failed.error, /injected evidence directory EIO/);
      assert.equal(failed.evidence_id, undefined);
      const done = await tasks.settled(next.id);
      assert.equal(done.status, 'done');
      assert.equal(calls, 1);
      assert.deepEqual(evidence.get(done.evidence_id).payload, {retained: true});
      tasks.close();
      tasks = createAsyncTasks({home});
      assert.equal(tasks.get(id).status, 'failed');
      assert.equal(tasks.get(id).evidence_id, undefined);
      assert.equal(tasks.get(next.id).status, 'done');
      assert.equal(tasks.inFlight().length, 0);
      assert.match(tasks.deliver('retention-failure')[0], /failed:.*EIO/);
    } finally {
      fs.openSync = original.open; fs.fsyncSync = original.sync; syncBuiltinESMExports();
      tasks.close(); evidence.close(); fs.rmSync(home, {recursive: true, force: true});
    }
  });
}
