// OptChat memory over Durable Object SQLite.
//
// The log is append-only and dense: message i is the i-th thing said in the
// chat. Over it grows a purely binary tree of one-line summaries: node (l, i)
// covers messages [i*2^l, (i+1)*2^l), and a parent exists only after both of
// its children. The view is a list of nodes that tiles the whole log, oldest
// first, and is kept under a byte budget by merging the most "due" adjacent
// pair into its (already built) parent. Nothing is ever deleted: a merged part
// can always be zoomed back into its children, down to the verbatim message.
//
// Ranking, batching and byte counting follow the reference port
// (services/companyos-durable/memory-core.mjs) and are checked against
// docs/company-os/optchat.v1.conformance.json.

export const OPTCHAT_ALGORITHM = "optchat-binary-v1";
export const UNBUILT_PLACEHOLDER = "(not summarized yet: zoom it)";

export type Kind = "user" | "talk" | "tool" | "echo" | "note" | "world";
export const KINDS: readonly Kind[] = ["user", "talk", "tool", "echo", "note", "world"];

export type MemoryConfig = {
  /** Target size in UTF-8 bytes of one summary line. */
  readonly node: number;
  /** Byte budget of the view. */
  readonly view: number;
  /** Compactor attempts per node before keeping the shortest try. */
  readonly tries: number;
  /** Maximum characters of one logged tool result (head and tail kept). */
  readonly cap: number;
  /** Compactor calls running at once. */
  readonly jobs: number;
  /** Wait before retrying a failed node. */
  readonly retryMs: number;
};

export const DEFAULT_MEMORY_CONFIG: MemoryConfig = {
  node: 512,
  view: 128_000,
  tries: 5,
  cap: 30_000,
  jobs: 8,
  retryMs: 10_000,
};

export type Message = {
  readonly i: number;
  readonly kind: Kind;
  readonly text: string;
  readonly size: number;
  readonly date: string;
};

export type NodeRecord = {
  readonly level: number;
  readonly idx: number;
  readonly start: number;
  readonly end: number;
  readonly text: string;
  readonly size: number;
  readonly free: boolean;
  readonly tries: number;
};

export type Part = { readonly level: number; readonly idx: number };

const encoder = new TextEncoder();
const decoder = new TextDecoder();

export function utf8Bytes(text: string): number {
  return encoder.encode(text).length;
}

/** Cut `text` to at most `limit` UTF-8 bytes without splitting a character. */
export function cutUtf8(text: string, limit: number): string {
  const bytes = encoder.encode(text);
  if (bytes.length <= limit) return text;
  let cut = decoder.decode(bytes.subarray(0, limit));
  while (cut.endsWith("�")) cut = cut.slice(0, -1);
  return cut;
}

/** Keep the head and tail of an over-long tool result, noting what was cut. */
export function capText(text: string, cap: number): string {
  if (text.length <= cap) return text;
  const keep = Math.max(0, cap - 80);
  const head = text.slice(0, Math.ceil(keep / 2));
  const tail = text.slice(text.length - Math.floor(keep / 2));
  return `${head}\n[... ${text.length - head.length - tail.length} characters cut ...]\n${tail}`;
}

export function partStart(part: Part): number {
  return part.idx * 2 ** part.level;
}

export function partCount(part: Part): number {
  return 2 ** part.level;
}

/** Newlines shown as spaces, so a line stays one line. */
function flat(text: string): string {
  return text.replace(/\r?\n/g, " ");
}

const CHAT_WRAPPER_BYTES = utf8Bytes("<chat>\n</chat>");

/** Bytes of one rendered view line, `${start}+${n}|${flat(text)}` and its newline. */
function lineBytes(part: Part, text: string): number {
  return utf8Bytes(`${partStart(part)}+${partCount(part)}|${flat(text)}\n`);
}

/**
 * Index of the most due adjacent sibling pair in `parts` whose parent
 * `isBuilt(level, idx)` reports built, or -1. A pair is due by the age of its
 * LAST message, (T - last) / 2^l; equal pairs go to the oldest.
 */
