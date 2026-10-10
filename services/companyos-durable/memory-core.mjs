// Summary-tree memory for the durable chat (OptChat specification §2–§7).
//
// The log holds every message verbatim, append-only. Over it grows a binary
// tree of one-line summaries: node (l, i) covers messages [i·2^l, (i+1)·2^l).
// The view is a list of tree nodes that tiles the whole log under a byte
// budget; it only appends and merges the most due pair, never splits, so its
// start stays stable between turns. Every model turn starts from the view
// instead of the raw transcript.
//
// Storage is one SQLite file (synchronous=FULL) next to the Pi Durable
// database and covered by the same process-ownership lock. Rows are only ever
// inserted; selected-view and projection metadata are updated. Sizes are UTF-8
// bytes, not tokens. The host supplies the synchronous SQLite statement facade.

import { COMPACT, NODE_BYTES, compressStep, mergeStep, overLimit } from "./prompts.mjs";

export const DEFAULT_LIMITS = Object.freeze({
  node: NODE_BYTES, // target size of one summary line
  view: 128_000,    // view budget
  jobs: 8,          // compressor calls at once
  tries: 5,         // attempts per node to get under `node`
  retryMs: 10_000,  // fixed wait before retrying a failed node; the next turn waits on it
  attempts: 10,     // failed builds of one node before it is resolved without the compressor
  cap: 30_000,      // characters of one message kept in the log and sent to the compressor (head and tail)
});

export const PLACEHOLDER = "(not summarized yet: zoom it)";
export const FALLBACK_MARK = " [cut: the compressor kept failing]";

export const byteLength = (text) => new TextEncoder().encode(text).length;
const flat = (text) => text.replace(/\r?\n/g, " ");

/** Cut at a byte offset without splitting a UTF-8 character. */
export function cutBytes(text, limit) {
  const buffer = new TextEncoder().encode(text);
  if (buffer.length <= limit) return text;
  return new TextDecoder().decode(buffer.subarray(0, limit)).replace(/�+$/, "");
}

/** Keep the head and tail of an oversized text, with a note of what was cut. */
export function capText(text, cap) {
  if (text.length <= cap) return text;
  const half = Math.floor(cap / 2);
  return `${text.slice(0, half)}\n[… ${text.length - 2 * half} characters cut …]\n${text.slice(-half)}`;
}

const key = (l, i) => `${l}:${i}`;
const replyText = (reply) => (reply?.content ?? [])
  .filter(block => block.type === "text").map(block => block.text).join("");

export class Memory {
  /**
   * `summarize({ systemPrompt, messages })` performs one compressor request and
   * resolves with the assistant message. `onEvent` receives status events:
   * `{ type: "failure", l, i, error, attempt, attempts }` after every failed build
   * of a node (at most `limits.attempts` per node), `{ type: "fallback", l, i, error }`
   * when a node is resolved without the compressor, and
   * `{ type: "waiting", pending, failing }` when a turn waits for summaries.
   */
  constructor(db, { summarize, limits, onEvent, now }) {
    this.db = db;
    this.summarize = summarize;
    this.limits = { ...DEFAULT_LIMITS, ...limits };
    this.onEvent = onEvent ?? (() => {});
    this.now = now ?? (() => new Date());
    this.log = [];
    this.levels = [];     // levels[l]: Map(i -> text)
    this.low = [];        // low[l]: no unbuilt node at level l below this index
    this.view = [];       // parts { l, i }, oldest first
    this.busy = new Set();
    this.failed = new Map(); // key -> failed builds so far
    this.timers = new Set();
    this.waiters = [];
    this.idlers = [];
    this.closed = false;
    for (const row of db.prepare("SELECT i, kind, text, size, date, entry FROM messages ORDER BY i").all()) {
      if (row.i !== this.log.length) throw new Error(`Memory log is missing message ${this.log.length}; refusing to renumber.`);
      this.log.push(row);
    }
    for (const row of db.prepare("SELECT l, i, text FROM nodes").all()) this.levelMap(row.l).set(row.i, row.text);
    // Preserve the selected layout. A crash after appending the log but before
    // saving its view can leave an uncovered suffix; append that suffix only.
    this.restoring = true;
    const saved = db.prepare("SELECT value FROM meta WHERE key = 'view'").get();
    let covered = 0;
    if (saved) {
      this.view = JSON.parse(saved.value);
      if (!Array.isArray(this.view)) throw new Error("Invalid persisted memory view.");
      for (const part of this.view) {
        if (!Number.isSafeInteger(part.l) || part.l < 0 || part.l > 52 || !Number.isSafeInteger(part.i)
          || part.i < 0 || this.start(part) !== covered || covered + 2 ** part.l > this.log.length) {
          throw new Error("Invalid persisted memory view coverage.");
        }
        covered += 2 ** part.l;
      }
    }
    for (let i = covered; i < this.log.length; i++) { this.view.push({ l: 0, i }); this.fit(false); }
    this.restoring = false;
    this.persistView();
    this.pump();
  }

