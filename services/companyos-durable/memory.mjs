import { DatabaseSync } from "node:sqlite";
import { Memory as MemoryCore } from "./memory-core.mjs";
export { DEFAULT_LIMITS, PLACEHOLDER, byteLength, cutBytes, capText } from "./memory-core.mjs";

// Node host factory; the memory algorithm has no host imports.
export class Memory extends MemoryCore {
  static open(path, { summarize, judge, limits, onEvent, now, namespace } = {}) {
    const db = new DatabaseSync(path);
    try {
      if (namespace !== undefined && !/^[a-zA-Z0-9_]+$/.test(namespace)) throw new Error("Invalid memory namespace.");
      const scoped = namespace === undefined ? db : {
        exec: sql => db.exec(scope(sql)),
        prepare: sql => db.prepare(scope(sql)),
        close: () => db.close(),
      };
      function scope(sql) {
        return sql.replace(/\b(messages|nodes|turns|meta)\b/g, table => `child_${namespace}_${table}`);
      }
      db.exec("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;");
      scoped.exec(`
        CREATE TABLE IF NOT EXISTS messages (
          i INTEGER PRIMARY KEY, kind TEXT NOT NULL, text TEXT NOT NULL,
          size INTEGER NOT NULL, date TEXT NOT NULL, entry INTEGER);
        CREATE TABLE IF NOT EXISTS nodes (
          l INTEGER NOT NULL, i INTEGER NOT NULL, text TEXT NOT NULL, size INTEGER NOT NULL,
          PRIMARY KEY (l, i));
        CREATE TABLE IF NOT EXISTS turns (entry INTEGER PRIMARY KEY, parts TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);`);
      return new Memory(scoped, { summarize, judge, limits, onEvent, now });
    } catch (error) { db.close(); throw error; }
  }

}
