(() => {
  const key = 'rh98-tape-source-v1';
  const select = document.getElementById('tape-source');
  const note = document.getElementById('tape-source-note');
  let choice = 'local', available = false, report = null, error = null, pending = false, snapshot = false;
  const retiredInstances = new Set();
  const secondsAgo = (value) => value == null || !Number.isFinite(value) ? 'unknown' : `${Math.max(0, Math.round(value))}s`;
  const announce = (kind = 'selection') => window.dispatchEvent(new CustomEvent('tape-source-change', { detail: { kind } }));
  const draw = () => {
    select.value = choice;
    if (choice === 'local') { note.textContent = snapshot ? 'Captured snapshot · local demo data' : 'Local chain observations · all observed addresses, including routers · see Data coverage'; return; }
    if (!report) { note.textContent = error ? `rhtrenches.com unavailable · ${error}` : 'Loading tracked trader tape from rhtrenches.com…'; return; }
    const age = report.fetched_at ? Date.now() / 1000 - report.fetched_at : report.age_seconds;
    const tradeTimes = report.tape.map((row) => row.ts).filter(Number.isFinite);
    const tradeAge = tradeTimes.length ? Date.now() / 1000 - Math.max(...tradeTimes) : null;
    const source = document.createElement('a'); source.href = 'https://rhtrenches.com'; source.target = '_blank'; source.rel = 'noopener noreferrer'; source.textContent = 'rhtrenches.com';
    note.replaceChildren(source, document.createTextNode(` · ${report.provider_status?.wallets ?? '—'} tracked wallets · ${report.transport === 'websocket' ? 'streaming' : 'polling'} · fetched ${secondsAgo(age)} ago · newest trade ${secondsAgo(tradeAge)} ago${report.stale ? ' · stale source data' : ''}${error || report.error ? ` · ${error || report.error}` : ''}${report.token_signals_stale ? ' · token signals stale' : ''}${report.labels_stale ? ' · labels stale' : ''}${report.labels_error ? ` · ${report.labels_error}` : ''} · labels and market data supplied by this service`));
  };
  const accept = (next) => {
    if (!next || !Array.isArray(next.tape) || next.source?.id !== 'rhtrenches-public') return false;
    if (next.instance_id && retiredInstances.has(next.instance_id)) return false;
    if (report?.instance_id === next.instance_id && Number.isFinite(report?.revision) && Number.isFinite(next.revision) && next.revision < report.revision) return false;
    if (report?.instance_id && next.instance_id && report.instance_id !== next.instance_id) {
      retiredInstances.add(report.instance_id);
      if (retiredInstances.size > 8) retiredInstances.delete(retiredInstances.values().next().value);
    }
    report = { ...next, tape: next.tape.slice(0, 500).filter((row) => row && row.origin === 'rhtrenches-public').map((row) => ({ ...row,
      flags: [...new Set([...(Array.isArray(row.flags) ? row.flags : []), ...(Array.isArray(row.provider_labels) ? row.provider_labels : [])].filter((flag) => typeof flag === 'string').map((flag) => flag.slice(0, 256)))].slice(0, 64),
    })) };
    error = next.error || null;
    if (choice === 'reference') { draw(); announce('update'); }
    return true;
  };
  const refresh = async () => {
    if (!available || choice !== 'reference' || pending) return;
    pending = true;
    try {
      const response = await fetch('/api/reference-tape', { cache: 'no-store', signal: AbortSignal.timeout(12000) });
      const next = await response.json();
      if (!response.ok || !Array.isArray(next.tape)) throw new Error(next.error || `Source request failed (${response.status})`);
      if (!accept(next) && !report) throw new Error('Reference response has an unsupported source');
    } catch (failure) { error = failure.name === 'AbortError' || failure.name === 'TimeoutError' ? 'Reference request timed out' : failure.message; if (choice === 'reference') { draw(); announce('update'); } }
    finally { pending = false; }
  };
  select.addEventListener('change', () => {
    choice = select.value === 'reference' && available ? 'reference' : 'local';
    try { localStorage.setItem(key, choice); } catch {}
    draw(); announce(); refresh();
  });
  window.tapeSource = {
    init: (status) => {
      available = status.reference_tape_available === true;
      snapshot = status.datasets?.tape === 'snapshot';
      document.getElementById('tape-source-control').hidden = !available;
      let saved; try { saved = localStorage.getItem(key); } catch {}
      choice = available && saved !== 'local' ? 'reference' : 'local';
      draw(); refresh();
    },
    isReference: () => choice === 'reference',
    rows: () => report?.tape || [],
    tokens: () => (Array.isArray(report?.tokens) ? report.tokens : []).filter(row => row?.origin === 'rhtrenches-public'),
    tokenStatus: () => ({
      fetched_at: report?.token_signals_fetched_at ?? null,
      stale: Boolean(error || report?.token_signals_stale) || !Number.isFinite(report?.token_signals_fetched_at)
        || Date.now() / 1000 - report.token_signals_fetched_at > 60,
      error: report?.token_signals_error || error,
    }),
    tokenSignals: () => (Array.isArray(report?.token_signals) ? report.token_signals : []).map(entry => ({ ...entry,
      signal_stale: Boolean(error || report.token_signals_stale) || !Number.isFinite(report.token_signals_fetched_at)
        || Date.now() / 1000 - report.token_signals_fetched_at > 60,
    })),
    accept,
    refresh,
  };
  setInterval(() => { if (choice === 'reference' && !document.hidden) { draw(); refresh(); } }, 10000);
  document.addEventListener('visibilitychange', () => { if (!document.hidden && choice === 'reference') { draw(); refresh(); } });
})();