  get count() { return this.log.length; }

  /** Newest Pi Durable entry already projected into the log; 0 when none. */
  get projected() {
    const row = this.db.prepare("SELECT value FROM meta WHERE key = 'projected'").get();
    return row ? Number(row.value) : 0;
  }

  /** Commit-safe Company OS projection position, independent of chat projection. */
  get worldCursor() {
    const row = this.db.prepare("SELECT value FROM meta WHERE key = 'world_cursor'").get();
    return row ? Number(row.value) : 0;
  }

  appendWorldPage(items, cursor) {
    if (!Number.isSafeInteger(cursor) || cursor < this.worldCursor) throw new Error("Invalid world projection cursor.");
    return this.append(items, undefined, undefined, cursor);
  }

  /** The conversation entries this memory was projected from: `{ anchor, origin }`, each `{ entry, digest }`, absent on legacy files. */
  get binding() {
    const read = (key) => {
      const row = this.db.prepare("SELECT value FROM meta WHERE key = ?").get(key);
      return row ? JSON.parse(row.value) : undefined;
    };
    return { anchor: read("anchor"), origin: read("origin") };
  }

  /** `anchor` follows the cursor; `origin` (the conversation's first entry) is written once. Caller owns the transaction. */
  writeBinding({ anchor, origin } = {}) {
    if (anchor) {
      this.db.prepare("INSERT INTO meta (key, value) VALUES ('anchor', ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value")
        .run(JSON.stringify(anchor));
    }
    if (origin) this.db.prepare("INSERT OR IGNORE INTO meta (key, value) VALUES ('origin', ?)").run(JSON.stringify(origin));
  }

  /** Record which conversation entries this memory belongs to (adopting a file written before bindings existed). */
  bind(binding) {
    if (this.closed) throw new Error("Memory is closed.");
    this.db.exec("BEGIN IMMEDIATE");
    try { this.writeBinding(binding); this.db.exec("COMMIT"); }
    catch (error) { this.db.exec("ROLLBACK"); throw error; }
  }

  levelMap(l) {
    while (this.levels.length <= l) { this.levels.push(new Map()); this.low.push(0); }
    return this.levels[l];
  }

  built(l, i) { return this.levels[l]?.has(i) ?? false; }
  text(l, i) { return this.levels[l]?.get(i); }

  /** Whether a keyed message (`item.key`) was already appended. */
  hasKey(key) {
    return this.db.prepare("SELECT 1 FROM keys WHERE key = ?").get(key) !== undefined;
  }

