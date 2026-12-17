// The Greeks.live RFQ board for the research chat (2026-11-09): open block RFQ inquiries visible to the owner's
// Greeks.live account, read through sources/greeks-live-rfq (slash-led methods /public/login and /private/inquiries
// on rfq.greeks.live). It needs GREEKS_LIVE_API_KEY and GREEKS_LIVE_API_SECRET; without them the tool stays listed,
// so the registry is stable, and a call says how to add them. Filled blocks print on Deribit (options_block_trades).
const CURRENCY = { type: 'string', enum: ['BTC', 'ETH'], description: 'BTC or ETH (default BTC)' };
const iso = ms => (Number.isFinite(ms) ? new Date(ms).toISOString() : null);

export function greeksLiveTools(greeksLive, { now = () => Date.now() } = {}) {
  const rfq = async ({ currency = 'BTC', limit = 20 } = {}) => {
    if (!greeksLive?.configured) throw new Error('The Greeks.live RFQ board needs the owner\'s Greeks.live API key: set GREEKS_LIVE_API_KEY and GREEKS_LIVE_API_SECRET in the workspace environment and restart it. Deribit block trades (options_block_trades) need no key.');
    const c = String(currency || 'BTC').toUpperCase(), rows = await greeksLive.inquiries({ currency: c }), n = Math.min(Math.max(Math.floor(limit) || 20, 1), 50);
    return { kind: 'greeks_live_rfq', source: 'Greeks.live block RFQ (the owner\'s account)', currency: c, observed_at: Math.floor(now() / 1000), count: rows.length,
      inquiries: rows.slice(0, n).map(r => ({ ...r, created: iso(r.created), expires: iso(r.expires) })),
      note: 'Open RFQ inquiries visible to the owner\'s Greeks.live account: what is being asked, not what traded (filled blocks print on Deribit; see options_block_trades). Read-only: nothing is created, quoted or cancelled.' };
  };
  return [
    { name: 'greeks_live_rfq', description: `Open BTC or ETH block RFQ inquiries on Greeks.live visible to the owner's account: direction, quantity, legs, status and expiry time of each request for quote.${greeksLive?.configured ? '' : ' Not set up in this workspace: it needs GREEKS_LIVE_API_KEY and GREEKS_LIVE_API_SECRET, so a call says how to add them.'}`,
      inputSchema: { type: 'object', additionalProperties: false, properties: { currency: CURRENCY, limit: { type: 'integer', minimum: 1, maximum: 50 } } }, annotations: { readOnlyHint: true, openWorldHint: true }, handler: rfq },
  ];
}
