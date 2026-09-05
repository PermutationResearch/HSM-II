// Singleflight + short-TTL cache for repeated subprocess reads.
//
// The Beads Viewer route shells out to `br` and `bv` on every request. Two of
// those commands take ~3s each, the route is force-dynamic with no-store, and
// nothing coalesces concurrent loads -- so five people opening the page meant
// five identical fan-outs of the same work. This does the two highest-leverage
// things available: run each distinct command once per TTL window (eliminate
// work), and share one in-flight run between concurrent callers (compute once).
//
// The cache key must name everything the result depends on. Callers key on the
// resolved cwd plus the exact argv; ledger state is covered by the TTL and by
// invalidate() after a mutation.

export type Clock = () => number;

// Read a TTL from an environment variable. An unset or blank variable must fall
// back, never read as 0: Number("") is 0, which would silently disable reuse
// everywhere and look like the cache simply not working.
export function resolveTtlMs(raw: string | undefined, fallbackMs: number): number {
  const trimmed = raw?.trim();
  if (!trimmed) return fallbackMs;
  const parsed = Number(trimmed);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : fallbackMs;
}

type Entry<T> = { value: T; storedAt: number };

export type SingleflightCacheOptions = {
  // Zero or negative disables result reuse. Concurrent identical calls are
  // still coalesced: sharing an in-flight run introduces no staleness.
  ttlMs: number;
  maxEntries?: number;
  now?: Clock;
};

export class SingleflightCache {
  readonly #ttlMs: number;
  readonly #maxEntries: number;
  readonly #now: Clock;
  readonly #entries = new Map<string, Entry<unknown>>();
  readonly #inFlight = new Map<string, Promise<unknown>>();

  constructor(options: SingleflightCacheOptions) {
    this.#ttlMs = options.ttlMs;
    this.#maxEntries = options.maxEntries ?? 64;
    this.#now = options.now ?? Date.now;
  }

  get size(): number {
    return this.#entries.size;
  }

  get inFlightCount(): number {
    return this.#inFlight.size;
  }

  run<T>(key: string, load: () => Promise<T>): Promise<T> {
    if (this.#ttlMs > 0) {
      const entry = this.#entries.get(key);
      if (entry && this.#now() - entry.storedAt < this.#ttlMs) {
        // SAFETY: entries under a key are only ever written by run<T>() below
        // with the value that key's own loader resolved, so the stored value is
        // this call's T.
        return Promise.resolve(entry.value as T);
      }
      if (entry) this.#entries.delete(key);
    }

    const pending = this.#inFlight.get(key);
    if (pending) {
      // SAFETY: in-flight promises are registered under a key only by run<T>()
      // below, from that key's own loader, so the pending promise resolves to T.
      return pending as Promise<T>;
    }

    const started = load().then(
      (value) => {
        this.#inFlight.delete(key);
        if (this.#ttlMs > 0) {
          this.#entries.set(key, { value, storedAt: this.#now() });
          this.#evictOverflow();
        }
        return value;
      },
      (error) => {
        // A failed load is never cached: the next caller retries rather than
        // being served a stored failure for the rest of the TTL window.
        this.#inFlight.delete(key);
        throw error;
      },
    );
    this.#inFlight.set(key, started);
    return started;
  }

  invalidate(key?: string): void {
    if (key === undefined) this.#entries.clear();
    else this.#entries.delete(key);
  }

  #evictOverflow(): void {
    while (this.#entries.size > this.#maxEntries) {
      let oldestKey: string | null = null;
      let oldestAt = Number.POSITIVE_INFINITY;
      for (const [key, entry] of this.#entries) {
        if (entry.storedAt < oldestAt) {
          oldestAt = entry.storedAt;
          oldestKey = key;
        }
      }
      if (oldestKey === null) return;
      this.#entries.delete(oldestKey);
    }
  }
}

// Run `fn` over `items` with at most `limit` running at once, preserving input
// order in the results. Bounded rather than unbounded because a wide mode fans
// out to two dozen subprocesses, and spawning all of them at once trades one
// bottleneck for another.
export async function mapWithConcurrency<T, R>(
  items: readonly T[],
  limit: number,
  fn: (item: T, index: number) => Promise<R>,
): Promise<R[]> {
  const bound = Math.max(1, Math.floor(limit));
  const results: R[] = Array.from({ length: items.length });
  let next = 0;

  const worker = async (): Promise<void> => {
    for (;;) {
      const index = next;
      next += 1;
      if (index >= items.length) return;
      results[index] = await fn(items[index], index);
    }
  };

  await Promise.all(Array.from({ length: Math.min(bound, items.length) }, worker));
  return results;
}