  /**
   * Append messages and advance the projection cursor (and its binding) in one transaction.
   * An item with a `key` is appended at most once, ever: the key is claimed in the same
   * transaction as the row, so a crash or a replay can neither lose nor double it.
   * Returns the indexes of the messages actually appended.
   */
  append(items, projected, binding, worldCursor) {
    if (this.closed) throw new Error("Memory is closed.");
    const insert = this.db.prepare("INSERT INTO messages (i, kind, text, size, date, entry) VALUES (?, ?, ?, ?, ?, ?)");
    const claim = this.db.prepare("INSERT OR IGNORE INTO keys (key, i) VALUES (?, ?)");
    const rows = [];
    this.db.exec("BEGIN IMMEDIATE");
    try {
      for (const item of items) {
        const i = this.log.length + rows.length;
        if (item.key !== undefined && Number(claim.run(item.key, i).changes) === 0) continue;
        const row = {
          i, kind: item.kind, text: item.text,
          size: byteLength(`${item.kind}: ${item.text}`),
          date: (item.date ?? this.now()).toISOString(), entry: item.entry ?? null,
        };
        insert.run(row.i, row.kind, row.text, row.size, row.date, row.entry);
        rows.push(row);
      }
      if (projected !== undefined) {
        this.db.prepare("INSERT INTO meta (key, value) VALUES ('projected', ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value")
          .run(String(projected));
      }
      this.writeBinding(binding);
      if (worldCursor !== undefined) this.db.prepare("INSERT INTO meta (key, value) VALUES ('world_cursor', ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value").run(String(worldCursor));
      this.db.exec("COMMIT");
    } catch (error) { this.db.exec("ROLLBACK"); throw error; }
    for (const row of rows) { this.log.push(row); this.view.push({ l: 0, i: row.i }); this.fit(false); }
    this.wake();
    this.pump();
    return rows.map(row => row.i);
  }

  start(part) { return part.i * 2 ** part.l; }

  partText(part) { return this.text(part.l, part.i) ?? PLACEHOLDER; }

  /** First message whose view line is not built yet. */
  first() {
    for (const part of this.view) if (!this.built(part.l, part.i)) return this.start(part);
    return this.log.length;
  }

  ready(l, i) {
    return l === 0 ? i < this.log.length : this.built(l - 1, 2 * i) && this.built(l - 1, 2 * i + 1);
  }

  /** A source that already fits is its own node, without a model call. */
  freeText(l, i) {
    if (l === 0) {
      const message = this.log[i];
      return message.size <= this.limits.node ? `${message.kind}: ${message.text}` : undefined;
    }
    const joined = `${this.text(l - 1, 2 * i)}\n${this.text(l - 1, 2 * i + 1)}`;
    return byteLength(joined) <= this.limits.node ? joined : undefined;
  }

  /** Start every node that has its sources and a fully summarized context. */
  pump() {
    if (this.closed) return;
    for (let progressed = true; progressed;) {
      progressed = false;
      const total = this.log.length;
      let first = this.first();
      for (let l = 0; 2 ** l <= total; l++) {
        const span = 2 ** l;
        const level = this.levelMap(l);
        while (level.has(this.low[l])) this.low[l]++;
        for (let i = this.low[l]; (i + 1) * span <= total; i++) {
          if (this.busy.size >= this.limits.jobs) return;
          if ((l === 0 ? i : (i + 1) * span) > first) break;
          if (level.has(i) || this.busy.has(key(l, i)) || !this.ready(l, i)) continue;
          const free = this.freeText(l, i);
          if (free !== undefined) { this.save(l, i, free); progressed = true; first = this.first(); continue; }
          this.launch(l, i);
        }
      }
    }
  }

  launch(l, i) {
    const k = key(l, i);
    this.busy.add(k);
    (async () => {
      try {
        const text = await this.build(l, i);
        if (this.closed) return;
        this.save(l, i, text);
      } catch (error) {
        if (this.closed) return;
        const attempt = (this.failed.get(k) ?? 0) + 1;
        this.failed.set(k, attempt);
        this.onEvent({ type: "failure", l, i, error, attempt, attempts: this.limits.attempts });
        if (attempt < this.limits.attempts) {
          const timer = setTimeout(() => { this.timers.delete(timer); this.busy.delete(k); this.pump(); }, this.limits.retryMs);
          this.timers.add(timer);
          return;
        }
        // Summaries are insert-only and every turn waits for every node, so a node
        // that cannot be built must still be resolved: a deterministic cut of its input.
        this.onEvent({ type: "fallback", l, i, error });
        this.save(l, i, this.fallbackText(l, i));
      }
      this.busy.delete(k);
      this.failed.delete(k);
      this.pump();
      this.wakeIdle();
    })();
  }

