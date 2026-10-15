// SqliteDatabase facade for @earendil-works/pi-durable over Durable Object
// SQLite storage. Pi Durable's portable SQLite core needs promise-based
// exec/run/get/all plus queued, all-or-nothing transactions; a Durable Object
// gives synchronous SQL plus `transaction()` with rollback on throw.
import type { SqliteDatabase, SqliteExecutor, SqliteValue } from "@earendil-works/pi-durable/storage/sqlite";

type Bindable = string | number | null | ArrayBuffer;

function bindable(value: SqliteValue): Bindable {
  if (typeof value === "bigint") {
    if (value > BigInt(Number.MAX_SAFE_INTEGER) || value < BigInt(Number.MIN_SAFE_INTEGER)) {
      throw new RangeError("SQLite integer exceeds the safe integer range");
    }
    return Number(value);
  }
  if (value instanceof Uint8Array) {
    return value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength) as ArrayBuffer;
  }
  return value;
}

function row<T>(value: Record<string, SqlStorageValue>): T {
  const out: Record<string, unknown> = {};
  for (const [key, cell] of Object.entries(value)) out[key] = cell instanceof ArrayBuffer ? new Uint8Array(cell) : cell;
  return out as T;
}

/** FIFO queue: one operation or transaction at a time. */
class SerialQueue {
  private tail: Promise<unknown> = Promise.resolve();
  run<T>(operation: () => T | Promise<T>): Promise<T> {
    const next = this.tail.then(operation, operation);
    this.tail = next.catch(() => undefined);
    return next;
  }
}

class Executor implements SqliteExecutor {
  constructor(
    protected readonly sql: SqlStorage,
    private readonly guard: () => void,
  ) {}
  async exec(text: string): Promise<void> {
    this.guard();
    this.sql.exec(text);
  }
  async run(text: string, ...params: SqliteValue[]): Promise<void> {
    this.guard();
    this.sql.exec(text, ...params.map(bindable));
  }
  async get<T extends object>(text: string, ...params: SqliteValue[]): Promise<T | undefined> {
    this.guard();
    const first = this.sql.exec(text, ...params.map(bindable)).toArray()[0];
    return first === undefined ? undefined : row<T>(first);
  }
  async all<T extends object>(text: string, ...params: SqliteValue[]): Promise<T[]> {
    this.guard();
    return this.sql
      .exec(text, ...params.map(bindable))
      .toArray()
      .map((value) => row<T>(value));
  }
}

export class DurableObjectSqliteDatabase implements SqliteDatabase {
  private readonly queue = new SerialQueue();
  private readonly direct: Executor;
  private closed = false;

  constructor(private readonly storage: DurableObjectStorage) {
    this.direct = new Executor(storage.sql, () => {
      if (this.closed) throw new Error("SQLite database is closed");
    });
  }

  exec(text: string): Promise<void> {
    return this.queue.run(() => this.direct.exec(text));
  }
  run(text: string, ...params: SqliteValue[]): Promise<void> {
    return this.queue.run(() => this.direct.run(text, ...params));
  }
  get<T extends object>(text: string, ...params: SqliteValue[]): Promise<T | undefined> {
    return this.queue.run(() => this.direct.get<T>(text, ...params));
  }
  all<T extends object>(text: string, ...params: SqliteValue[]): Promise<T[]> {
    return this.queue.run(() => this.direct.all<T>(text, ...params));
  }

  transaction<T>(callback: (transaction: SqliteExecutor) => Promise<T>): Promise<T> {
    return this.queue.run(async () => {
      if (this.closed) throw new Error("SQLite database is closed");
      const scope = { active: true };
      const handle = new Executor(this.storage.sql, () => {
        if (!scope.active) throw new Error("SQLite transaction handle is no longer active");
      });
      try {
        // The storage transaction rolls back every SQL write made inside it when
        // the callback rejects, and rejects with the callback's error.
        return await this.storage.transaction(() => callback(handle));
      } finally {
        scope.active = false;
      }
    });
  }

  close(): Promise<void> {
    return this.queue.run(() => {
      this.closed = true;
    });
  }
}
