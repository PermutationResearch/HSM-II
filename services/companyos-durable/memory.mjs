import { existsSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { Memory as MemoryCore } from "./memory-core.mjs";
export {
  DEFAULT_LIMITS,
  PLACEHOLDER,
  FALLBACK_MARK,
  byteLength,
  cutBytes,
  capText,
} from "./memory-core.mjs";

// Node host factory; the memory algorithm has no host imports.
export class Memory extends MemoryCore {
  /**
   * Read what an existing memory file says about itself without constructing a
   * Memory (which would start compressor calls): `null` when the file is absent,
   * `{ unreadable: true }` when it is not a memory database.
   */
  static peek(path) {
    if (!existsSync(path)) return null;
    let db;
    try {
      db = new DatabaseSync(path);
      const meta = (key) => {
        const row = db.prepare("SELECT value FROM meta WHERE key = ?").get(key);
        return row ? JSON.parse(row.value) : undefined;
      };
      // Messages without an entry (kind "world") are not projected from the conversation.
      const last = db
        .prepare(
          "SELECT kind, text, entry FROM messages WHERE entry IS NOT NULL ORDER BY i DESC LIMIT 1",
        )
        .get();
      return {
        projected: Number(meta("projected") ?? 0),
        anchor: meta("anchor"),
        origin: meta("origin"),
        count: db.prepare("SELECT COUNT(*) AS n FROM messages WHERE entry IS NOT NULL").get().n,
        last,
      };
    } catch {
      return { unreadable: true };
    } finally {
      db?.close();
    }
  }

  static open(path, { summarize, judge, limits, onEvent, now, namespace, codec } = {}) {
    const db = new DatabaseSync(path);
    try {
      if (namespace !== undefined && !/^[a-zA-Z0-9_]+$/.test(namespace))
        throw new Error("Invalid memory namespace.");
      const scoped =
        namespace === undefined
          ? db
          : {
              exec: (sql) => db.exec(scope(sql)),
              prepare: (sql) => db.prepare(scope(sql)),
              close: () => db.close(),
            };
      function scope(sql) {
        return sql.replace(
          /\b(messages|nodes|turns|meta|keys)\b/g,
          (table) => `child_${namespace}_${table}`,
        );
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
        CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS keys (key TEXT PRIMARY KEY, i INTEGER NOT NULL);`);
      return new Memory(scoped, { summarize, judge, limits, onEvent, now, codec });
    } catch (error) {
      db.close();
      throw error;
    }
  }
}