export function mostDuePair(parts: readonly Part[], total: number, isBuilt: (level: number, idx: number) => boolean): number {
  let best = -1;
  let bestDue = -Infinity;
  for (let k = 0; k + 1 < parts.length; k++) {
    const a = parts[k]!;
    const b = parts[k + 1]!;
    if (a.level !== b.level || a.idx % 2 !== 0 || b.idx !== a.idx + 1 || !isBuilt(a.level + 1, a.idx / 2)) continue;
    const last = (a.idx + 2) * 2 ** a.level - 1;
    const due = (total - last) / 2 ** a.level;
    if (due > bestDue) {
      bestDue = due;
      best = k;
    }
  }
  return best;
}

/** `line` is the part's rendered line bytes; an unbuilt part renders the placeholder. */
type ViewPart = Part & { line: number; built: boolean };

/**
 * Schema. Triggers make the history tables append-only inside the database, so
 * no code path (including a future self-modified one) can rewrite memory.
 */
const SCHEMA = `
CREATE TABLE IF NOT EXISTS optchat_messages (
  i INTEGER PRIMARY KEY,
  kind TEXT NOT NULL CHECK (kind IN (${KINDS.map((kind) => `'${kind}'`).join(",")})),
  text TEXT NOT NULL,
  size INTEGER NOT NULL,
  date TEXT NOT NULL,
  source_key TEXT NOT NULL UNIQUE
);
CREATE TRIGGER IF NOT EXISTS optchat_messages_dense BEFORE INSERT ON optchat_messages
WHEN NEW.i <> (SELECT COUNT(*) FROM optchat_messages)
BEGIN SELECT RAISE(ABORT, 'optchat log is dense and append-only'); END;
CREATE TRIGGER IF NOT EXISTS optchat_messages_no_update BEFORE UPDATE ON optchat_messages
BEGIN SELECT RAISE(ABORT, 'optchat log is append-only'); END;
CREATE TRIGGER IF NOT EXISTS optchat_messages_no_delete BEFORE DELETE ON optchat_messages
BEGIN SELECT RAISE(ABORT, 'optchat log is append-only'); END;

CREATE TABLE IF NOT EXISTS optchat_nodes (
  level INTEGER NOT NULL CHECK (level BETWEEN 0 AND 52),
  idx INTEGER NOT NULL CHECK (idx >= 0),
  start_i INTEGER NOT NULL,
  end_i INTEGER NOT NULL,
  text TEXT NOT NULL CHECK (length(text) > 0),
  size INTEGER NOT NULL,
  source_digest TEXT NOT NULL,
  algorithm_version TEXT NOT NULL,
  free INTEGER NOT NULL,
  tries INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  PRIMARY KEY (level, idx),
  CHECK (start_i = idx * (1 << level) AND end_i = start_i + (1 << level))
);
CREATE TRIGGER IF NOT EXISTS optchat_nodes_sources BEFORE INSERT ON optchat_nodes
WHEN (NEW.level = 0 AND NOT EXISTS (SELECT 1 FROM optchat_messages WHERE i = NEW.idx))
  OR (NEW.level > 0 AND (SELECT COUNT(*) FROM optchat_nodes
        WHERE level = NEW.level - 1 AND idx IN (2 * NEW.idx, 2 * NEW.idx + 1)) <> 2)
BEGIN SELECT RAISE(ABORT, 'optchat node requires its sources'); END;
CREATE TRIGGER IF NOT EXISTS optchat_nodes_no_update BEFORE UPDATE ON optchat_nodes
BEGIN SELECT RAISE(ABORT, 'optchat tree nodes are immutable'); END;
CREATE TRIGGER IF NOT EXISTS optchat_nodes_no_delete BEFORE DELETE ON optchat_nodes
BEGIN SELECT RAISE(ABORT, 'optchat tree nodes are immutable'); END;

CREATE TABLE IF NOT EXISTS optchat_view (
  start_i INTEGER PRIMARY KEY,
  level INTEGER NOT NULL
);

-- The active batch target of the view (key 'view_target'), absent between batches.
CREATE TABLE IF NOT EXISTS optchat_meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS optchat_failures (
  level INTEGER NOT NULL,
  idx INTEGER NOT NULL,
  error TEXT NOT NULL,
  attempts INTEGER NOT NULL,
  first_failed_at TEXT NOT NULL,
  last_failed_at TEXT NOT NULL,
  PRIMARY KEY (level, idx)
);
`;

