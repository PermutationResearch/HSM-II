import { statfs } from 'node:fs/promises';

const MiB = 1024 * 1024;
export function storageDecision(freeBytes, wasPaused = false) {
  const known = Number.isFinite(freeBytes) && freeBytes >= 0;
  const paused = !known || freeBytes < (wasPaused ? 2048 : 1024) * MiB;
  return { paused, free_bytes: known ? freeBytes : null,
    reason: paused ? known ? 'History capture paused: low disk space. Existing history is preserved; at least 2 GiB free is required to resume.' : 'History capture paused: free disk space could not be checked.' : null };
}

// Awaitable checks; close joins the active probe and prevents another timer.
export function createStorageMonitor(path, { probe = statfs, onChange = () => {}, intervalMs = 5000 } = {}) {
  let state = storageDecision(null), pending = null, timer = null, closed = false;
  async function check() {
    if (closed) return state;
    if (pending) return pending;
    pending = (async () => {
      let freeBytes = null;
      try { const disk = await probe(path); freeBytes = Number(disk.bavail) * Number(disk.bsize); } catch {}
      const next = storageDecision(freeBytes, state.paused);
      const previous = state;
      state = { ...next, checked_at: Math.floor(Date.now()/1000) };
      if (previous.paused !== state.paused || previous.reason !== state.reason) await onChange(state, previous);
      return state;
    })();
    try { return await pending; } finally { pending = null; }
  }
  const tick = async () => {
    try { await check(); } finally { if (!closed) { timer = setTimeout(tick, intervalMs); timer.unref?.(); } }
  };
  return { check, snapshot: () => ({ ...state }),
    async start() { await check(); if (!closed && !timer) { timer = setTimeout(tick, intervalMs); timer.unref?.(); } },
    async close() { closed = true; clearTimeout(timer); await pending; },
  };
}
