// Produce a separate direction-verified replay; never modify the source recording.
const DAY = 86_400_000;
const identity = (time, id) => `${time}:${String(id)}`;

export function classifyArchiveRecording({events, shards, revision}) {
  if (!Array.isArray(events) || !Array.isArray(shards) || !/^[0-9a-f]{40}$/.test(revision)) throw Error('Events, daily shards and a pinned revision are required');
  const start = events.find(e => e.type === 'start' && e.source === '0xArchive');
  const market = start?.market;
  if (!market || !/^#[0-9]+$/.test(market.coin) || !Number.isFinite(start.requestedStart) || !Number.isFinite(market.expiry) || start.requestedStart >= market.expiry || events.some(e => e.market?.id !== market.id || e.market?.coin !== market.coin)) throw Error('Recording must contain one archive market and an ordered requested window');
  const firstDay = Math.floor(start.requestedStart / DAY) * DAY;
  const lastDay = Math.floor((market.expiry - 1) / DAY) * DAY;
  const days = new Map();
  for (const shard of shards) {
    if (!Number.isFinite(shard.day) || shard.day % DAY !== 0 || !/^[0-9a-f]{64}$/.test(shard.sha256) || !Array.isArray(shard.fills) || days.has(shard.day)) throw Error('Invalid or duplicate shard metadata');
    days.set(shard.day, shard);
  }
  for (let day = firstDay; day <= lastDay; day += DAY) if (!days.has(day)) throw Error(`Missing UTC shard ${new Date(day).toISOString().slice(0,10)}`);
  const source = new Map();
  for (const shard of days.values()) for (const row of shard.fills) {
    if (row.coin !== market.coin || row.crossed !== true || !(row.timestamp instanceof Date) || !Number.isFinite(row.timestamp.getTime()) || row.tid == null) continue;
    const time = row.timestamp.getTime();
    if (time < shard.day || time >= shard.day + DAY) throw Error('Source timestamp falls outside its declared UTC shard');
    if (time < start.requestedStart || time >= market.expiry) continue;
    const k = identity(time, row.tid);
    if (!source.has(k)) source.set(k, []);
    source.get(k).push(row);
  }
  const output = [], seen = new Set(), counts = {retained_trades:0, excluded_splits:0, excluded_merges:0};
  for (const event of events) {
    if (event.type !== 'trade') { output.push(event === start ? {...event, archiveTradeClassification:'direction-v1', warnings:[...(event.warnings ?? []), 'Trade directions cross-checked against Ironflow; source completeness and simulated fills remain unverified']}:event); continue; }
    const t = event.trade, time = t?.time;
    if (!Number.isFinite(time) || time < start.requestedStart || time >= market.expiry || t.id == null) throw Error('Recording has a trade outside its requested window or without identity');
    const k = identity(time, t.id), candidates = source.get(k) ?? [];
    if (seen.has(k)) throw Error(`Duplicate recorded trade identity ${k}`);
    seen.add(k);
    const signatures = new Set(candidates.map(r => JSON.stringify([r.dir,r.side,r.price,r.size])));
    if (signatures.size !== 1) throw Error(`Missing or ambiguous direction evidence for ${k}`);
    const row = candidates[0], expectedSide = row.side === 'buy' ? 'B' : row.side === 'sell' ? 'A' : null;
    if (t.side !== expectedSide || t.price !== row.price || t.size !== row.size) throw Error(`Source trade fields disagree for ${k}`);
    if ((row.dir === 'Buy' && t.side === 'B') || (row.dir === 'Sell' && t.side === 'A')) { output.push(event); counts.retained_trades++; }
    else if (row.dir === 'Split Outcome') counts.excluded_splits++;
    else if (row.dir === 'Merge Outcome') counts.excluded_merges++;
    else throw Error(`Unsupported event direction ${String(row.dir)} for ${k}`);
  }
  const sourceTradesMissingFromRecording = [...source.entries()].filter(([k,rows]) => !seen.has(k) && rows.some(row => row.dir === 'Buy' || row.dir === 'Sell')).length;
  return {events:output, provenance:{revision,coin:market.coin,start:start.requestedStart,end:market.expiry,shards:[...days.values()].map(({day,sha256})=>({day,sha256})).sort((a,b)=>a.day-b.day),...counts,source_trade_identities_missing_from_recording:sourceTradesMissingFromRecording}};
}