  wakeIdle() {
    if (this.busy.size === 0 || this.closed) for (const resolve of this.idlers.splice(0)) resolve();
  }

  /** Resolve once no compressor call is running or waiting to retry. */
  idle() {
    if (this.busy.size === 0 || this.closed) return Promise.resolve();
    return new Promise(resolve => this.idlers.push(resolve));
  }

  /** A node's input cut to fit `node` bytes, marked as cut. A merge keeps the head of both halves. */
  fallbackText(l, i) {
    const room = this.limits.node - byteLength(FALLBACK_MARK);
    if (l === 0) return `${cutBytes(flat(`${this.log[i].kind}: ${this.log[i].text}`), room)}${FALLBACK_MARK}`;
    const half = Math.floor(room / 2) - 1;
    return `${cutBytes(flat(this.text(l - 1, 2 * i)), half)} ${cutBytes(flat(this.text(l - 1, 2 * i + 1)), half)}${FALLBACK_MARK}`;
  }

  /** The view's lines before the node's end, bare: no ids, one per line. */
  contextFor(l, i) {
    const end = l === 0 ? i : (i + 1) * 2 ** l;
    return this.view.filter(part => this.start(part) < end).map(part => flat(this.partText(part)));
  }

  async build(l, i) {
    const context = this.contextFor(l, i);
    const step = l === 0
      ? compressStep(this.log[i].kind, capText(this.log[i].text, this.limits.cap))
      : mergeStep(flat(this.text(l - 1, 2 * i)), flat(this.text(l - 1, 2 * i + 1)));
    const timestamp = this.now().getTime();
    const messages = [{ role: "user", timestamp, content: [
      { type: "text", text: `<chat>\n${context.join("\n")}\n</chat>` },
      { type: "text", text: step },
    ] }];
    const tries = [];
    for (;;) {
      const reply = await this.summarize({ systemPrompt: COMPACT, messages: [...messages] });
      const line = replyText(reply).trim();
      if (!line) throw new Error("The compressor returned an empty line.");
      tries.push(line);
      const size = byteLength(line);
      if (size <= this.limits.node || tries.length >= this.limits.tries) break;
      messages.push(reply, { role: "user", timestamp, content: [
        { type: "text", text: overLimit(size, this.limits.node, cutBytes(line, this.limits.node)) },
      ] });
    }
    const best = tries.reduce((shortest, line) => (byteLength(line) < byteLength(shortest) ? line : shortest));
    return cutBytes(best, this.limits.node); // after `tries` attempts the shortest may still be over the limit
  }

  save(l, i, text) {
    this.db.prepare("INSERT INTO nodes (l, i, text, size) VALUES (?, ?, ?, ?)").run(l, i, text, byteLength(text));
    this.levelMap(l).set(i, text);
    this.fit();
  }

  viewBytes() {
    let total = 0;
    for (const part of this.view) total += byteLength(this.partText(part));
    return total;
  }

  /** While over budget, replace the most due adjacent sibling pair by its built parent. */
  fit(wake = true) {
    const total = this.log.length;
    let size = this.viewBytes();
    while (size > this.limits.view) {
      let best = -1;
      let bestDue = -Infinity;
      for (let k = 0; k + 1 < this.view.length; k++) {
        const a = this.view[k];
        const b = this.view[k + 1];
        if (a.l !== b.l || a.i % 2 !== 0 || b.i !== a.i + 1 || !this.built(a.l + 1, a.i / 2)) continue;
        const due = (total - this.start(a)) / 2 ** (a.l + 2);
        if (due > bestDue) { bestDue = due; best = k; }
      }
      if (best < 0) break; // wait until a parent is built
      const [a, b] = this.view.slice(best, best + 2);
      const parent = { l: a.l + 1, i: a.i / 2 };
      size += byteLength(this.partText(parent)) - byteLength(this.partText(a)) - byteLength(this.partText(b));
      this.view.splice(best, 2, parent);
    }
    this.persistView();
    if (wake) this.wake();
  }

