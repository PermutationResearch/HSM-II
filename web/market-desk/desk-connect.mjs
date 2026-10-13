// Policy for the owner's broker and wallet connections (CONNECT_FLOW.md). The desk's own code makes every Robinhood
// call; agents never get broker tools. A Level 1 agent sees a positions summary as unverified context, nothing more.
//
// Two locks on any order: the owner's confirmation of an exact previewed order, and Robinhood trade approvals
// confirmed ON by a fresh read immediately before the call. Every result parser fails closed: an approvals setting it
// cannot read is "off", and an order reply it cannot read as "awaiting your approval" is a breach, which drops the
// level to 2 and is recorded.
import { createHash, randomBytes } from 'node:crypto';
import { recoverPersonalSignAddress } from './eth-signature.mjs';

export const LEVELS = Object.freeze([
  { level: 0, name: 'Market data', summary: 'Research public markets. Nothing is connected.' },
  { level: 1, name: 'See my portfolio', summary: 'Ideas consider what you already hold.' },
  { level: 2, name: 'Preview orders', summary: 'See the exact order Robinhood would accept, without placing it.' },
  { level: 3, name: 'Stage orders for my approval', summary: 'Put a limit order in your Robinhood app as a proposal; you tap to place it.' },
]);

// The Robinhood tools the desk itself may call at each level (cumulative). Nothing else is ever called.
const L1 = ['get_portfolio', 'get_equity_positions', 'get_crypto_positions', 'get_option_positions', 'get_watchlists', 'get_watchlist_items', 'get_trade_approval_setting'];
const L2 = [...L1, 'get_equity_tradability', 'get_equity_quotes', 'review_equity_order', 'get_accounts'];
const L3 = [...L2, 'place_equity_order'];
export const LEVEL_TOOLS = Object.freeze({ 0: Object.freeze([]), 1: Object.freeze(L1), 2: Object.freeze(L2), 3: Object.freeze(L3) });
// Refused at every level, even if a future change adds them to a list above.
export const NEVER_TOOLS = Object.freeze(['place_option_order', 'exercise_option', 'cancel_option_exercise', 'place_crypto_order', 'place_advanced_order',
  'cancel_advanced_order', 'decline_trade_approval', 'create_alert', 'update_alert', 'delete_alert', 'create_scan', 'run_scan', 'update_scan_filters',
  'update_scan_config', 'create_watchlist', 'update_watchlist', 'follow_watchlist', 'unfollow_watchlist', 'add_to_watchlist', 'remove_from_watchlist',
  'add_option_to_watchlist', 'remove_option_from_watchlist', 'mark_alerts_read']);
export const DEFAULT_LIMITS = Object.freeze({ max_order_usd: 500, max_daily_staged_usd: 2000 });
export const APPROVALS_FRESH_S = 600;
export const PREVIEW_TTL_S = 120;
const WALLET_CHALLENGE_TTL_S = 600;
const STATE_KEY = 'desk_connections';

const SCHEMA = `
CREATE TABLE IF NOT EXISTS desk_broker_calls (id INTEGER PRIMARY KEY, at REAL NOT NULL, tool TEXT NOT NULL, level INTEGER NOT NULL,
  purpose TEXT NOT NULL, ok INTEGER NOT NULL, error TEXT, result_sha256 TEXT);
CREATE TABLE IF NOT EXISTS desk_stagings (id INTEGER PRIMARY KEY, at REAL NOT NULL, call_id INTEGER NOT NULL, symbol TEXT NOT NULL, side TEXT NOT NULL,
  quantity REAL NOT NULL, limit_price REAL NOT NULL, notional_usd REAL NOT NULL, status TEXT NOT NULL, order_ref TEXT, detail TEXT NOT NULL);`;

const sha = v => createHash('sha256').update(JSON.stringify(v ?? null)).digest('hex');

/** Walks a reply and yields [path, value] pairs for scalar leaves. */
function* leaves(value, path = []) {
  if (value === null || typeof value !== 'object') { yield [path.join('.'), value]; return; }
  for (const [k, v] of Object.entries(value)) yield* leaves(v, [...path, k]);
}

