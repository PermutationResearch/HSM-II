(() => {
  const storageKey = 'rh98-tape-filters-v1';
  const fields = { minUsd: document.getElementById('tape-min'), maxUsd: document.getElementById('tape-max'), minMcap: document.getElementById('tape-mcap') };
  const defaults = { side: 'all', clean: false, minUsd: null, maxUsd: null, minMcap: null };
  let values = { ...defaults };
  const parse = (text) => {
    const cleaned = text.trim().toLowerCase().replace(/[$,\s]/g, '');
    if (!cleaned) return null;
    const match = cleaned.match(/^(\d+(?:\.\d+)?)([kmb])?$/);
    const number = match ? Number(match[1]) * ({ k: 1e3, m: 1e6, b: 1e9 }[match[2]] || 1) : NaN;
    return Number.isFinite(number) ? number : NaN;
  };
  try {
    const saved = JSON.parse(localStorage.getItem(storageKey));
    if (saved && ['all', 'buy', 'sell'].includes(saved.side) && typeof saved.clean === 'boolean'
      && Object.keys(fields).every((key) => saved[key] === null || typeof saved[key] === 'number' && Number.isFinite(saved[key]) && saved[key] >= 0)) values = saved;
  } catch {}
  const draw = () => {
    document.getElementById('tape-side').value = values.side;
    document.getElementById('tape-clean').checked = values.clean;
    for (const [key, field] of Object.entries(fields)) field.value = values[key] ?? '';
  };
  const publish = () => {
    try { localStorage.setItem(storageKey, JSON.stringify(values)); } catch {}
    window.dispatchEvent(new CustomEvent('tape-filters-change', { detail: { ...values } }));
  };
  const read = () => {
    const next = { side: document.getElementById('tape-side').value, clean: document.getElementById('tape-clean').checked };
    for (const [key, field] of Object.entries(fields)) next[key] = parse(field.value);
    const error = Object.keys(fields).some((key) => Number.isNaN(next[key])) ? 'Use an amount such as 50, 1k or 2.5m.'
      : next.minUsd !== null && next.maxUsd !== null && next.minUsd > next.maxUsd ? 'Minimum size must not exceed maximum size.' : '';
    const note = document.getElementById('tape-filter-error'); if (note.textContent !== error) note.textContent = error; note.hidden = !error;
    if (error) return;
    values = next; publish();
  };
  for (const field of Object.values(fields)) field.addEventListener('input', read);
  for (const id of ['tape-side', 'tape-clean']) document.getElementById(id).addEventListener('change', read);
  draw();
  window.tapeControls = {
    values: () => ({ ...values }),
    publish,
    setMin: (amount) => { values.minUsd = amount || null; draw(); publish(); },
    toggleClean: () => { values.clean = !values.clean; draw(); publish(); },
    passes: (fill) => (values.side === 'all' || fill.side === values.side)
      && (!values.clean || !window.tapePresentation.hasWarning(fill))
      && (values.minUsd === null || (fill.usd ?? 0) >= values.minUsd)
      && (values.maxUsd === null || (fill.usd ?? 0) <= values.maxUsd)
      && (values.minMcap === null || typeof fill.mcap === 'number' && Number.isFinite(fill.mcap) && fill.mcap >= values.minMcap),
  };
})();
