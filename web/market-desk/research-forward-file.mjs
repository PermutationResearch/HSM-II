import { writeFileSync, renameSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export const forwardPath = path => `${path instanceof URL ? fileURLToPath(path) : path}.forward.json`;

// Serialize only public counters, not the pending trade's token, pool, or quantities.
export function publishForward(path, state) {
  const states = Array.isArray(state) ? state : [state];
  const signals = states.map(item => ({ fingerprint: item.fingerprint, started_at: item.started_at,
    last_checked_at: item.last_checked_at, checked: item.checked, firing: item.firing, skipped: item.skipped,
    closed: item.closed, wins: item.wins, gaps: item.gaps ?? 0, last_signal_at: item.last_signal_at,
    total_return_pct: item.total_return_pct, assumed_fee_trades: item.assumed_fee_trades,
    pending: Boolean(item.pending), last_signal: item.last_signal }));
  const value = { schema: 'research-forward/v2', signals };
  const dest = forwardPath(path), temp = `${dest}.${process.pid}.tmp`;
  writeFileSync(temp, JSON.stringify(value), { mode: 0o600 });
  renameSync(temp, dest);
}
