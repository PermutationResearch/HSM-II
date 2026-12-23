// Venue coverage (owner, 2026-11-12): a question that names several venues is answered only when each named venue was
// read. A report holding Hyperliquid's series alone, asked whether the Hyperliquid premium and the Bybit lag persist, is
// not a finished answer with a caveat; it is `incomplete`, and the turn ends with a typed remainder, a resume receipt,
// rather than a paragraph about what was left unchecked. Success is defined before the answer, so the answer cannot
// weaken it. A venue counts as read only from the result's own venue (venue, exchange, the tool's name or its source),
// never from rows inside it: Hyperliquid's predicted Binance rate is not a read of Binance. Pure: no I/O.
export const VENUES = Object.freeze(['hyperliquid', 'binance', 'bybit', 'okx', 'deribit', 'thalex', 'coinbase', 'kraken', 'backpack', 'kalshi', 'polymarket']);
const VENUE_ARGS = ['venue', 'exchange'];
const word = v => new RegExp(`(^|[^a-z])${v}([^a-z]|$)`, 'i');

/** The venues a question names, in the order it names them. */
export function venuesIn(text) {
  const s = String(text ?? '');
  return VENUES.map(v => [v, s.search(word(v))]).filter(([, at]) => at >= 0).sort((a, b) => a[1] - b[1]).map(([v]) => v);
}

/** The venue one result was read from, or null: its venue or exchange, the call's venue argument, the tool's name, its source. */
export function venueOf(tool, args, payload) {
  for (const value of [payload?.venue, payload?.exchange, ...VENUE_ARGS.map(k => args?.[k])]) if (typeof value === 'string' && VENUES.includes(value.toLowerCase())) return value.toLowerCase();
  for (const text of [tool, payload?.source]) { const hit = VENUES.find(v => word(v).test(String(text ?? '').replaceAll('_', ' '))); if (hit) return hit; }
  return null;
}

const asOf = payload => payload?.result_meta?.as_of ?? (Number.isFinite(payload?.observed_at) ? new Date(payload.observed_at * 1000).toISOString() : null);

/**
 * The remainder of a turn whose question names two or more venues and read fewer: what is held (evidence id, venue,
 * as of) and, for each missing venue, the call that would read it (the held call with its venue argument swapped, at
 * the held time, when its schema accepts that venue), or null when every named venue was read.
 * reads: [{ tool, args, payload, evidence_id }]; schemas: { toolName: inputSchema }.
 */
export function turnRemainder({ question, reads = [], reason = 'not_read', schemas = {}, evidence = null }) {
  const asked = venuesIn(question);
  if (asked.length < 2) return null;
  const nested = [];
  for (const read of reads) if (read.tool === 'run_code' && read.payload?.kind === 'code_run') {
    for (const receipt of read.payload.receipts || []) {
      if (!receipt.ok || !receipt.evidence_id || !evidence) continue;
      try {
        const stored = evidence.get(receipt.evidence_id);
        if (stored.tool === receipt.tool && JSON.stringify(stored.args) === JSON.stringify(receipt.args)) nested.push({tool:stored.tool,args:stored.args,payload:stored.payload,evidence_id:stored.id});
      } catch { /* Unavailable receipts cannot establish a native venue read. */ }
    }
  }
  const held = [...reads,...nested].filter(r => !r?.payload?.error).map(r => ({ ...r, venue: venueOf(r.tool, r.args, r.payload) })).filter(r => r.venue && asked.includes(r.venue));
  const missing = asked.filter(v => !held.some(h => h.venue === v));
  if (!missing.length) return null;
  const template = held.find(h => VENUE_ARGS.some(k => typeof h.args?.[k] === 'string'));
  return {
    status: 'incomplete',
    question: String(question).slice(0, 300),
    held: held.map(h => ({ evidence_id: h.evidence_id ?? null, venue: h.venue, tool: h.tool, as_of: asOf(h.payload) })),
    missing: missing.map(venue => {
      if (!template) return { venue, tool: null, args: {}, as_of: null };
      const key = VENUE_ARGS.find(k => typeof template.args[k] === 'string'), allowed = schemas[template.tool]?.properties?.[key]?.enum;
      // Only a call the tool accepts is a resume handle (2026-11-12: get_funding reads Hyperliquid and Backpack only).
      if (Array.isArray(allowed) && !allowed.includes(venue)) return { venue, tool: null, args: {}, as_of: null, note: `no tool in this workspace reads ${venue} for ${template.tool}` };
      return { venue, tool: template.tool, args: { ...template.args, [key]: venue }, as_of: asOf(template.payload) };
    }),
    reason,
  };
}
