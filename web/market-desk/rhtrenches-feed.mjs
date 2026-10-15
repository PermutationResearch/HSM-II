// Public reference feed only. Provider classifications are displayed with
// attribution; they never acquire our independent pool/accounting evidence.
import { randomUUID } from "node:crypto";
const ADDRESS = /^0x[0-9a-f]{40}$/i, HASH = /^0x[0-9a-f]{64}$/i;
const CACHE_MS = 10_000, LABEL_MS = 60_000, STALE_MS = 30_000, MAX_BYTES = 4 * 1024 * 1024;
const finite = value => typeof value === "number" && Number.isFinite(value);
const text = (value, max = 256) => typeof value === "string" ? value.slice(0, max) : null;
const tags = values => Array.isArray(values) ? values.filter(value => typeof value === "string").slice(0, 64).map(value => value.slice(0, 256)) : [];
const safeUrl = value => {
  try {
    const url = new URL(value);
    return url.protocol === "https:" && url.hostname === "dexscreener.com" && !url.port && !url.username && !url.password && !url.search && !url.hash
      && /^\/robinhood\/0x(?:[0-9a-f]{40}|[0-9a-f]{64})\/?$/i.test(url.pathname) ? url.href : null;
  }
  catch { return null; }
};
function normalizeRow(value) {
  if (!value || typeof value !== "object" || !(Number.isSafeInteger(value.id) && value.id >= 0 || typeof value.id === "string" && value.id.length > 0 && value.id.length <= 256)
    || !finite(value.ts) || value.ts < 0 || !HASH.test(value.tx || "") || !ADDRESS.test(value.wallet || "") || !ADDRESS.test(value.token || "") || !["buy", "sell"].includes(value.side)) return null;
  const row = { id: `rhtrenches:${value.id}`, upstream_id: value.id, ts: value.ts, tx: value.tx.toLowerCase(), wallet: value.wallet.toLowerCase(), token: value.token.toLowerCase(), side: value.side };
  for (const key of ["usd", "amount", "price", "block", "followers", "mark", "liquidity", "mcap", "buys24", "sells24", "pair_created_at"]) row[key] = finite(value[key]) && value[key] >= 0 ? value[key] : null;
  for (const key of ["symbol", "name", "handle", "display_name", "priced", "funding"]) row[key] = text(value[key]);
  for (const key of ["quote_token", "payer"]) row[key] = ADDRESS.test(value[key] || "") ? value[key].toLowerCase() : null;
  for (const key of ["is_stock", "new_position", "two_sided", "firstbuy", "first_buy"]) if ([0, 1, true, false].includes(value[key])) row[key] = value[key];
  row.pair_url = safeUrl(value.pair_url);
  row.flags = tags(value.flags);
  row.origin = "rhtrenches-public";
  row.provider = "rhtrenches.com";
  row.pool_verified = false;
  row.wallet_settlement_verified = false;
  row.wallet_source = "external-provider";
  row.canonicality = "external";
  row.provider_fields = Object.fromEntries(["flags", "priced", "is_stock", "new_position", "two_sided", "funding", "firstbuy", "first_buy"].filter(key => Object.hasOwn(row, key)).map(key => [key, structuredClone(row[key])]));
  return row;
}

function normalizeStatus(value) {
  if (!value || value.ok !== true || value.chain_id !== 4663) return null;
  const result = { ok: true, chain_id: 4663 };
  for (const key of ["wallets", "uptime", "lag_seconds", "last_block", "indexer_age", "trades", "first_ts", "viewers", "last_ts", "server_ts"]) result[key] = finite(value[key]) ? value[key] : null;
  for (const key of ["chain", "chain_name", "source"]) result[key] = text(value[key]);
  return result;
}
const normalizeLabels = value => value && typeof value === "object" && !Array.isArray(value)
  ? Object.fromEntries(Object.entries(value).slice(0, 5000).map(([id, values]) => [id.slice(0, 256), tags(values)])) : null;
