// Source health (2026-11-08): one cheap read from every data source, timed, with the result kept in
// <home>/source-health.sqlite so a failing source shows when it last worked. Probes are passed in by the caller.
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { performance } from 'node:perf_hooks';

export function createSourceHealth({ home, probes, now = () => Date.now(), timeoutMs = 12_000, slowMs = 4_000 }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'source-health.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec('CREATE TABLE IF NOT EXISTS checks (source TEXT NOT NULL, at INTEGER NOT NULL, status TEXT NOT NULL, ms INTEGER, error TEXT); CREATE INDEX IF NOT EXISTS checks_by_source ON checks(source, at);');
  const sec = () => Math.floor(now() / 1000);
  async function probe(name) {
    const t0 = performance.now(), elapsed = () => Math.round(performance.now() - t0);
    try {
      await Promise.race([probes[name](), new Promise((_, reject) => setTimeout(() => reject(new Error(`no answer in ${timeoutMs / 1000} s`)), timeoutMs).unref?.())]);
      const ms = elapsed();
      return { source: name, status: ms > slowMs ? 'slow' : 'ok', ms, error: null };
    } catch (e) { return { source: name, status: 'failed', ms: elapsed(), error: String(e.message || e).slice(0, 200) }; }
  }
  async function check({ sources } = {}) {
    const names = (sources?.length ? sources : Object.keys(probes)).filter(n => probes[n]), results = [];
    for (let i = 0; i < names.length; i += 4) results.push(...await Promise.all(names.slice(i, i + 4).map(probe)));
    const at = sec(), insert = db.prepare('INSERT INTO checks (source, at, status, ms, error) VALUES (?, ?, ?, ?, ?)');
    for (const r of results) insert.run(r.source, at, r.status, r.ms, r.error);
    const lastOk = db.prepare("SELECT MAX(at) at FROM checks WHERE source=? AND status!='failed'");
    const rows = results.map(r => ({ ...r, last_ok_at: lastOk.get(r.source).at ?? null })).sort((a, b) => ['failed', 'slow', 'ok'].indexOf(a.status) - ['failed', 'slow', 'ok'].indexOf(b.status) || a.source.localeCompare(b.source));
    return { kind: 'source_health', checked_at: at, sources: rows, summary: { ok: rows.filter(r => r.status === 'ok').length, slow: rows.filter(r => r.status === 'slow').length, failed: rows.filter(r => r.status === 'failed').length },
      note: `One small live read per source; slow is over ${slowMs / 1000} s. A failed source names its error and when it last answered here.` };
  }
  const tools = () => [{ name: 'source_health', description: `Check every data source with one small live read (${Object.keys(probes).length} sources): ok, slow or failed, the time taken, the error, and when it last worked. Optionally only the named sources.`,
    inputSchema: { type: 'object', properties: { sources: { type: 'array', items: { type: 'string', enum: Object.keys(probes) }, maxItems: 40 } }, additionalProperties: false }, handler: check }];
  return { tools, check, close: () => db.close() };
}
