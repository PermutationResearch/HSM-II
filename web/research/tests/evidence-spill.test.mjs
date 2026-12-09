import test from 'node:test';
import assert from 'node:assert/strict';
import fs, { mkdtempSync, rmSync, statSync } from 'node:fs';
import { syncBuiltinESMExports } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createEvidenceStore } from '../core/evidence-store.mjs';
test('oversized UTF-8 evidence is retained under the same handle and survives reopening', t => {
  // Keep the disk-pressure guard enabled while controlling the fixture's free-space reading.
  const disk = t.mock.method(fs, 'statfsSync', () => ({ bsize: 4096, bavail: 1_048_576 }));
  syncBuiltinESMExports();
  t.after(() => { disk.mock.restore(); syncBuiltinESMExports(); });
  const home=mkdtempSync(join(tmpdir(),'research-spill-'));t.after(()=>rmSync(home,{recursive:true,force:true}));
  let store=createEvidenceStore({home,maxBytes:8});const payload={rows:['ééééé']};
  const id=store.put({tool:'series',payload});assert.match(id,/^ev_/);assert.equal(store.describe(id).bytes,Buffer.byteLength(JSON.stringify(payload)));
  assert.equal(statSync(join(home,'evidence-blobs',`${id}.json`)).mode & 0o777,0o600);store.close();
  store=createEvidenceStore({home,maxBytes:8});assert.deepEqual(store.get(id).payload,payload);store.close();
});
test('tool evidence marks its session untrusted across reopen',t=>{const home=mkdtempSync(join(tmpdir(),'research-taint-'));t.after(()=>rmSync(home,{recursive:true,force:true}));let store=createEvidenceStore({home});const id=store.put({tool:'feed',payload:{text:'external'},threadId:'thread-1'});assert.equal(store.get(id).untrusted_source,true);store.close();store=createEvidenceStore({home});assert.equal(store.isThreadTainted('thread-1'),true);assert.equal(store.isThreadTainted('thread-2'),false);store.close()});