// These are provider market assessments, not independent local risk proofs.
const normalizeProviderTokens = (value, source, fetchedAt) => {
  if (!Array.isArray(value) || value.length > 5000) return null;
  const entries = new Map();
  for (const token of value) {
    if (!ADDRESS.test(token?.token || '')) continue;
    const address = token.token.toLowerCase();
    const metrics = Object.fromEntries(['traders', 'buyers', 'holders', 'usd_in', 'usd_out', 'first_ts', 'last_ts', 'mark', 'liquidity', 'volume24', 'pair_created_at', 'buys24', 'sells24', 'mcap']
      .map(key => [key, finite(token[key]) && token[key] >= 0 ? token[key] : null]));
    for (const key of ['net_usd', 'change24', 'since_first_buy_pct']) metrics[key] = finite(token[key]) ? token[key] : null;
    const first = token.first_buyer;
    const firstBuyer = first && typeof first === 'object' && typeof first.handle === 'string' ? {
      handle: text(first.handle), ts: finite(first.ts) && first.ts >= 0 ? first.ts : null,
      price: finite(first.price) && first.price >= 0 ? first.price : null,
      followers: finite(first.followers) && first.followers >= 0 ? first.followers : null,
    } : null;
    entries.set(address, { ...metrics, token: address, symbol: text(token.symbol) || address.slice(0, 10), name: text(token.name),
      is_stock: [0, false].includes(token.is_stock) ? false : [1, true].includes(token.is_stock) ? true : null,
      first_buyer: firstBuyer, pair_url: safeUrl(token.pair_url), origin: 'rhtrenches-public', source,
      fetched_at: fetchedAt / 1000,
      flags: [['drained', 'pool drained'], ['honeypot', 'potential honeypot'], ['parked', 'parked liquidity']]
        .filter(([key]) => token[key] === true).map(([, label]) => label) });
  }
  return value.length && !entries.size ? null : [...entries.values()];
};
const orderedRows = values => [...values].sort((a, b) => b.ts - a.ts || String(b.upstream_id).localeCompare(String(a.upstream_id), undefined, { numeric: true })).slice(0, 500);

async function boundedJson(response) {
  if (!response?.ok) throw new Error("Public feed unavailable");
  if (Number(response.headers?.get?.("content-length")) > MAX_BYTES) throw new Error("Public feed response too large");
  if (!response.body?.getReader) return response.json(); // injected response seam
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let bytes = 0, body = "";
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      bytes += value.byteLength;
      if (bytes > MAX_BYTES) { await reader.cancel(); throw new Error("Public feed response too large"); }
      body += decoder.decode(value, { stream: true });
    }
    return JSON.parse(body + decoder.decode());
  } finally { reader.releaseLock(); }
}

