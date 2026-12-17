// US spot bitcoin ETF daily net flows (2026-11-18) from The Commoner Bitcoin ETF Tracker by TFTC
// (tftc.io/bitcoin-etf-flows), a keyless JSON file that declares CC BY 4.0. Measured on 2026-11-18: one row a session
// from 2024-01-11, the total and a per-fund split in USD. The file says its figures come from SoSoValue and from
// issuer disclosures as tabulated by Farside Investors, that known incomplete sessions are withheld, and that the
// latest session can still change. Attribution is required wherever the figures are shown.
import { createHash } from 'node:crypto';

const FILE = 'https://www.tftc.io/bitcoin-etf-flows/data.json';
export const TFTC_ATTRIBUTION = 'The Commoner Bitcoin ETF Tracker by TFTC, tftc.io/bitcoin-etf-flows (CC BY 4.0)';

/** Rows of total net flow in USD, oldest first; a session with no total is skipped. */
export function parseEtfFlows(body) {
  const days = Array.isArray(body?.days) ? body.days : null;
  if (!days) throw new Error('the ETF flow file has no days list');
  return days.filter(d => /^\d{4}-\d{2}-\d{2}$/.test(d?.date ?? '') && Number.isFinite(d.netFlowUsd)).map(d => ({ time: Date.parse(`${d.date}T00:00:00Z`) / 1000, close: d.netFlowUsd, funds: d.perEtfUsd && typeof d.perEtfUsd === 'object' ? Object.keys(d.perEtfUsd).length : 0 })).sort((a, b) => a.time - b.time);
}

export function createTftcEtfFlows({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function flows({ days = 365 } = {}) {
    const response = await fetchImpl(FILE, { headers: { accept: 'application/json', 'user-agent': 'Mozilla/5.0 research-desk' }, signal: AbortSignal.timeout(20000) });
    if (!response.ok) throw new Error(`TFTC ETF flows returned HTTP ${response.status}`);
    const text = await response.text(), body = JSON.parse(text), from = Math.floor(now() / 1000) - Math.min(Math.max(days, 1), 36500) * 86400;
    return { kind: 'price_series', source: TFTC_ATTRIBUTION, venue: 'tftc', symbol: 'BTC_ETF_NET_FLOW', name: 'US spot bitcoin ETF net flow', interval: '1d', unit: 'USD per day', observed_at: Math.floor(now() / 1000), updated_through: typeof body.updatedThrough === 'string' ? body.updatedThrough : null,
      payload_sha256: createHash('sha256').update(text).digest('hex'), rows: parseEtfFlows(body).filter(r => r.time >= from).map(({ time, close }) => ({ time, close })),
      note: `Daily total net flow across the US spot bitcoin ETFs in USD. ${TFTC_ATTRIBUTION}. The latest session can still change; a flow is known the business day after its session.` };
  }
  return { flows };
}
