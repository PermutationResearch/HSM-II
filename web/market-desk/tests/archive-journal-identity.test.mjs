import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { openHarnessStore } from '../harness-store.mjs';
import { archiveJournalBatch } from '../research/archive-journal.mjs';
import { quoteObs } from './harness-fixtures.mjs';

function setup(t) {
  const dir = mkdtempSync(join(tmpdir(), 'archive-identity-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const source = join(dir, 'journal.sqlite'), archive = join(dir, 'archive.sqlite');
  const journal = openHarnessStore(source);
  journal.record([{ ...quoteObs({ at: 100, mid: 100 }), source: 'robinhood/rhj/prices' }]);
  journal.close();
  const options = { source, archive, freeBytes: () => 1e10, minFree: 100 };
  assert.equal(archiveJournalBatch(options).added, 1);
  return { source, archive, options };
}
function changeIdentity(archive, identity) {
  const db = new DatabaseSync(archive);
  db.prepare("UPDATE meta SET value=? WHERE key='journal_identity'").run(identity);
  db.close();
}

test('a device change resumes only after verifying the saved journal history', t => {
  const { source, archive, options } = setup(t);
  const st = statSync(source);
  changeIdentity(archive, `${st.dev + 1}:${st.ino}`);
  const journal = openHarnessStore(source);
  journal.record([{ ...quoteObs({ at: 101, mid: 101 }), source: 'robinhood/rhj/prices' }]);
  journal.close();
  const result = archiveJournalBatch(options);
  assert.equal(result.added, 1);
  assert.equal(result.pending_records, 0);
  const db = new DatabaseSync(archive, { readOnly: true });
  assert.equal(db.prepare("SELECT value FROM meta WHERE key='journal_identity'").get().value, `${st.dev}:${st.ino}`);
  const audit = JSON.parse(db.prepare("SELECT value FROM meta WHERE key='journal_identity_reconciliation_latest'").get().value);
  assert.equal(audit.previous, `${st.dev + 1}:${st.ino}`);
  assert.equal(audit.current, `${st.dev}:${st.ino}`);
  assert.equal(audit.checkpoint, 1);
  db.close();
});

test('device change with altered history is refused without advancing the checkpoint', t => {
  const { source, archive, options } = setup(t);
  const st = statSync(source), old = `${st.dev + 1}:${st.ino}`;
  changeIdentity(archive, old);
  const journal = new DatabaseSync(source);
  journal.prepare('UPDATE observations SET value=? WHERE id=1').run('{"changed":true}');
  journal.close();
  assert.throws(() => archiveJournalBatch(options), /identity|history/i);
  const db = new DatabaseSync(archive, { readOnly: true });
  assert.equal(db.prepare("SELECT value FROM meta WHERE key='journal_identity'").get().value, old);
  assert.equal(db.prepare("SELECT value FROM meta WHERE key='journal_checkpoint'").get().value, '1');
  db.close();
});

test('a different journal inode is refused', t => {
  const { source, archive, options } = setup(t);
  const st = statSync(source);
  changeIdentity(archive, `${st.dev}:${st.ino + 1}`);
  assert.throws(() => archiveJournalBatch(options), /identity/i);
});
