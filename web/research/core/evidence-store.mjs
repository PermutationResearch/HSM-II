// Evidence store (2026-11-08): every tool result the research agent receives is kept by a content handle
// (ev_ + 16 hex of its SHA-256) in <home>/evidence.sqlite, so a digest shown to the model can be zoomed later, a
// run_code receipt points at the exact inner result, and a handoff packet carries handles instead of prose. Rows are
// immutable; identical results share one row.
import { chmodSync, mkdirSync, readFileSync, writeFileSync, renameSync, unlinkSync, existsSync, statfsSync } from 'node:fs';
import { join } from 'node:path';
import { createHash, randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { digest, zoom } from './output-shape.mjs';

const HANDLE = /^ev_[0-9a-f]{16}$/;

export const evidenceHandle = (tool, args, body) => `ev_${createHash('sha256').update(`${tool}\n${JSON.stringify(args)}\n${body}`).digest('hex').slice(0, 16)}`;

// Chat tool rows by reference: {name, args, evidence_id} when the store holds that exact result, packed
// only if it reads back byte for byte; anything else stays inline (web/research/AGENTS.md).
export function packToolRow(text, store) {
  if (!store || typeof text !== 'string') return text;
  let row; try { row = JSON.parse(text); } catch { return text; }
  if (Object.keys(row ?? {}).join() !== 'name,args,payload') return text;
  const body = JSON.stringify(row.payload ?? null), id = evidenceHandle(row.name, row.args, body);
  if (!store.has(id)) return text;
  const packed = JSON.stringify({ name: row.name, args: row.args, evidence_id: id });
  return unpackToolRow(packed, store) === text ? packed : text;
}
/** The row as written; a missing handle reads as an unavailable result. */
export function unpackToolRow(text, store) {
  if (typeof text !== 'string' || !text.includes('"evidence_id"')) return text;
  let row; try { row = JSON.parse(text); } catch { return text; }
  if (Object.keys(row ?? {}).join() !== 'name,args,evidence_id' || !HANDLE.test(row.evidence_id)) return text;
  let payload;
  try { payload = store.get(row.evidence_id).payload; } catch { payload = { kind: 'evidence_unavailable', evidence_id: row.evidence_id, note: `Result not available (evidence ${row.evidence_id}).` } }
  return JSON.stringify({ name: row.name, args: row.args, payload });
}

export function createEvidenceStore({ home, now = () => Date.now(), maxBytes = 8_000_000 }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'evidence.sqlite'), db = new DatabaseSync(path), blobDir = join(home, 'evidence-blobs');
  chmodSync(path, 0o600);
  db.exec(`PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS evidence (id TEXT PRIMARY KEY, tool TEXT NOT NULL, args TEXT NOT NULL, body TEXT NOT NULL, bytes INTEGER NOT NULL, created_at INTEGER NOT NULL, thread_id TEXT);
    CREATE TABLE IF NOT EXISTS evidence_spills (id TEXT PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS evidence_tainted_threads (thread_id TEXT PRIMARY KEY);
    CREATE TRIGGER IF NOT EXISTS evidence_frozen BEFORE UPDATE ON evidence BEGIN SELECT RAISE(ABORT, 'evidence is immutable'); END;`);
  const markTainted = db.prepare('INSERT OR IGNORE INTO evidence_tainted_threads(thread_id) VALUES (?)');
  const spillInsert = db.prepare('INSERT OR IGNORE INTO evidence_spills(id) VALUES (?)');
  const spillExists = db.prepare('SELECT 1 FROM evidence_spills WHERE id=?');
  const insert = db.prepare('INSERT OR IGNORE INTO evidence (id, tool, args, body, bytes, created_at, thread_id) VALUES (?, ?, ?, ?, ?, ?, ?)');

  /** Keep one result; returns its handle (the same handle for the same tool, arguments and result). */
  function put({ tool, args = {}, payload, threadId = null }) {
    const body = JSON.stringify(payload ?? null);
    const bytes = Buffer.byteLength(body, 'utf8');
    const id = evidenceHandle(tool, args, body);
    let stored = body;
    if (bytes > maxBytes) {
      const fs = statfsSync(home);
      if (fs.bavail * fs.bsize - bytes < 3 * 1024 ** 3) throw new Error('Not enough free disk space to retain evidence');
      mkdirSync(blobDir, { recursive: true, mode: 0o700 });
      const file = join(blobDir, `${id}.json`);
      if (existsSync(file)) { if (readFileSync(file, 'utf8') !== body) throw new Error('Evidence spill does not match its handle'); }
      else { const temporary=join(blobDir, `.${id}.${randomUUID()}.tmp`); try { writeFileSync(temporary, body, { flag:'wx',mode:0o600 }); renameSync(temporary,file); } finally { try { unlinkSync(temporary); } catch (error) { if(error.code!=='ENOENT') throw error; } } }
      stored = JSON.stringify({ evidence_blob: id });
    }
    db.exec('BEGIN IMMEDIATE');try {
      insert.run(id, String(tool), JSON.stringify(args ?? {}), stored, bytes, now(), threadId);
      if (bytes > maxBytes) spillInsert.run(id);
      if (threadId) markTainted.run(threadId);
      db.exec('COMMIT');
    } catch (error) { db.exec('ROLLBACK'); throw error; }
    return id;
  }
  function get(id) {
    if (!HANDLE.test(String(id))) throw new Error('evidence_id looks like ev_ followed by 16 hex characters');
    const row = db.prepare('SELECT * FROM evidence WHERE id=?').get(id);
    if (!row) throw new Error(`No evidence ${id} on this desk`);
    const body = JSON.parse(row.body);
    let payload=body;
    if (spillExists.get(id)) { const stored=readFileSync(join(blobDir, `${id}.json`), 'utf8'); if(evidenceHandle(row.tool,JSON.parse(row.args),stored)!==id)throw new Error('Evidence spill integrity check failed'); payload=JSON.parse(stored); }
    return { id: row.id, tool: row.tool, args: JSON.parse(row.args), payload, untrusted_source: true, bytes: row.bytes, created_at: Math.floor(row.created_at / 1000), thread_id: row.thread_id };
  }
  /** A short description of a handle for packets and receipts. */
  function describe(id) { const e = get(id); return { id, tool: e.tool, args: e.args, kind: e.payload?.kind ?? e.payload?.schema ?? null, bytes: e.bytes, created_at: e.created_at }; }

  const tools = () => [{ name: 'zoom_evidence', description: 'Read part of an earlier tool result by its evidence_id (from a digest, a run_code receipt or a handoff packet): give a path such as rows, events.0.markets or summary.last, and offset/limit to page through a list. Use instead of calling the tool again.',
    inputSchema: { type: 'object', properties: { evidence_id: { type: 'string', pattern: '^ev_[0-9a-f]{16}$' }, path: { type: 'string', maxLength: 200 }, offset: { type: 'integer', minimum: 0 }, limit: { type: 'integer', minimum: 1, maximum: 200 } }, required: ['evidence_id'], additionalProperties: false },
    annotations: { readOnlyHint: true }, handler: ({ evidence_id, path = '', offset, limit }) => { const e = get(evidence_id); return { kind: 'evidence_zoom', evidence_id, tool: e.tool, args: e.args, ...zoom(e.payload, { path, offset, limit }) }; } }];
  /** Handles kept in one conversation, newest first (for handoff receipts). */
  const list = ({ threadId, limit = 40 } = {}) => db.prepare('SELECT id, tool, args, bytes, created_at FROM evidence WHERE thread_id IS ? ORDER BY created_at DESC LIMIT ?').all(threadId ?? null, Math.min(Math.max(limit, 1), 200))
    .map(r => ({ id: r.id, tool: r.tool, args: JSON.parse(r.args), bytes: r.bytes, created_at: Math.floor(r.created_at / 1000) }));
  const has = id => HANDLE.test(String(id)) && !!db.prepare('SELECT 1 FROM evidence WHERE id=?').get(id);
  return { put, get, has, describe, list, isThreadTainted: id => !!id && !!db.prepare('SELECT 1 FROM evidence_tainted_threads WHERE thread_id=?').get(id), digestOf: id => digest(get(id).payload), tools, close: () => db.close() };
}
