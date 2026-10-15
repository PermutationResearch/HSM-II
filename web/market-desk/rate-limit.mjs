// Token-bucket limiter keyed by an arbitrary string (client IP, "global").
// Pure and clock-injectable so it is unit-testable. Buckets are bounded and
// idle ones are evicted, so an attacker rotating keys cannot grow memory.
export function createLimiter({ capacity, refillPerSecond, maxKeys = 10_000, now = () => Date.now() } = {}) {
  if (!(capacity > 0) || !(refillPerSecond > 0)) throw new RangeError("capacity and refillPerSecond must be positive");
  const buckets = new Map();
  function bucket(key, t) {
    let b = buckets.get(key);
    if (!b) {
      if (buckets.size >= maxKeys) {
        // evict the stalest
        let oldest = null;
        for (const [k, v] of buckets) if (!oldest || v.at < buckets.get(oldest).at) oldest = k;
        if (oldest !== null) buckets.delete(oldest);
      }
      b = { tokens: capacity, at: t };
      buckets.set(key, b);
    }
    const elapsed = Math.max(0, (t - b.at) / 1000);
    b.tokens = Math.min(capacity, b.tokens + elapsed * refillPerSecond);
    b.at = t;
    return b;
  }
  return {
    take(key, cost = 1) {
      const t = now();
      const b = bucket(String(key), t);
      if (b.tokens >= cost) { b.tokens -= cost; return { ok: true, remaining: Math.floor(b.tokens), retryAfterSeconds: 0 }; }
      const deficit = cost - b.tokens;
      return { ok: false, remaining: 0, retryAfterSeconds: Math.max(1, Math.ceil(deficit / refillPerSecond)) };
    },
    peek(key) { return bucket(String(key), now()).tokens; },
    size() { return buckets.size; },
  };
}
