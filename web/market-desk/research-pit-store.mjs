// Optional independent archive of public market observations and revisions.
import { createHash } from 'node:crypto';
import { chmodSync, mkdirSync } from 'node:fs';
import { dirname } from 'node:path';
import { DatabaseSync } from 'node:sqlite';

const sources = { quote: 'robinhood/rhj/prices', pool: 'robinhood-chain/eth_call', stock_flow_15m: 'market-desk/stocks/flow' };
export function openResearchPitStore(path) {
  if (!path || path === ':memory:') throw new Error('An explicit durable archive path is required');
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  const db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;
    CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS observations (id INTEGER PRIMARY KEY, source TEXT NOT NULL, kind TEXT NOT NULL, key TEXT NOT NULL,
      observed_at REAL NOT NULL, learned_at REAL NOT NULL, published_at REAL, max_age_s REAL NOT NULL, value TEXT NOT NULL, value_digest TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS research_pit_lookup ON observations(kind,key,observed_at,learned_at);`);
  db.prepare('INSERT OR IGNORE INTO meta(key,value) VALUES (?,?)').run('schema', 'research-pit/v1');
  const prior = db.prepare('SELECT value_digest FROM observations WHERE source=? AND kind=? AND key=? AND observed_at=? ORDER BY id DESC LIMIT 1');
  const insert = db.prepare('INSERT INTO observations(source,kind,key,observed_at,learned_at,published_at,max_age_s,value,value_digest) VALUES(?,?,?,?,?,?,?,?,?)');
  const latest = db.prepare('SELECT source,kind,key,observed_at,learned_at,published_at,value,value_digest FROM observations WHERE source=? AND kind=? AND key=? AND observed_at<=? AND learned_at<=? AND (published_at IS NULL OR published_at<=?) ORDER BY observed_at DESC,learned_at DESC,id DESC LIMIT 1');
  return {
    record(rows) {
      let added = 0, rejected = 0, unsupported = 0;
      db.exec('BEGIN');
      try {
        for (const o of rows) {
          if (!o || sources[o.kind] !== o.source) { unsupported++; continue; }
          if (typeof o.key !== 'string' || !Number.isFinite(o.observed_at) || !Number.isFinite(o.fetched_at) || !Number.isFinite(o.max_age_s) || o.max_age_s <= 0 || o.observed_at > o.fetched_at || o.value === undefined) { rejected++; continue; }
          const published = o.published_at ?? null;
          if (published !== null && (!Number.isFinite(published) || published > o.fetched_at)) { rejected++; continue; }
          const value = JSON.stringify(o.value), digest = createHash('sha256').update(value).digest('hex');
          if (prior.get(o.source,o.kind,o.key,o.observed_at)?.value_digest === digest) continue;
          insert.run(o.source,o.kind,o.key,o.observed_at,o.fetched_at,published,o.max_age_s,value,digest); added++;
        }
        db.exec('COMMIT'); return { added, rejected, unsupported };
      } catch (error) { db.exec('ROLLBACK'); throw error; }
    },
    asOf(kind, key, at) {
      if (!sources[kind] || !Number.isFinite(at)) return null;
      const row = latest.get(sources[kind],kind,key,at,at,at);
      return row ? { ...row, value: JSON.parse(row.value) } : null;
    },
    close() { db.close(); },
  };
}