/** true only when the reply says approvals are on; false when it says off; null when it cannot be read (treated as off). */
export function approvalsOn(result) {
  let on = false, off = false;
  for (const [path, value] of leaves(result)) {
    if (!/approv/i.test(path)) continue;
    if (value === true || (typeof value === 'string' && /^(on|enabled|true|required)$/i.test(value))) on = true;
    if (value === false || (typeof value === 'string' && /^(off|disabled|false|not_required)$/i.test(value))) off = true;
  }
  if (on && !off) return true;
  if (off && !on) return false;
  return null;
}

/** 'pending_approval' only when the reply clearly says the order awaits the owner; otherwise 'not_pending' or 'unknown'. */
export function classifyPlaced(result) {
  const states = [...leaves(result)].filter(([p, v]) => /(^|\.)(state|status)$/i.test(p) && typeof v === 'string').map(([, v]) => v.toLowerCase());
  if (!states.length) return 'unknown';
  if (states.every(s => /pend.*approv|await.*approv|propos|needs?_approv|requires?_approv/.test(s))) return 'pending_approval';
  return 'not_pending';
}

const orderRef = result => [...leaves(result)].find(([p, v]) => /(^|\.)(id|order_id|proposal_id)$/i.test(p) && typeof v === 'string')?.[1] ?? null;

/**
 * Maps an exact limit order onto a tool's live input schema. Unknown required fields are refused, never guessed.
 * Returns { args } or { error }.
 */
export function mapOrderArgs(schema, { symbol, side, quantity, limitPrice, account }) {
  const props = schema?.properties ?? {};
  const required = new Set(schema?.required ?? []);
  const args = {}, used = new Set();
  const pick = (re) => Object.keys(props).find(k => re.test(k) && !used.has(k));
  const set = (key, value) => { if (key) { args[key] = value; used.add(key); } return key; };
  const enumPick = (key, re, reject = /$^/) => (props[key]?.enum ? props[key].enum.find(v => re.test(String(v)) && !reject.test(String(v))) : null);
  if (!set(pick(/^(symbol|ticker|instrument_symbol)$/i), symbol)) return { error: 'the order tool has no symbol field' };
  const sideKey = pick(/^side$/i);
  if (!sideKey) return { error: 'the order tool has no side field' };
  set(sideKey, enumPick(sideKey, new RegExp(`^${side}$`, 'i')) ?? side);
  if (!set(pick(/^(quantity|shares|qty)$/i), quantity)) return { error: 'the order tool has no share quantity field' };
  if (!set(pick(/^(limit_price|price)$/i), limitPrice)) return { error: 'the order tool has no limit price field' };
  const typeKey = pick(/^(type|order_type)$/i);
  if (typeKey) {
    const limit = props[typeKey].enum ? enumPick(typeKey, /limit/i, /stop/i) : 'limit';
    if (!limit) return { error: `${typeKey} offers no plain limit order` };
    set(typeKey, limit);
  }
  const tifKey = pick(/^(time_in_force|tif)$/i);
  if (tifKey) {
    const tif = props[tifKey].enum ? enumPick(tifKey, /^(gfd|day)$/i) : 'gfd';
    if (tif) set(tifKey, tif);
    else if (required.has(tifKey)) return { error: `${tifKey} offers no day order` };
  }
  const accountKey = pick(/^(account|account_number|account_id)$/i);
  if (accountKey) {
    if (account) set(accountKey, account);
    else if (required.has(accountKey)) return { error: 'the order tool needs an account and the MCP account could not be identified' };
  }
  const missing = [...required].filter(k => !used.has(k));
  if (missing.length) return { error: `the order tool requires fields the desk does not fill: ${missing.join(', ')}` };
  return { args };
}

/** The one account that reads as the agent/MCP account, by any of its text fields; null when not exactly one. */
export function agentAccount(accountsReply) {
  const list = Array.isArray(accountsReply) ? accountsReply : Object.values(accountsReply ?? {}).find(Array.isArray) ?? [];
  const matches = list.filter(a => Object.values(a ?? {}).some(v => typeof v === 'string' && /\b(mcp|agent|agentic)\b/i.test(v)));
  if (matches.length !== 1) return null;
  const a = matches[0];
  return a.account_number ?? a.number ?? a.id ?? a.account_id ?? null;
}