async function sha256Hex(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", encoder.encode(text));
  return [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** A Company OS living-world ledger event, as `GET .../world/events` returns it. */
export type WorldEvent = {
  readonly id: string;
  readonly kind: string;
  readonly name?: string | null;
  readonly version_id?: string | null;
  readonly actor?: string | null;
  readonly actor_kind?: string | null;
  readonly payload?: Record<string, unknown> | null;
  readonly created_at?: string | null;
};

const WORLD_TEXT_LIMIT = 400;

function jsonText(value: unknown, limit: number): string {
  const text = JSON.stringify(value) ?? "null";
  return text.length > limit ? `${text.slice(0, limit)}...` : text;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** `v2` when the event carries a version number, else a short version id. */
function worldVersion(event: WorldEvent, key = "version", idKey?: string): string {
  const number = event.payload?.[key];
  if (typeof number === "number" && Number.isInteger(number)) return `v${number}`;
  const id = idKey ? event.payload?.[idKey] : event.version_id;
  return typeof id === "string" && id ? `version ${id.slice(0, 8)}` : "";
}

/**
 * The text of the `world` message for a ledger event; the log line is
 * `world: <text>`, e.g. `world: accepted invoice-total v2 by alice` or
 * `world: invoice-total call failed: division by zero (args [10,0])`.
 */
export function worldEventText(event: WorldEvent): string {
  const name = event.name?.trim() || "(expression)";
  const by = event.actor ? ` by ${event.actor}` : "";
  const payload = isRecord(event.payload) ? event.payload : {};
  if (event.kind.startsWith("repair_")) {
    const refs = ["episode_id", "bead_id", "task_id", "candidate_version_id", "verification_id", "receipt_id"]
      .flatMap((key) => typeof payload[key] === "string" ? [`${key}=${payload[key]}`] : []);
    return `${event.kind.replace(/_/g, " ")} ${name}${refs.length ? ` (${refs.join(", ")})` : ""}`.slice(0, WORLD_TEXT_LIMIT);
  }
  const version = worldVersion(event);
  const versioned = version ? `${name} ${version}` : name;
  let text: string;
  switch (event.kind) {
    case "call_failed": {
      const error = isRecord(payload.error) ? payload.error : {};
      const reason = typeof error.message === "string" && error.message ? error.message : typeof error.kind === "string" ? error.kind : "unknown error";
      const args = payload.args === undefined ? "" : ` (args ${jsonText(payload.args, 120)})`;
      text = `${name} call failed: ${reason}${args}`;
      break;
    }
    case "called":
      text = `${name} called${by}`;
      break;
    case "requested":
      text = `requested${typeof payload.intent === "string" && payload.intent ? `: ${payload.intent}` : ` ${name}`}${by}`;
      break;
    case "proposed": {
      const checks = payload.checks_passed === true ? "checks passed" : payload.checks_passed === false ? "checks failed" : "";
      const repairs = typeof payload.repairs_version_id === "string" ? `, repairs ${payload.repairs_version_id.slice(0, 8)}` : "";
      text = `proposed ${versioned}${by}${checks ? ` (${checks}${repairs})` : repairs ? ` (${repairs.slice(2)})` : ""}`;
      break;
    }
    case "rolled_back": {
      const to = typeof payload.to_version_id === "string" ? ` to version ${payload.to_version_id.slice(0, 8)}` : "";
      text = `rolled back ${name}${to}${by}`;
      break;
    }
    case "accepted":
    case "rejected":
    case "retired": {
      const note = typeof payload.note === "string" && payload.note.trim() ? `: ${payload.note.trim()}` : "";
      text = `${event.kind.replace("_", " ")} ${versioned}${by}${note}`;
      break;
    }
    default:
      text = `${event.kind.replace(/_/g, " ")} ${versioned}${by}`;
  }
  const line = flat(text);
  return line.length > WORLD_TEXT_LIMIT ? `${line.slice(0, WORLD_TEXT_LIMIT)}...` : line;
}

/** Run `fn` as one atomic unit; Durable Objects pass `transactionSync`. */
export type Atomic = <T>(fn: () => T) => T;

export class OptChatMemory {
  private parts: ViewPart[] | undefined;

  constructor(
    private readonly sql: SqlStorage,
    readonly config: MemoryConfig = DEFAULT_MEMORY_CONFIG,
    private readonly now: () => Date = () => new Date(),
    atomic: Atomic = (fn) => fn(),
  ) {
    atomic(() => {
      this.migrateKinds();
      this.sql.exec(SCHEMA);
    });
  }

  /**
   * Databases created before the `world` kind have a CHECK on `kind` that
   * SQLite cannot alter in place. Rebuild the messages table by copy: nothing
   * is renamed (the nodes trigger names the table), every row keeps its id and
   * source key, and the append-only triggers are recreated by SCHEMA. Atomic:
   * a row-count mismatch throws and rolls the rebuild back.
   */
  private migrateKinds(): void {
    const existing = this.sql
      .exec<{ sql: string }>("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'optchat_messages'")
      .toArray()[0];
    if (!existing || KINDS.every((kind) => existing.sql.includes(`'${kind}'`))) return;
    const before = Number(this.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM optchat_messages").one().n);
    this.sql.exec("DROP TABLE IF EXISTS optchat_messages_copy");
    this.sql.exec("CREATE TABLE optchat_messages_copy AS SELECT i, kind, text, size, date, source_key FROM optchat_messages");
    this.sql.exec("DROP TABLE optchat_messages");
    this.sql.exec(SCHEMA);
    this.sql.exec("INSERT INTO optchat_messages (i, kind, text, size, date, source_key) SELECT i, kind, text, size, date, source_key FROM optchat_messages_copy ORDER BY i");
    const after = Number(this.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM optchat_messages").one().n);
    if (after !== before) throw new Error(`optchat kind migration lost messages: ${before} before, ${after} after`);
    this.sql.exec("DROP TABLE optchat_messages_copy");
  }

  /**
   * Append one `world` message per Company OS world event, oldest first,
   * keyed by the event id (`world:<id>`): an event already projected is
   * skipped, so repeated or overlapping fetches never duplicate it. The
   * message is dated by the event, not by the projection.
   */
  projectWorldEvents(events: readonly WorldEvent[]): { appended: number; skipped: number } {
    const ordered = events
      .map((event, index) => ({ event, index, at: Date.parse(event?.created_at ?? "") }))
      .filter(({ event }) => event && typeof event.id === "string" && event.id && typeof event.kind === "string" && event.kind)
      .sort((a, b) => (Number.isFinite(a.at) && Number.isFinite(b.at) ? a.at - b.at : 0) || b.index - a.index);
    let appended = 0;
    for (const { event, at } of ordered) {
      const result = this.append("world", worldEventText(event), `world:${event.id}`, Number.isFinite(at) ? new Date(at) : undefined);
      if (!result.duplicate) appended++;
    }
    return { appended, skipped: events.length - appended };
  }

  /** Number of messages in the log (T). */
  count(): number {
    return Number(this.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM optchat_messages").one().n);
  }

  message(i: number): Message | undefined {
    const row = this.sql
      .exec<{ i: number; kind: Kind; text: string; size: number; date: string }>(
        "SELECT i, kind, text, size, date FROM optchat_messages WHERE i = ?",
        i,
      )
      .toArray()[0];
    return row ? { ...row, i: Number(row.i), size: Number(row.size) } : undefined;
  }

  hasSource(sourceKey: string): boolean {
    return this.sql.exec("SELECT 1 FROM optchat_messages WHERE source_key = ?", sourceKey).toArray().length > 0;
  }

  /**
   * Append one message. Idempotent by `sourceKey`: a replayed projection of the
   * same transcript entry returns the existing id instead of a duplicate.
   */
  append(kind: Kind, text: string, sourceKey: string, date?: Date): { i: number; duplicate: boolean } {
    if (!KINDS.includes(kind)) throw new Error(`unknown message kind ${kind}`);
    const existing = this.sql
      .exec<{ i: number }>("SELECT i FROM optchat_messages WHERE source_key = ?", sourceKey)
      .toArray()[0];
    if (existing) return { i: Number(existing.i), duplicate: true };
    // The contract caps every kind, not only tool results.
    const body = capText(text, this.config.cap);
    const i = this.count();
    const line = `${kind}: ${body}`;
    this.sql.exec(
      "INSERT INTO optchat_messages (i, kind, text, size, date, source_key) VALUES (?, ?, ?, ?, ?, ?)",
      i,
      kind,
      body,
      utf8Bytes(line),
      (date ?? this.now()).toISOString(),
      sourceKey,
    );
    const view = this.loadView();
    this.sql.exec("INSERT INTO optchat_view (start_i, level) VALUES (?, 0)", i);
    view.push({ level: 0, idx: i, line: lineBytes({ level: 0, idx: i }, UNBUILT_PLACEHOLDER), built: false });
    // An active batch keeps merging as lines append; a new one waits for the leaf.
    this.fit();
    // A short message is its own level-0 line, verbatim, with no model call.
    if (utf8Bytes(line) <= this.config.node) {
      this.insertNode(0, i, line, { free: true, tries: 0, digest: "" });
      this.fit();
    }
    return { i, duplicate: false };
  }

  node(level: number, idx: number): NodeRecord | undefined {
    const row = this.sql
      .exec<{ level: number; idx: number; start_i: number; end_i: number; text: string; size: number; free: number; tries: number }>(
        "SELECT level, idx, start_i, end_i, text, size, free, tries FROM optchat_nodes WHERE level = ? AND idx = ?",
        level,
        idx,
      )
      .toArray()[0];
    if (!row) return undefined;
    return {
      level: Number(row.level),
      idx: Number(row.idx),
      start: Number(row.start_i),
      end: Number(row.end_i),
      text: row.text,
      size: Number(row.size),
      free: Number(row.free) === 1,
      tries: Number(row.tries),
    };
  }

  built(level: number, idx: number): boolean {
    return this.sql.exec("SELECT 1 FROM optchat_nodes WHERE level = ? AND idx = ?", level, idx).toArray().length > 0;
  }

  /** Store a built node (the compactor's output) and refit the view. */
  async putNode(level: number, idx: number, text: string, meta: { free: boolean; tries: number }): Promise<void> {
    if (this.built(level, idx)) return;
    const digest = await sha256Hex(this.sourceText(level, idx));
    // Re-check after the await: another job may have finished the same node.
    if (this.built(level, idx)) return;
    this.insertNode(level, idx, text, { ...meta, digest });
    this.sql.exec("DELETE FROM optchat_failures WHERE level = ? AND idx = ?", level, idx);
    this.fit();
  }

  private insertNode(level: number, idx: number, text: string, meta: { free: boolean; tries: number; digest: string }): void {
    const start = idx * 2 ** level;
    this.sql.exec(
      `INSERT INTO optchat_nodes (level, idx, start_i, end_i, text, size, source_digest, algorithm_version, free, tries, created_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      level,
      idx,
      start,
      start + 2 ** level,
      text,
      utf8Bytes(text),
      meta.digest,
      OPTCHAT_ALGORITHM,
      meta.free ? 1 : 0,
      meta.tries,
      this.now().toISOString(),
    );
    const part = this.loadView().find((candidate) => candidate.level === level && candidate.idx === idx);
    if (part) {
      part.built = true;
      part.line = lineBytes(part, text);
    }
  }

  /** The exact text a node summarizes: the message, or its two children's lines. */
  sourceText(level: number, idx: number): string {
    if (level === 0) {
      const message = this.message(idx);
      if (!message) throw new Error(`message ${idx} does not exist`);
      return `${message.kind}: ${message.text}`;
    }
    const left = this.node(level - 1, 2 * idx);
    const right = this.node(level - 1, 2 * idx + 1);
    if (!left || !right) throw new Error(`node ${level}/${idx} is missing a child`);
    return `${left.text}\n${right.text}`;
  }

  private loadView(): ViewPart[] {
    if (this.parts) return this.parts;
    const rows = this.sql
      .exec<{ start_i: number; level: number; text: string | null }>(
        `SELECT v.start_i, v.level, n.text FROM optchat_view v
         LEFT JOIN optchat_nodes n ON n.level = v.level AND n.idx = v.start_i / (1 << v.level)
         ORDER BY v.start_i`,
      )
      .toArray();
    this.parts = rows.map((row) => {
      const level = Number(row.level);
      const part = { level, idx: Number(row.start_i) / 2 ** level };
      const built = row.text !== null;
      return { ...part, built, line: lineBytes(part, built ? row.text! : UNBUILT_PLACEHOLDER) };
    });
    return this.parts;
  }

  /** Current view parts, oldest first. */
  view(): Part[] {
    return this.loadView().map(({ level, idx }) => ({ level, idx }));
  }

  /** Bytes of the rendered `<chat>` block: every `id+n|line` with its newline, plus the wrapper. */
  viewBytes(): number {
    return this.loadView().reduce((total, part) => total + part.line, CHAT_WRAPPER_BYTES);
  }

  /** The active batch target, or undefined between batches. */
  viewTarget(): number | undefined {
    const row = this.sql.exec<{ value: string }>("SELECT value FROM optchat_meta WHERE key = 'view_target'").toArray()[0];
    const value = row ? Number(row.value) : undefined;
    return value !== undefined && Number.isFinite(value) && value > 0 ? value : undefined;
  }

  private setViewTarget(target: number | undefined): void {
    if (target === undefined) this.sql.exec("DELETE FROM optchat_meta WHERE key = 'view_target'");
    else this.sql.exec("INSERT INTO optchat_meta (key, value) VALUES ('view_target', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value", String(target));
  }

  /** True when every line of the view is a built summary. */
  settled(): boolean {
    return this.loadView().every((part) => part.built);
  }

  /**
   * Batch reduction (the sawtooth): once the rendered view passes the budget
   * and every line is built, merge the most due built pairs until it is at
   * most half the budget. A batch that runs out of built parents stays active
   * (persisted) and resumes after the next build or append; one with no
   * sibling pair left ends. Between batches lines only append, so the view's
   * prefix stays byte-identical. Parts are never split.
   */
  private fit(): void {
    const parts = this.loadView();
    const total = this.count();
    let target = this.viewTarget();
    const before = target;
    let bytes = this.viewBytes();
    // A placeholder is not the line's size: start a batch only once every line is built.
    if (target === undefined && bytes > this.config.view && parts.every((part) => part.built)) target = this.config.view / 2;
    while (target !== undefined && bytes > target) {
      const best = mostDuePair(parts, total, (level, idx) => this.built(level, idx));
      if (best < 0) break; // resume once a parent is built
      const a = parts[best]!;
      const b = parts[best + 1]!;
      const parent = { level: a.level + 1, idx: a.idx / 2 };
      this.sql.exec("DELETE FROM optchat_view WHERE start_i IN (?, ?)", partStart(a), partStart(b));
      this.sql.exec("INSERT INTO optchat_view (start_i, level) VALUES (?, ?)", partStart(a), parent.level);
      const merged = { ...parent, built: true, line: lineBytes(parent, this.node(parent.level, parent.idx)!.text) };
      parts.splice(best, 2, merged);
      bytes += merged.line - a.line - b.line;
    }
    const active = target !== undefined && bytes > target && mostDuePair(parts, total, () => true) >= 0;
    const after = active ? target : undefined;
    if (after !== before) this.setViewTarget(after);
  }

  /** First message whose view line is not yet built, or T when the view is settled. */
  first(): number {
    for (const part of this.loadView()) if (!part.built) return partStart(part);
    return this.count();
  }

  private lineText(part: Part): string {
    return this.node(part.level, part.idx)?.text ?? UNBUILT_PLACEHOLDER;
  }

  /** Render parts as `id+n|text` lines inside `<chat>` tags; viewBytes() is its exact size. */
  render(parts: readonly Part[] = this.view()): string {
    const lines = parts.map((part) => `${partStart(part)}+${partCount(part)}|${flat(this.lineText(part))}\n`);
    return `<chat>\n${lines.join("")}</chat>`;
  }

  /** Open line id+n into its two halves; n = 1 gives the message whole. */
  zoom(id: number, n: number): string {
    const total = this.count();
    const isPowerOfTwo = Number.isInteger(n) && n >= 1 && (n & (n - 1)) === 0;
    if (!Number.isInteger(id) || id < 0 || !isPowerOfTwo || id % n !== 0 || id + n > total) {
      return `No line ${id}+${n}.`;
    }
    if (n === 1) {
      const message = this.message(id)!;
      return `${id}+0|${message.kind}: ${message.text}`;
    }
    const level = Math.log2(n) - 1;
    const half = n / 2;
    return [id, id + half]
      .map((start) => {
        const child = this.node(level, start / half);
        return `${start}+${half}|${child ? flat(child.text) : UNBUILT_PLACEHOLDER}`;
      })
      .join("\n");
  }

  date(id: number): string {
    const message = this.message(id);
    return message ? message.date : `No message ${id}.`;
  }

  /**
   * Nodes the compactor may start now, in OptChat order: a node needs its
   * sources, and everything in the view before its end must already be a
   * summary. Level 0 therefore advances one message at a time, in order.
   */
  startable(exclude: ReadonlySet<string>, limit: number): Part[] {
    const firstUnbuilt = this.first();
    const out: Part[] = [];
    if (firstUnbuilt < this.count() && !this.built(0, firstUnbuilt) && !exclude.has(`0/${firstUnbuilt}`)) {
      out.push({ level: 0, idx: firstUnbuilt });
    }
    const merges = this.sql
      .exec<{ level: number; idx: number }>(
        `SELECT a.level + 1 AS level, a.idx / 2 AS idx FROM optchat_nodes a
         JOIN optchat_nodes b ON b.level = a.level AND b.idx = a.idx + 1
         LEFT JOIN optchat_nodes p ON p.level = a.level + 1 AND p.idx = a.idx / 2
         WHERE a.idx % 2 = 0 AND p.level IS NULL AND (a.idx / 2 + 1) * (1 << (a.level + 1)) <= ?
         ORDER BY a.level, a.idx LIMIT ?`,
        firstUnbuilt,
        limit + exclude.size,
      )
      .toArray();
    for (const row of merges) {
      const part = { level: Number(row.level), idx: Number(row.idx) };
      if (!exclude.has(`${part.level}/${part.idx}`)) out.push(part);
    }
    return out.slice(0, limit);
  }

  /**
   * The compactor's context for a node: the current view's lines up to the
   * node, bare (no ids), so the summarizer can resolve references.
   */
  contextLines(level: number, idx: number): string[] {
    const start = idx * 2 ** level;
    const end = level === 0 ? start : start + 2 ** level;
    return this.loadView()
      .filter((part) => partStart(part) + partCount(part) <= end)
      .map((part) => flat(this.lineText(part)));
  }

  recordFailure(level: number, idx: number, error: string): { firstFailure: boolean } {
    const at = this.now().toISOString();
    const existing = this.sql
      .exec("SELECT attempts FROM optchat_failures WHERE level = ? AND idx = ?", level, idx)
      .toArray();
    if (existing.length > 0) {
      this.sql.exec(
        "UPDATE optchat_failures SET attempts = attempts + 1, error = ?, last_failed_at = ? WHERE level = ? AND idx = ?",
        error.slice(0, 2000),
        at,
        level,
        idx,
      );
      return { firstFailure: false };
    }
    this.sql.exec(
      "INSERT INTO optchat_failures (level, idx, error, attempts, first_failed_at, last_failed_at) VALUES (?, ?, ?, 1, ?, ?)",
      level,
      idx,
      error.slice(0, 2000),
      at,
      at,
    );
    return { firstFailure: true };
  }

  failures(): { level: number; idx: number; error: string; attempts: number }[] {
    return this.sql
      .exec<{ level: number; idx: number; error: string; attempts: number }>(
        "SELECT level, idx, error, attempts FROM optchat_failures ORDER BY level, idx",
      )
      .toArray()
      .map((row) => ({ level: Number(row.level), idx: Number(row.idx), error: row.error, attempts: Number(row.attempts) }));
  }

  stats(): { messages: number; nodes: number; viewParts: number; viewBytes: number; settled: boolean } {
    return {
      messages: this.count(),
      nodes: Number(this.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM optchat_nodes").one().n),
      viewParts: this.loadView().length,
      viewBytes: this.viewBytes(),
      settled: this.settled(),
    };
  }
}