  persistView() {
    if (this.restoring) return;
    this.db.prepare("INSERT INTO meta (key, value) VALUES ('view', ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value")
      .run(JSON.stringify(this.view));
  }

  pending() { return this.view.filter(part => !this.built(part.l, part.i)).length; }

  wake() {
    if (this.pending() > 0 && !this.closed) return;
    for (const resolve of this.waiters.splice(0)) resolve();
  }

  /** Resolve once every line of the view is a summary; reject when `signal` aborts first. */
  settle(signal) {
    const pending = this.pending();
    if (pending === 0 || this.closed) return Promise.resolve();
    signal?.throwIfAborted();
    this.onEvent({ type: "waiting", pending, failing: this.failed.size });
    return new Promise((resolve, reject) => {
      const done = () => { signal?.removeEventListener("abort", onAbort); resolve(); };
      const onAbort = () => {
        const at = this.waiters.indexOf(done);
        if (at >= 0) this.waiters.splice(at, 1);
        reject(signal.reason);
      };
      this.waiters.push(done);
      signal?.addEventListener("abort", onAbort, { once: true });
    });
  }

  /** Freeze the current view for the run that starts at `entry`, so every request and resume of that run sees the same bytes. */
  freezeTurn(entry) {
    if (this.pending() > 0) throw new Error("The view still has unsummarized lines.");
    const parts = this.view.map(({ l, i }) => [l, i]);
    this.db.prepare("INSERT OR IGNORE INTO turns (entry, parts) VALUES (?, ?)").run(entry, JSON.stringify(parts));
    return this.turn(entry);
  }

  turn(entry) {
    const row = this.db.prepare("SELECT parts FROM turns WHERE entry = ?").get(entry);
    return row ? JSON.parse(row.parts).map(([l, i]) => ({ l, i })) : undefined;
  }

  render(parts = this.view) {
    const lines = parts.map(part => `${this.start(part)}+${2 ** part.l}|${flat(this.partText(part))}`);
    return `<chat>\n${lines.map(line => `${line}\n`).join("")}</chat>`;
  }

  /** Open line id+n into its two halves; n = 1 gives the message whole. */
  zoom(id, n) {
    const valid = Number.isInteger(id) && Number.isInteger(n) && id >= 0 && n >= 1
      && (n & (n - 1)) === 0 && id % n === 0 && id + n <= this.log.length;
    if (!valid) return `No line ${id}+${n}.`;
    if (n === 1) return `${id}+0|${this.log[id].kind}: ${this.log[id].text}`;
    const l = Math.log2(n) - 1;
    const left = 2 * (id / n);
    return [left, left + 1]
      .map(i => `${i * 2 ** l}+${2 ** l}|${flat(this.text(l, i) ?? PLACEHOLDER)}`).join("\n");
  }

  date(id) {
    if (!Number.isInteger(id) || id < 0 || id >= this.log.length) return `No message ${id}.`;
    return `${id}: ${new Date(this.log[id].date).toString()}`;
  }

  status() {
    let nodes = 0;
    for (const level of this.levels) nodes += level.size;
    return {
      messages: this.log.length, nodes, viewLines: this.view.length, viewBytes: this.viewBytes(),
      pending: this.pending(), running: this.busy.size, failing: this.failed.size, projected: this.projected,
    };
  }

  close() {
    if (this.closed) return;
    this.closed = true;
    for (const timer of this.timers) clearTimeout(timer);
    this.timers.clear();
    for (const resolve of this.waiters.splice(0)) resolve();
    this.wakeIdle();
    this.db.close();
  }
}
