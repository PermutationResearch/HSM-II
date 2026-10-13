// Paper broker: simulated fills against observed pool state, a cash/position ledger, marks and P&L by signal.
// It never builds, signs or sends a transaction. Fills carry the fill model and fee provenance.
import { poolReserves, simulateFill } from './harness-market.mjs';

const SCHEMA = `
CREATE TABLE IF NOT EXISTS paper_account (key TEXT PRIMARY KEY, value REAL NOT NULL);
CREATE TABLE IF NOT EXISTS paper_positions (symbol TEXT PRIMARY KEY, token TEXT NOT NULL, qty REAL NOT NULL, cost_usd REAL NOT NULL,
  opened_at REAL NOT NULL, signal TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS paper_fills (id INTEGER PRIMARY KEY, at REAL NOT NULL, decision_id INTEGER, signal TEXT NOT NULL,
  symbol TEXT NOT NULL, side TEXT NOT NULL, qty REAL NOT NULL, usd REAL NOT NULL, avg_price REAL NOT NULL, mid_before REAL NOT NULL,
  quote_mid REAL, fee_bps REAL NOT NULL, fee_source TEXT, fee_usd REAL NOT NULL, impact_bps REAL NOT NULL, realized_usd REAL,
  entry_signal TEXT, model TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS paper_equity (at REAL PRIMARY KEY, cash REAL NOT NULL, positions_value REAL NOT NULL, equity REAL NOT NULL,
  marks TEXT NOT NULL);`;

export function createPaperBroker(store, { startingCash }) {
  const { db } = store;
  db.exec(SCHEMA);
  const getAcct = db.prepare('SELECT value FROM paper_account WHERE key = ?');
  const putAcct = db.prepare('INSERT INTO paper_account (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value');
  if (!getAcct.get('cash')) { putAcct.run('cash', startingCash); putAcct.run('starting_cash', startingCash); putAcct.run('peak_equity', startingCash); }
  const acct = key => getAcct.get(key)?.value ?? null;

  function positions() {
    return new Map(db.prepare('SELECT * FROM paper_positions').all().map(p => [p.symbol, p]));
  }

  /** Mark price per symbol: fresh Robinhood token mid, else fresh pool mid, else last known pool mid (flagged). */
  function marks(at) {
    const out = new Map();
    for (const [symbol] of positions()) {
      const q = store.asOf('quote', symbol, at), p = store.asOf('pool', symbol, at);
      if (q?.fresh && q.value.mid > 0) out.set(symbol, { price: q.value.mid, source: 'robinhood quote' });
      else if (p?.fresh) out.set(symbol, { price: p.value.mid, source: 'pool mid' });
      else if (p) out.set(symbol, { price: p.value.mid, source: `stale pool mid (${Math.round(p.age_s)} s)` });
      else out.set(symbol, { price: null, source: 'no price' });
    }
    return out;
  }

  function portfolio(at, dateKey) {
    const pos = positions(), m = marks(at);
    let gross = 0;
    const view = new Map();
    for (const [symbol, p] of pos) {
      const price = m.get(symbol)?.price;
      const value = price ? p.qty * price : p.cost_usd;
      gross += value;
      view.set(symbol, { ...p, value, mark: m.get(symbol) });
    }
    const cash = acct('cash'), equity = cash + gross;
    if (equity > acct('peak_equity')) putAcct.run('peak_equity', equity);
    const dayKey = `day_start:${dateKey}`;
    if (acct(dayKey) === null) putAcct.run(dayKey, equity);
    return { cash, equity, gross_value: gross, peak_equity: acct('peak_equity'), day_start_equity: acct(dayKey), positions: view };
  }

  /** Executes an approved order against the pool observation; returns the fill row. */
  function fill({ at, decisionId, proposal, approval, pool, quote }) {
    const reserves = poolReserves({ sqrtPriceX96: pool.value.sqrt_price_x96, liquidity: pool.value.liquidity, token: pool.value.token });
    const feeBps = pool.value.fee_bps;
    const f = approval.side === 'buy'
      ? simulateFill(reserves, { side: 'buy', usd: approval.usd, feeBps })
      : simulateFill(reserves, { side: 'sell', qty: approval.qty, feeBps });
    let realized = null, entrySignal = proposal.signal;
    db.exec('BEGIN');
    try {
      const cash = acct('cash');
      if (approval.side === 'buy') {
        if (f.usd > cash + 1e-6) throw new Error('insufficient paper cash');
        putAcct.run('cash', cash - f.usd);
        db.prepare('INSERT INTO paper_positions (symbol, token, qty, cost_usd, opened_at, signal) VALUES (?, ?, ?, ?, ?, ?)')
          .run(proposal.symbol, pool.value.token, f.qty, f.usd, at, proposal.signal);
      } else {
        const p = positions().get(proposal.symbol);
        realized = f.usd - p.cost_usd * (f.qty / p.qty);
        entrySignal = p.signal;
        putAcct.run('cash', cash + f.usd);
        db.prepare('DELETE FROM paper_positions WHERE symbol = ?').run(proposal.symbol);
      }
      const r = db.prepare(`INSERT INTO paper_fills (at, decision_id, signal, symbol, side, qty, usd, avg_price, mid_before, quote_mid, fee_bps,
        fee_source, fee_usd, impact_bps, realized_usd, entry_signal, model) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`)
        .run(at, decisionId, proposal.signal, proposal.symbol, approval.side, f.qty, f.usd, f.avg_price, f.mid_before,
          quote?.value?.mid ?? null, feeBps, pool.value.fee_source ?? null, f.fee_usd, f.impact_bps, realized, entrySignal, f.model);
      db.exec('COMMIT');
      return { id: Number(r.lastInsertRowid), ...f, realized_usd: realized, entry_signal: entrySignal };
    } catch (failure) { db.exec('ROLLBACK'); throw failure; }
  }

  function snapshot(at, view) {
    const marksObj = Object.fromEntries([...view.positions].map(([s, p]) => [s, { qty: p.qty, value: p.value, mark: p.mark }]));
    db.prepare('INSERT OR REPLACE INTO paper_equity (at, cash, positions_value, equity, marks) VALUES (?, ?, ?, ?, ?)')
      .run(at, view.cash, view.gross_value, view.equity, JSON.stringify(marksObj));
  }

  /** Realized P&L from closed trades plus unrealized on open positions, grouped by the signal that opened them. */
  function pnlBySignal(view) {
    const out = {};
    const add = (sig, k, v) => { out[sig] ??= { realized_usd: 0, unrealized_usd: 0, closed_trades: 0, wins: 0, fees_usd: 0 }; out[sig][k] += v; };
    for (const f of db.prepare('SELECT * FROM paper_fills').all()) {
      add(f.entry_signal, 'fees_usd', f.fee_usd);
      if (f.side === 'sell') { add(f.entry_signal, 'realized_usd', f.realized_usd); add(f.entry_signal, 'closed_trades', 1); if (f.realized_usd > 0) add(f.entry_signal, 'wins', 1); }
    }
    for (const [, p] of view.positions) add(p.signal, 'unrealized_usd', p.value - p.cost_usd);
    return out;
  }

  return { positions, portfolio, fill, snapshot, pnlBySignal, fills: () => db.prepare('SELECT * FROM paper_fills ORDER BY id').all(),
    equityHistory: () => db.prepare('SELECT at, cash, positions_value, equity FROM paper_equity ORDER BY at').all(), startingCash: () => acct('starting_cash') };
}
