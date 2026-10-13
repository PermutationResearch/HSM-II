// Connect page logic. All text from the server or Robinhood is set with textContent, never as HTML.
const token = (() => {
  const fromUrl = new URLSearchParams(location.search).get('t');
  if (fromUrl) {
    try { sessionStorage.setItem('desk-token', fromUrl); } catch { /* private mode: keep it in memory */ }
    history.replaceState(null, '', '/');
    return fromUrl;
  }
  try { return sessionStorage.getItem('desk-token'); } catch { return null; }
})();

const $ = id => document.getElementById(id);
const el = (tag, props = {}, ...children) => {
  const node = Object.assign(document.createElement(tag), props);
  for (const c of children) node.append(c instanceof Node ? c : document.createTextNode(String(c)));
  return node;
};
const when = t => (t ? new Date(t * 1000).toLocaleString() : '–');
const ago = t => {
  if (!t) return 'never';
  const s = Math.round(Date.now() / 1000 - t);
  return s < 90 ? `${s} s ago` : s < 5400 ? `${Math.round(s / 60)} min ago` : when(t);
};

async function api(path, body) {
  const res = await fetch(path, {
    method: body === undefined ? 'GET' : 'POST',
    headers: { 'x-desk-token': token ?? '', ...(body === undefined ? {} : { 'content-type': 'application/json' }) },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const data = await res.json().catch(() => ({ error: `HTTP ${res.status}` }));
  if (!res.ok) throw new Error(data.error ?? `HTTP ${res.status}`);
  return data;
}

function notify(text, kind = 'ok') {
  const n = $('notice');
  n.textContent = text;
  n.className = `notice ${kind}`;
  n.hidden = !text;
}
async function act(fn, done) {
  try { const r = await fn(); if (done) notify(typeof done === 'function' ? done(r) : done); await refresh(); return r; }
  catch (failure) { notify(failure.message, 'error'); return null; }
}

let state = null;

function renderRobinhood() {
  const rh = state.robinhood;
  $('rh-consent').hidden = state.signed_in;
  $('rh-status').hidden = !state.signed_in;
  $('rh-actions').hidden = !state.signed_in;
  if (!state.signed_in) return;
  $('rh-connection').textContent = rh?.verified_at ? `Connected, checked ${ago(rh.verified_at)}` : 'Signed in, not checked yet';
  const a = rh?.approvals;
  const approvals = $('rh-approvals');
  approvals.textContent = !a ? 'Not checked yet' : a.on ? `ON · checked ${ago(a.checked_at)}` : a.readable ? `OFF · checked ${ago(a.checked_at)}` : `Could not read the setting (treated as off) · ${ago(a.checked_at)}`;
  approvals.className = a?.on ? 'good' : 'bad';
  $('approvals-how').open = !a?.on && state.level >= 2;
  $('rh-tools').textContent = rh?.tool_count ? `${rh.tool_count} offered${rh.missing?.length ? `; missing ${rh.missing.join(', ')}` : ''}` : '–';
}

function renderLadder() {
  const ladder = $('ladder');
  ladder.replaceChildren();
  for (const l of state.levels) {
    const current = l.level === state.level;
    const tools = state.level_tools[l.level];
    const li = el('li', { className: `rung${current ? ' current' : ''}${l.level < state.level ? ' below' : ''}` },
      el('div', { className: 'rung-head' }, el('span', { className: 'num' }, l.level), el('strong', {}, l.name), current ? el('span', { className: 'pill' }, 'Current') : ''),
      el('p', {}, l.summary),
      el('p', { className: 'small' }, tools.length ? `Desk may call: ${tools.join(', ')}` : 'No Robinhood access.'));
    if (l.level === 3) li.append(el('p', { className: 'small' }, 'Needs Robinhood trade approvals ON, checked in the last 10 minutes. The desk checks again right before every order.'));
    if (!current) {
      const b = el('button', { className: l.level > state.level ? 'primary small-btn' : 'small-btn' }, l.level > state.level ? `Go to level ${l.level}` : `Lower to level ${l.level}`);
      b.addEventListener('click', () => act(() => api('/api/level', { level: l.level }), `You are at level ${l.level}: ${l.name}.`));
      li.append(b);
    }
    ladder.append(li);
  }
  const current = state.levels[state.level];
  $('level-badge').textContent = `Level ${current.level} · ${current.name}`;
}

function renderCalls() {
  const box = $('calls');
  box.replaceChildren();
  if (state.level < 2) { box.append(el('p', { className: 'muted' }, 'Reach level 2 to preview orders, or level 3 to stage them.')); return; }
  if (!state.calls.length) { box.append(el('p', { className: 'muted' }, 'No accepted, open calls. Accept one with ./desk decide.')); return; }
  for (const c of state.calls) {
    const qty = el('input', { type: 'number', min: '0', step: 'any', required: true, placeholder: 'shares' });
    const limit = el('input', { type: 'number', min: '0', step: '0.01', required: true, value: c.entry_price ?? '' });
    const out = el('div', { className: 'preview' });
    const form = el('form', { className: 'call' },
      el('div', { className: 'call-head' }, el('strong', {}, `#${c.id} ${c.side.toUpperCase()} ${c.symbol}`), el('span', { className: 'muted' }, c.thesis || '')),
      el('div', { className: 'row' }, el('label', {}, 'Shares ', qty), el('label', {}, 'Limit price ', limit), el('button', { type: 'submit' }, 'Preview with Robinhood')),
      out);
    form.addEventListener('submit', async e => {
      e.preventDefault();
      out.replaceChildren(el('p', { className: 'muted' }, 'Asking Robinhood to check this order…'));
      const p = await act(() => api('/api/stage/preview', { call_id: c.id, quantity: Number(qty.value), limit_price: Number(limit.value) }));
      if (p) showPreview(out, p);
      else out.replaceChildren();
    });
    box.append(form);
  }
}

function showPreview(out, p) {
  const o = p.order;
  const review = el('details', {}, el('summary', {}, 'Robinhood’s review'), el('pre', {}, JSON.stringify(p.robinhood_review, null, 2)));
  const summary = el('p', { className: 'order' }, `${o.side.toUpperCase()} ${o.quantity} ${o.symbol} · limit $${o.limit_price} · day order · about $${o.notional_usd}`);
  out.replaceChildren(summary, review);
  if (!p.can_stage) { out.append(el('p', { className: 'muted' }, p.stage_blocker ?? 'This order cannot be staged.')); return; }
  let left = p.expires_in_s;
  const button = el('button', { className: 'primary' }, `Stage in Robinhood for my approval (${left} s)`);
  const timer = setInterval(() => {
    left -= 1;
    button.textContent = `Stage in Robinhood for my approval (${left} s)`;
    if (left <= 0) { clearInterval(timer); button.disabled = true; button.textContent = 'Preview expired, preview again'; }
  }, 1000);
  button.addEventListener('click', async () => {
    clearInterval(timer);
    button.disabled = true;
    const r = await act(() => api('/api/stage/confirm', { preview_id: p.preview_id }));
    if (!r) return;
    if (r.status === 'pending_approval') { out.append(el('p', { className: 'good' }, `Sent as a proposal. ${r.next}`)); notify('Order waiting for you in the Robinhood app.'); }
    else { out.append(el('p', { className: 'bad' }, r.alert)); }
  });
  out.append(el('p', { className: 'small' }, 'The desk will check that trade approvals are still ON right before sending. If not, nothing is sent.'), button);
}

function renderWallet() {
  const box = $('wallet-status');
  box.replaceChildren();
  const w = state.wallet;
  if (!w) return;
  box.append(el('p', {}, `Watching ${w.address} · ${w.level === 'W1' ? `proven yours ${ago(w.verified_at)}` : 'not proven yours'}`));
  if (w.level !== 'W1') {
    const get = el('button', {}, 'Prove it’s mine');
    get.addEventListener('click', () => act(() => api('/api/wallet/challenge', {}), 'Sign the message below in your wallet.'));
    box.append(get);
  }
  if (w.pending_message) {
    const sig = el('input', { placeholder: '0x… signature', spellcheck: false, autocomplete: 'off' });
    const verify = el('button', { className: 'primary' }, 'Check signature');
    verify.addEventListener('click', () => act(() => api('/api/wallet/verify', { signature: sig.value.trim() }), 'Wallet proven yours.'));
    const browser = el('button', {}, 'Sign with my browser wallet');
    browser.disabled = !window.ethereum;
    browser.title = window.ethereum ? '' : 'No browser wallet found; sign the message in your wallet app and paste the signature.';
    browser.addEventListener('click', async () => {
      try {
        const [account] = await window.ethereum.request({ method: 'eth_requestAccounts' });
        sig.value = await window.ethereum.request({ method: 'personal_sign', params: [w.pending_message, account] });
      } catch (failure) { notify(failure.message ?? 'The wallet did not sign.', 'error'); }
    });
    box.append(el('p', { className: 'small' }, 'This message only proves the address is yours. It cannot move funds.'), el('pre', { className: 'message' }, w.pending_message),
      el('div', { className: 'row' }, browser, sig, verify));
  }
  const forget = el('button', { className: 'quiet danger' }, 'Forget this wallet');
  forget.addEventListener('click', () => act(() => api('/api/wallet/forget', {}), 'Wallet forgotten.'));
  box.append(forget);
}

function renderReceipts() {
  const body = $('receipts');
  body.replaceChildren(...(state.receipts.length ? state.receipts.map(r => el('tr', {}, el('td', {}, when(r.at)), el('td', {}, r.tool), el('td', {}, r.purpose),
    el('td', { className: r.ok ? 'good' : 'bad' }, r.ok ? 'ok' : r.error ?? 'failed'))) : [el('tr', {}, el('td', { colSpan: 4, className: 'muted' }, 'Nothing yet.'))]));
}

async function refresh() {
  state = await api('/api/state');
  renderRobinhood(); renderLadder(); renderCalls(); renderWallet(); renderReceipts();
  $('max-order').value = state.limits.max_order_usd;
  $('max-day').value = state.limits.max_daily_staged_usd;
  const breach = state.breaches.at(-1);
  $('breach').hidden = !breach;
  if (breach) $('breach').textContent = `Policy alert ${when(breach.at)}: ${breach.note} (call #${breach.call_id}). Check your Robinhood MCP account orders now.`;
}

$('rh-connect').addEventListener('click', async () => {
  const win = window.open('about:blank', '_blank');
  const r = await act(() => api('/api/robinhood/start', {}));
  if (r?.url && win) { win.location = r.url; notify('Finish signing in in the new tab, then come back here.'); }
  else if (r?.url) location.assign(r.url);
  else win?.close();
});
$('rh-verify').addEventListener('click', () => act(() => api('/api/robinhood/verify', {}), r => `Connection checked: ${r.tools} tools, ${typeof r.positions === 'number' ? `${r.positions} positions read` : r.positions}.`));
$('rh-approvals-check').addEventListener('click', () => act(() => api('/api/robinhood/approvals', {}), r => (r.approvals_on ? 'Trade approvals are ON.' : 'Trade approvals are OFF (or unreadable). Orders stay blocked.')));
$('rh-disconnect').addEventListener('click', () => {
  if (!confirm('Disconnect Robinhood from Market Desk? Your level goes to 0.')) return;
  act(() => api('/api/robinhood/disconnect', {}), r => `Disconnected. ${r.also}`);
});
$('limits').addEventListener('submit', e => {
  e.preventDefault();
  act(() => api('/api/limits', { max_order_usd: Number($('max-order').value), max_daily_staged_usd: Number($('max-day').value) }), 'Limits saved.');
});
$('wallet-form').addEventListener('submit', e => {
  e.preventDefault();
  act(() => api('/api/wallet/watch', { address: $('wallet-address').value.trim() }), 'Wallet added (watch only).');
});
window.addEventListener('focus', () => { refresh().catch(() => {}); });

if (!token) notify('Open this page from the link that ./desk ui printed.', 'error');
else refresh().catch(failure => notify(failure.message, 'error'));