export function createRhtrenchesFeed({ fetchImpl = globalThis.fetch, now = Date.now, baseUrl = "https://rhtrenches.com", webSocketFactory = null, onUpdate = null } = {}) {
  const base = new URL(baseUrl);
  if (!["http:", "https:"].includes(base.protocol) || base.username || base.password) throw new TypeError("Public feed base URL must be HTTP(S) without credentials");
  const source = { id: "rhtrenches-public", name: "rhtrenches.com", url: base.origin };
  const instanceId = randomUUID();
  let tape = [], status = null, labelMap = {}, fetchedAt = null, attemptedAt = null, labelsAt = null, labelsAttemptAt = null;
  let error = null, labelsError = null, excludedRows = 0, pending = null, closed = false, controller = null;
  let revision = 0, socket = null, detachSocket = null, reconnectTimer = null, pingTimer = null, idleTimer = null;
  let reconnectDelay = 2000, lastReadAt = null, streamAt = null, streamObservedAt = null, streamError = null, httpAt = null;
  let labelsStreamRevision = 0, statusStreamRevision = 0;
  let tokenSignals = [], tokensAt = null, tokensError = null;
  const rowStreamRevisions = new Map();

  const snapshot = () => {
    const time = now(), age = fetchedAt === null ? null : Math.max(0, (time - fetchedAt) / 1000);
    const providerAge = finite(status?.server_ts) ? Math.max(0, time / 1000 - status.server_ts) : null;
    const streamFresh = socket?.readyState === 1 && streamObservedAt !== null && time - streamObservedAt <= STALE_MS;
    const enriched = tape.map(row => ({ ...row, provider_labels: tags(labelMap[String(row.upstream_id)]), provider_fields: { ...row.provider_fields, labels: tags(labelMap[String(row.upstream_id)]) } }));
    return structuredClone({
      tape: enriched, status, provider_status: status, source, revision, instance_id: instanceId,
      tokens: tokenSignals,
      token_signals: tokenSignals.map(({ token, symbol, origin, source, fetched_at, flags }) => ({ token, symbol, origin, source, fetched_at, flags })),
      token_signals_fetched_at: tokensAt === null ? null : tokensAt / 1000,
      token_signals_stale: closed || tokensAt === null || Boolean(tokensError) || time - tokensAt > LABEL_MS,
      token_signals_error: tokensError,
      transport: socket?.readyState === 1 ? "websocket" : socket ? "connecting" : "http",
      stream_error: streamError, stream_last_message_at: streamAt === null ? null : streamAt / 1000,
      http_error: error, http_fetched_at: httpAt === null ? null : httpAt / 1000,
      labels: Object.fromEntries(enriched.map(row => [row.id, row.provider_labels])),
      fetched_at: fetchedAt === null ? null : fetchedAt / 1000, last_attempt_at: attemptedAt === null ? null : attemptedAt / 1000,
      age_seconds: age, provider_age_seconds: providerAge,
      latest_trade_age_seconds: tape.length ? Math.max(0, time / 1000 - Math.max(...tape.map(row => row.ts))) : null,
      stale: closed || fetchedAt === null || !streamFresh && (Boolean(error) || age * 1000 > STALE_MS || providerAge !== null && providerAge * 1000 > STALE_MS),
      error: closed ? "Public feed closed" : streamFresh ? null : error, excluded_rows: excludedRows,
      labels_stale: labelsAt === null || Boolean(labelsError) || time - labelsAt > LABEL_MS,
      labels_error: labelsError, labels_fetched_at: labelsAt === null ? null : labelsAt / 1000,
      accounting_eligible: false,
    });
  };

  const publish = () => {
    revision++;
    if (!closed && typeof onUpdate === "function") {
      try { onUpdate(snapshot()); } catch { /* A consumer cannot stop ingestion. */ }
    }
  };
  const mergeRows = (rows, sinceRevision = null) => {
    const merged = new Map(tape.map(row => [row.id, row]));
    for (const row of rows) {
      if (sinceRevision !== null && (rowStreamRevisions.get(row.id) ?? -1) > sinceRevision) continue;
      const previous = merged.get(row.id);
      if (!previous || previous.ts <= row.ts) merged.set(row.id, row);
    }
    tape = orderedRows(merged.values());
    const retained = new Set(tape.map(row => row.id));
    for (const id of rowStreamRevisions.keys()) if (!retained.has(id)) rowStreamRevisions.delete(id);
  };
  const stopSocket = () => {
    clearInterval(pingTimer); pingTimer = null;
    const previous = socket; socket = null;
    detachSocket?.(); detachSocket = null;
    try { previous?.close(); } catch { /* Socket may already be closed. */ }
  };
  const demandActive = () => !closed && lastReadAt !== null && now() - lastReadAt < 60_000;
  const reconnect = () => {
    if (!demandActive() || reconnectTimer) return;
    reconnectTimer = setTimeout(() => { reconnectTimer = null; if (demandActive()) connect(); }, reconnectDelay);
    reconnectTimer.unref?.();
    reconnectDelay = Math.min(6000, reconnectDelay + 2000);
  };
  const connect = () => {
    if (closed || socket || typeof webSocketFactory !== "function") return;
    let current;
    try {
      const url = new URL("/ws", base); url.protocol = base.protocol === "https:" ? "wss:" : "ws:";
      current = webSocketFactory(url.href); socket = current;
      current.binaryType = "arraybuffer";
    } catch { streamError = "Public stream unavailable; HTTP recovery active"; publish(); reconnect(); return; }
    const active = () => !closed && socket === current;
    const disconnected = () => {
      if (!active()) return;
      stopSocket(); streamError = "Public stream disconnected; HTTP recovery active";
      publish(); reconnect();
    };
    const opened = () => {
      if (!active()) return;
      streamError = null; reconnectDelay = 2000;
      pingTimer = setInterval(() => { try { if (active() && current.readyState === 1) current.send("p"); } catch { disconnected(); } }, 20_000);
      pingTimer.unref?.(); publish();
    };
    const message = event => {
      if (!active()) return;
      try {
        let data = event.data;
        if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) {
          if (data.byteLength > MAX_BYTES) throw new Error("oversized");
          data = new TextDecoder().decode(data);
        }
        if (typeof data !== "string") return;
        if (data.length > MAX_BYTES || new TextEncoder().encode(data).byteLength > MAX_BYTES) throw new Error("oversized");
        if (data === "p" || data === "pong") return;
        const frame = JSON.parse(data);
        if (frame.type === "fills" && Array.isArray(frame.data)) {
          const rows = frame.data.slice(0, 500).map(normalizeRow).filter(Boolean);
          if (frame.data.length && !rows.length) throw new Error("invalid fills");
          excludedRows += Math.max(0, frame.data.length - rows.length);
          mergeRows(rows);
          for (const row of rows) rowStreamRevisions.set(row.id, revision + 1);
          if (rows.length) { fetchedAt = now(); streamObservedAt = now(); }
        } else if (frame.type === "hello") {
          const next = normalizeStatus(frame.data);
          if (!next) throw new Error("invalid status");
          status = next; statusStreamRevision = revision + 1;
          fetchedAt = now(); streamObservedAt = now();
        } else if (frame.type === "labels") {
          const next = normalizeLabels(frame.data);
          if (!next) throw new Error("invalid labels");
          labelMap = Object.fromEntries(Object.entries({ ...labelMap, ...next }).slice(-5000));
          labelsStreamRevision = revision + 1; labelsAt = now(); labelsError = null;
        } else return;
        streamAt = now(); streamError = null; publish();
      } catch { streamError = "Invalid public stream message ignored"; publish(); }
    };
    for (const [type, handler] of [["open", opened], ["message", message], ["error", disconnected], ["close", disconnected]]) current.addEventListener(type, handler);
    detachSocket = () => { for (const [type, handler] of [["open", opened], ["message", message], ["error", disconnected], ["close", disconnected]]) current.removeEventListener(type, handler); };
    publish();
  };
  const demand = () => {
    if (typeof webSocketFactory !== "function") return;
    lastReadAt = now();
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => { clearTimeout(reconnectTimer); reconnectTimer = null; stopSocket(); publish(); }, 60_000);
    idleTimer.unref?.();
    if (!socket && !reconnectTimer) connect();
  };

  const refresh = async () => {
    const startedRevision = revision;
    attemptedAt = now();
    const wantLabels = labelsAttemptAt === null || attemptedAt - labelsAttemptAt >= LABEL_MS;
    if (wantLabels) labelsAttemptAt = attemptedAt;
    controller = new AbortController();
    const active = controller;
    const timeout = setTimeout(() => active.abort(), 8000);
    const get = async path => boundedJson(await fetchImpl(new URL(path, base), { signal: active.signal, credentials: "omit", redirect: "error", headers: { accept: "application/json" } }));
    try {
      const results = await Promise.allSettled([get("/api/tape?stocks=true&limit=500"), get("/api/status"), ...(wantLabels ? [get("/api/labels?stocks=true"), get("/api/tokens?stocks=true")] : [])]);
      if (closed) return;
      if (wantLabels) {
        const tokenResult = results[3];
        const nextTokens = tokenResult.status === 'fulfilled'
          ? normalizeProviderTokens(tokenResult.value, new URL('/api/tokens', base).href, now()) : null;
        if (nextTokens) { tokenSignals = nextTokens; tokensAt = now(); tokensError = null; }
        else tokensError = 'Public token signals unavailable; last assessment retained';
        const labels = results[2];
        const normalized = labels.status === "fulfilled" ? normalizeLabels(labels.value) : null;
        if (normalized) {
          if (labelsStreamRevision <= startedRevision) labelMap = normalized;
          labelsAt = now(); labelsError = null;
        } else labelsError = "Public label enrichment unavailable; last labels retained";
      }
      if (results[0].status !== "fulfilled" || results[1].status !== "fulfilled") { error = "Public feed unavailable; last snapshot retained"; return; }
      const rows = results[0].value, nextStatus = results[1].value;
      const normalizedStatus = normalizeStatus(nextStatus);
      if (!Array.isArray(rows) || !normalizedStatus) { error = "Public feed schema changed; last snapshot retained"; return; }
      const unique = new Map();
      let excluded = 0;
      for (const row of rows.slice(0, 500)) {
        const normalized = normalizeRow(row);
        if (!normalized) { excluded++; continue; }
        if (!unique.has(normalized.id)) unique.set(normalized.id, normalized);
      }
      if (rows.length && !unique.size) { error = "Public tape schema changed; last snapshot retained"; return; }
      mergeRows(unique.values(), startedRevision);
      if (statusStreamRevision <= startedRevision) status = normalizedStatus;
      excludedRows = excluded + Math.max(0, rows.length - 500);
      fetchedAt = now(); httpAt = now(); error = null;
    } finally { clearTimeout(timeout); if (controller === active) controller = null; if (!closed) publish(); }
  };

  const read = async () => {
    if (closed) return snapshot();
    demand();
    if (pending) { await pending; return snapshot(); }
    if (attemptedAt !== null && now() - attemptedAt < CACHE_MS) return snapshot();
    pending = refresh().catch(() => { error = "Public feed unavailable; last snapshot retained"; }).finally(() => { pending = null; });
    await pending;
    return snapshot();
  };
  const close = () => { closed = true; revision++; controller?.abort(); clearTimeout(idleTimer); clearTimeout(reconnectTimer); reconnectTimer = null; stopSocket(); return pending ?? Promise.resolve(); };
  return { read, snapshot, close };
}
