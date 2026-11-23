// research_workspace pins the mapped dataset it scored; a follow-up with snapshot_id scores those rows, not a source
// that has moved since (owner, 2026-11-10: follow-ups cite snapshot ids instead of a fresh ingest).
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { DatabaseSync } from 'node:sqlite';
import fs from 'node:fs';
import {syncBuiltinESMExports} from 'node:module';
import { researchTools } from '../research-mcp.mjs';
import { createResearchJobs } from '../research-jobs.mjs';

const base = 1577836800, iso = n => new Date(n * 1000).toISOString();
const ledger = (n, win = 2) => ({ decisions: Array.from({ length: n }, (_, i) => { const at = base + i * 100; return { symbol: 'X', decision_at: iso(at), factors: { x: { value: i % 2, available_at: iso(at), source: 'test feed' } }, outcome: { return_pct: i % 2 ? win : -1, benchmark_return_pct: 0, horizon_end: iso(at + 20), observed_at: iso(at + 20), benchmark_observed_at: iso(at + 20) } }; }) });
const features = [{ id: 'x', transform: 'identity' }], split = base + 5000, evaluated_at = base + 9000;
const score = JSON.stringify({ features, rule: [{ id: 'x', op: '>', value: 0 }], split, evaluated_at });

function setup(t) {
  const dir = mkdtempSync(join(tmpdir(), 'ws-snap-')); t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = join(dir, 'ledger.json'), jobs = createResearchJobs({ dbPath: join(dir, 'research.sqlite'), storePath: join(dir, 'store') });
  writeFileSync(path, JSON.stringify(ledger(60)));
  const tool = researchTools(jobs, { thelma: path }).find(x => x.name === 'research_workspace');
  return { dir, path, jobs, run: args => tool.handler({ product: 'thelma', action: 'score', request_json: score, ...args }) };
}

test('a follow-up with snapshot_id scores the pinned rows after the source moved', async t => {
  const { path, run } = setup(t);
  const first = await run({});
  assert.match(first.snapshot.id, /^[a-f0-9]{64}$/, 'the first call pins what it scored');
  assert.equal(first.snapshot.rows, 60);
  assert.match(first.snapshot.mapping_sha256, /^[a-f0-9]{64}$/, 'the mapping code is named by its hash');
  writeFileSync(path, JSON.stringify(ledger(80, 50)));
  const fresh = await run({}), pinned = await run({ snapshot_id: first.snapshot.id });
  assert.notEqual(fresh.snapshot.id, first.snapshot.id, 'a call without the id reads the moved source');
  assert.notDeepEqual(fresh.holdout, first.holdout);
  assert.deepEqual(pinned.holdout, first.holdout, 'the pinned follow-up reproduces the first score');
  assert.equal(pinned.snapshot.id, first.snapshot.id);
});

test('a snapshot is refused for another product, another source selection, or tampered bytes', async t => {
  const { dir, run } = setup(t);
  const { snapshot } = await run({});
  const tool = researchTools(createResearchJobs({ dbPath: join(dir, 'research.sqlite'), storePath: join(dir, 'store') }), {}).find(x => x.name === 'research_workspace');
  await assert.rejects(tool.handler({ product: 'pinechart', action: 'score', request_json: score, snapshot_id: snapshot.id }), /belongs to thelma/);
  await assert.rejects(run({ snapshot_id: snapshot.id, request_json: JSON.stringify({ ...JSON.parse(score), source: { symbol: 'Y' } }) }), /source differs/);
  await assert.rejects(run({ snapshot_id: 'f'.repeat(64) }), /Unknown or expired/);
  const db = new DatabaseSync(join(dir, 'research.sqlite')); db.prepare("UPDATE research_workspace_snapshots SET dataset=replace(dataset,'test feed','edited')").run(); db.close();
  await assert.rejects(run({ snapshot_id: snapshot.id }), /fingerprint mismatch/);
});

test('two source selections that map to the same rows get separate snapshots', async t => {
  const { run } = setup(t);
  const a = await run({ request_json: JSON.stringify({ ...JSON.parse(score), source: { label: 'a' } }) });
  const b = await run({ request_json: JSON.stringify({ ...JSON.parse(score), source: { label: 'b' } }) });
  assert.notEqual(a.snapshot.id, b.snapshot.id);
  const again = await run({ snapshot_id: a.snapshot.id, request_json: JSON.stringify({ ...JSON.parse(score), source: { label: 'a' } }) });
  assert.deepEqual(again.holdout, a.holdout, 'the first selection still replays after the second was pinned');
});

test('a pinned score survives more than thirty newer snapshots, legacy pruning and reopening', async t => {
  const {dir, path, jobs, run} = setup(t), first = await run({});
  const db = new DatabaseSync(join(dir, 'research.sqlite'));
  db.prepare('UPDATE research_workspace_snapshots SET last_used_at=0,created_at=0 WHERE id=?').run(first.snapshot.id);
  for (let i = 0; i < 32; i++) {
    writeFileSync(path, JSON.stringify(ledger(61 + i, 3 + i)));
    await run({});
  }
  // A still-running older release must not erase the pinned input either.
  db.prepare('DELETE FROM research_workspace_snapshots WHERE product=? AND id NOT IN (SELECT id FROM research_workspace_snapshots WHERE product=? ORDER BY last_used_at DESC,created_at DESC LIMIT ?)').run('thelma', 'thelma', 30);
  assert.equal(db.prepare('SELECT count(*) AS n FROM research_workspace_snapshots').get().n, 33);
  db.close(); await jobs.close();
  const reopened = createResearchJobs({dbPath: join(dir, 'research.sqlite'), storePath: join(dir, 'store')});
  try {
    const tool = researchTools(reopened, {thelma: path}).find(t => t.name === 'research_workspace');
    const retained = await tool.handler({product: 'thelma', action: 'score', request_json: score, snapshot_id: first.snapshot.id});
    assert.deepEqual(retained.holdout, first.holdout);
    assert.equal(retained.snapshot.rows, 60);
  } finally {await reopened.close();}
});

test('low disk blocks new snapshot bytes while retained snapshots remain usable', async t => {
  const {dir, path, jobs, run} = setup(t), first = await run({}), original = fs.statfsSync;
  fs.statfsSync = function(target, ...args) {return String(target) === dir ? {bavail: 0, bsize: 4096} : original(target, ...args);};
  syncBuiltinESMExports();
  try {
    writeFileSync(path, JSON.stringify(ledger(80, 50)));
    await assert.rejects(run({}), /Not enough free disk space/);
    assert.deepEqual((await run({snapshot_id: first.snapshot.id})).holdout, first.holdout);
    writeFileSync(path, JSON.stringify(ledger(60)));
    assert.equal((await run({})).snapshot.id, first.snapshot.id, 'an already retained dataset does not require another allocation');
  } finally {fs.statfsSync = original; syncBuiltinESMExports(); await jobs.close();}
});