/** A positions summary safe for agent context: symbols, quantities and values only, no account numbers. */
export function positionsSummary(reply) {
  const rows = [];
  const walk = v => {
    if (Array.isArray(v)) { v.forEach(walk); return; }
    if (v && typeof v === 'object') {
      const symbol = v.symbol ?? v.ticker ?? v.currency_code ?? null;
      const quantity = v.quantity ?? v.shares ?? null;
      if (typeof symbol === 'string' && quantity !== null) {
        rows.push({ symbol, quantity: Number(quantity), market_value: v.market_value != null ? Number(v.market_value) : v.equity != null ? Number(v.equity) : null });
        return;
      }
      Object.values(v).forEach(walk);
    }
  };
  walk(reply);
  return rows;
}

export function createConnections(store, { broker = null, now = () => Date.now() / 1000 } = {}) {
  const { db } = store;
  db.exec(SCHEMA);
  const previews = new Map();
  const state = () => store.getState(STATE_KEY, { level: 0, robinhood: null, wallet: null, limits: { ...DEFAULT_LIMITS }, breaches: [] });
  const save = s => store.setState(STATE_KEY, s);
  const record = db.prepare('INSERT INTO desk_broker_calls (at, tool, level, purpose, ok, error, result_sha256) VALUES (?, ?, ?, ?, ?, ?, ?)');

  /** The only path to Robinhood. Refuses tools outside the current level, and all NEVER_TOOLS. */
  async function brokerCall(tool, args, purpose, { level = state().level } = {}) {
    if (NEVER_TOOLS.includes(tool) || !LEVEL_TOOLS[level]?.includes(tool)) {
      record.run(now(), tool, level, purpose, 0, 'refused by policy', null);
      throw Object.assign(new Error(`${tool} is not allowed at level ${level}`), { code: 'POLICY_REFUSED' });
    }
    if (!broker) throw new Error('Robinhood is not connected');
    try {
      const result = await broker.call(tool, args);
      record.run(now(), tool, level, purpose, 1, null, sha(result));
      return result;
    } catch (failure) {
      record.run(now(), tool, level, purpose, 0, String(failure.message).slice(0, 300), null);
      throw failure;
    }
  }

  async function readApprovals(level) {
    const reply = await brokerCall('get_trade_approval_setting', {}, 'safety check before acting', { level: Math.max(level, 1) });
    const on = approvalsOn(reply) === true;
    const s = state();
    if (s.robinhood) { s.robinhood.approvals = { on, checked_at: now(), readable: approvalsOn(reply) !== null }; save(s); }
    return on;
  }

  const api = {
    state,
    levels: LEVELS,
    receipts: (limit = 50) => db.prepare('SELECT * FROM desk_broker_calls ORDER BY id DESC LIMIT ?').all(limit),
    stagings: () => db.prepare('SELECT * FROM desk_stagings ORDER BY id DESC').all().map(r => ({ ...r, detail: JSON.parse(r.detail) })),

    /** After sign-in: lists tools, reads positions and the approvals setting. Level 1 needs this to have succeeded. */
    async verify() {
      if (!broker) throw new Error('Robinhood is not connected');
      const tools = await broker.listTools();
      const names = new Set(tools.map(t => t.name));
      const s = state();
      s.robinhood = { ...(s.robinhood ?? {}), connected_at: s.robinhood?.connected_at ?? now(), verified_at: now(), tool_count: tools.length,
        schemas: Object.fromEntries(tools.filter(t => ['review_equity_order', 'place_equity_order'].includes(t.name)).map(t => [t.name, t.inputSchema ?? {}])),
        missing: L3.filter(t => !names.has(t)) };
      save(s);
      let positions = null, approvals = null;
      try { positions = positionsSummary(await brokerCall('get_equity_positions', {}, 'connection check', { level: 1 })).length; } catch (failure) { positions = `error: ${failure.message}`; }
      try { approvals = await readApprovals(1); } catch (failure) { approvals = `error: ${failure.message}`; }
      return { tools: tools.length, missing: state().robinhood.missing, positions, approvals_on: approvals };
    },

    /** Lowering is always allowed. Raising needs a verified connection, and Level 3 needs approvals ON read recently. */
    setLevel(level) {
      if (!Number.isInteger(level) || level < 0 || level > 3) throw new Error('level must be 0, 1, 2 or 3');
      const s = state();
      if (level > s.level) {
        if (level >= 1 && !s.robinhood?.verified_at) throw new Error('connect and verify Robinhood first');
        if (level === 3) {
          const a = s.robinhood.approvals;
          if (!a?.on || now() - a.checked_at > APPROVALS_FRESH_S) {
            throw new Error('turn trade approvals ON in Robinhood (MCP account tab → your agent → Safety Controls → Trade approvals), then check again');
          }
          if (s.robinhood.missing?.length) throw new Error(`Robinhood does not offer: ${s.robinhood.missing.join(', ')}`);
        }
      }
      s.level = level;
      save(s);
      return s;
    },

    setLimits({ max_order_usd, max_daily_staged_usd }) {
      for (const [k, v] of Object.entries({ max_order_usd, max_daily_staged_usd })) if (!(Number.isFinite(v) && v > 0 && v <= 100_000)) throw new Error(`${k} must be between 0 and 100000`);
      if (max_order_usd > max_daily_staged_usd) throw new Error('the per-order limit cannot exceed the daily limit');
      const s = state();
      s.limits = { max_order_usd, max_daily_staged_usd };
      save(s);
      return s.limits;
    },

    async approvalsCheck() { return readApprovals(state().level); },

    /** Positions for a Level 1+ research run, as unverified context. */
    async portfolioContext() {
      // The level guard in brokerCall alone decides: below level 1 the read is refused (and recorded), never made.
      let reply;
      try { reply = await brokerCall('get_equity_positions', {}, 'context for research'); }
      catch (failure) { if (failure.code === 'POLICY_REFUSED') return null; throw failure; }
      const positions = positionsSummary(reply);
      return { source: 'robinhood:get_equity_positions', verified: false, as_of: now(), positions };
    },

    /** Level 2+: Robinhood's own review of the exact limit order for an accepted call. Nothing is placed. */
    async preview({ call, quantity, limitPrice }) {
      const s = state();
      if (s.level < 2) throw new Error('previewing orders needs level 2');
      if (!call || call.owner_action !== 'accepted' || call.closed_at) throw new Error('only an accepted, open call can be staged');
      if (!(Number.isFinite(quantity) && quantity > 0) || !(Number.isFinite(limitPrice) && limitPrice > 0)) throw new Error('quantity and limit price must be positive numbers');
      const notional = Math.round(quantity * limitPrice * 100) / 100;
      if (notional > s.limits.max_order_usd) throw new Error(`$${notional} is over your per-order limit of $${s.limits.max_order_usd}`);
      const dayStart = Math.floor(now() / 86_400) * 86_400;
      // Every order sent today counts, including any that did not wait for approval.
      const today = db.prepare('SELECT COALESCE(SUM(notional_usd), 0) AS n FROM desk_stagings WHERE at >= ?').get(dayStart).n;
      if (today + notional > s.limits.max_daily_staged_usd) throw new Error(`staging $${notional} would pass your daily limit of $${s.limits.max_daily_staged_usd} ($${today} staged today)`);
      if (db.prepare("SELECT 1 FROM desk_stagings WHERE call_id = ? AND status = 'pending_approval'").get(call.id)) throw new Error(`call ${call.id} already has an order waiting in Robinhood`);
      const schema = s.robinhood?.schemas?.review_equity_order;
      if (!schema) throw new Error('Robinhood did not list review_equity_order; verify the connection again');
      let account = null;
      if (Object.keys(schema.properties ?? {}).some(k => /^(account|account_number|account_id)$/i.test(k))) {
        account = agentAccount(await brokerCall('get_accounts', {}, 'finding your MCP account'));
      }
      const mapped = mapOrderArgs(schema, { symbol: call.symbol, side: call.side, quantity, limitPrice, account });
      if (mapped.error) throw new Error(mapped.error);
      const placeSchema = s.robinhood.schemas.place_equity_order;
      const placeMapped = placeSchema ? mapOrderArgs(placeSchema, { symbol: call.symbol, side: call.side, quantity, limitPrice, account }) : { error: 'Robinhood did not list place_equity_order' };
      const review = await brokerCall('review_equity_order', mapped.args, `review for idea #${call.id}`);
      const id = randomBytes(12).toString('hex');
      previews.set(id, { id, call_id: call.id, symbol: call.symbol, side: call.side, quantity, limit_price: limitPrice, notional, args: placeMapped.args ?? null,
        place_error: placeMapped.error ?? null, created_at: now(), used: false });
      return { preview_id: id, expires_in_s: PREVIEW_TTL_S, order: { symbol: call.symbol, side: call.side, quantity, limit_price: limitPrice, notional_usd: notional, type: 'limit', time_in_force: 'day' },
        robinhood_review: review, can_stage: !placeMapped.error && s.level >= 3, stage_blocker: placeMapped.error ?? (s.level < 3 ? 'staging needs level 3' : null) };
    },

    /**
     * Level 3: stages exactly the previewed order. Re-reads approvals right before placing; never places if they are not
     * clearly ON. A reply that does not read as "awaiting your approval" is a breach.
     */
    async stage(previewId) {
      const p = previews.get(previewId);
      if (!p || p.used) throw new Error('this preview is unknown or already used; preview again');
      if (now() - p.created_at > PREVIEW_TTL_S) { previews.delete(previewId); throw new Error('this preview expired; preview again so prices are current'); }
      if (state().level < 3) throw new Error('staging needs level 3');
      if (!p.args) throw new Error(p.place_error ?? 'the order could not be mapped');
      p.used = true;
      if (!(await readApprovals(3))) {
        const s = state(); s.level = 2; save(s);
        throw new Error('Robinhood trade approvals are not ON, so nothing was sent. Your level is back to 2. Turn approvals on, then check again.');
      }
      const reply = await brokerCall('place_equity_order', p.args, `idea #${p.call_id}, waiting for your approval`, { level: 3 });
      const status = classifyPlaced(reply);
      const detail = { classification: status, reply_sha256: sha(reply), preview_id: previewId };
      db.prepare('INSERT INTO desk_stagings (at, call_id, symbol, side, quantity, limit_price, notional_usd, status, order_ref, detail) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)')
        .run(now(), p.call_id, p.symbol, p.side, p.quantity, p.limit_price, p.notional, status, orderRef(reply), JSON.stringify(detail));
      if (status !== 'pending_approval') {
        const s = state();
        s.level = 2;
        s.breaches = [...(s.breaches ?? []), { at: now(), call_id: p.call_id, classification: status, note: 'order reply did not read as awaiting approval' }];
        save(s);
        return { status, alert: 'Robinhood did not report this order as waiting for your approval. Open the Robinhood app now and check your MCP account orders. Your level is back to 2.' };
      }
      return { status, order_ref: orderRef(reply), next: 'Open the Robinhood app, review the proposed order in your MCP account, and place it if you agree.' };
    },

    disconnect() { const s = state(); s.level = 0; s.robinhood = null; save(s); return s; },

    // Wallets: public address, then proof of control by a signed message. Never keys, never transactions here.
    watchWallet(address) {
      if (!/^0x[0-9a-fA-F]{40}$/.test(String(address))) throw new Error('a wallet address is 0x followed by 40 hex characters');
      const s = state();
      s.wallet = { address: address.toLowerCase(), level: 'W0', watched_at: now(), verified_at: null, challenge: null };
      save(s);
      return s.wallet;
    },
    walletChallenge() {
      const s = state();
      if (!s.wallet) throw new Error('add a wallet address first');
      const nonce = randomBytes(16).toString('hex');
      const issued = new Date(now() * 1000).toISOString(), expires = new Date((now() + WALLET_CHALLENGE_TTL_S) * 1000).toISOString();
      const message = ['Market Desk: link this wallet to my desk', `Address: ${s.wallet.address}`, `Nonce: ${nonce}`, `Issued: ${issued}`, `Expires: ${expires}`,
        'Signing proves I control this address. It does not approve any transaction, transfer or spending.'].join('\n');
      s.wallet.challenge = { message, nonce, expires_at: now() + WALLET_CHALLENGE_TTL_S };
      save(s);
      return { message };
    },
    verifyWallet(signature) {
      const s = state();
      const c = s.wallet?.challenge;
      if (!c) throw new Error('ask for a message to sign first');
      if (now() > c.expires_at) { s.wallet.challenge = null; save(s); throw new Error('the message expired; ask for a new one'); }
      let signer;
      try { signer = recoverPersonalSignAddress(c.message, signature); } catch (failure) { throw new Error(`the signature could not be read: ${failure.message}`); }
      s.wallet.challenge = null; // single use, matched or not
      if (signer !== s.wallet.address) { save(s); throw new Error(`that signature is from ${signer}, not ${s.wallet.address}`); }
      s.wallet.level = 'W1';
      s.wallet.verified_at = now();
      save(s);
      return s.wallet;
    },
    forgetWallet() { const s = state(); s.wallet = null; save(s); return s; },
  };
  return api;
}
