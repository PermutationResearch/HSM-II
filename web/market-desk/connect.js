// Connect page. Connections open a permission sheet, in the style of app connectors; orders open a review ticket
// that needs a press-and-hold to send. All server and Robinhood text is set with textContent, never as HTML.
const token = (() => {
  const fromUrl = new URLSearchParams(location.search).get('t');
  if (fromUrl) {
    try { sessionStorage.setItem('desk-token', fromUrl); } catch { /* private mode: memory only */ }
    history.replaceState(null, '', '/');
    return fromUrl;
  }
  try { return sessionStorage.getItem('desk-token'); } catch { return null; }
})();

const $ = id => document.getElementById(id);
const SVG = 'http://www.w3.org/2000/svg';
function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  for (const c of children.flat()) if (c !== null && c !== undefined && c !== false) node.append(c instanceof Node ? c : document.createTextNode(String(c)));
  return node;
}
function icon(name) {
  const paths = {
    chart: 'M4 18l5-6 4 3 7-9',
    wallet: 'M4 7h14a2 2 0 012 2v8a2 2 0 01-2 2H4zM4 7l11-3v3M16 13h2',
    lock: 'M7 11V8a5 5 0 0110 0v3M6 11h12v9H6z',
    check: 'M5 12l5 5 9-10',
    close: 'M6 6l12 12M18 6L6 18',
    chevron: 'M9 6l6 6-6 6',
    alert: 'M12 4l9 16H3zM12 10v4M12 17v.5',
  };
  const svg = document.createElementNS(SVG, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  svg.classList.add('icon');
  const path = document.createElementNS(SVG, 'path');
  path.setAttribute('d', paths[name]);
  svg.append(path);
  return svg;
}
const money = v => `$${Number(v).toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
const ago = t => {
  if (!t) return 'never';
  const s = Math.round(Date.now() / 1000 - t);
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  return new Date(t * 1000).toLocaleDateString();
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

let toastTimer = null;
function toast(text, kind = 'ok') {
  const t = $('toast');
  t.replaceChildren(icon(kind === 'error' ? 'alert' : 'check'), el('span', {}, text));
  t.className = `toast ${kind}`;
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.hidden = true; }, kind === 'error' ? 9000 : 4500);
}
async function act(fn, done) {
  try {
    const r = await fn();
    if (done) toast(typeof done === 'function' ? done(r) : done);
    await refresh();
    return r;
  } catch (failure) { toast(failure.message, 'error'); await refresh().catch(() => {}); return null; }
}

let state = null;
let activityExpanded = false;
const drafts = new Map(); // call id -> { shares, limit }: what the owner typed survives re-renders
let openSheet = null; // { kind: 'robinhood' | 'wallet' | 'order', ... }

// ---------- connections list ----------

function robinhoodSummary() {
  if (!state.signed_in) return { line: 'Brokerage · not connected', pill: null };
  const level = state.levels[state.level];
  const a = state.robinhood?.approvals;
  return { line: state.level === 0 ? 'Connected · nothing turned on' : level.name, pill: a ? (a.on ? ['Approvals on', 'good'] : ['Approvals off', 'bad']) : null };
}
function walletSummary() {
  const w = state.wallet;
  if (!w) return 'Robinhood Chain · not added';
  return `${w.address.slice(0, 6)}…${w.address.slice(-4)} · ${w.level === 'W1' ? 'proven yours' : 'watch only'}`;
}
function renderConnections() {
  const rh = robinhoodSummary();
  const row = (kind, glyph, title, line, pill, action) => {
    const b = el('button', { className: 'row-btn', type: 'button' },
      el('span', { className: `tile ${kind}` }, icon(glyph)),
      el('span', { className: 'row-text' }, el('strong', {}, title), el('span', { className: 'muted' }, line)),
      pill ? el('span', { className: `pill ${pill[1]}` }, pill[0]) : null,
      el('span', { className: 'row-action' }, action, icon('chevron')));
    b.addEventListener('click', () => openRobinhoodOrWallet(kind));
    return el('li', {}, b);
  };
  $('connections').replaceChildren(
    row('robinhood', 'chart', 'Robinhood', rh.line, rh.pill, state.signed_in ? 'Manage' : 'Connect'),
    row('wallet', 'wallet', 'Wallet', walletSummary(), null, state.wallet ? 'Manage' : 'Add'));
  $('hero').hidden = state.signed_in;
}
function openRobinhoodOrWallet(kind) {
  openSheet = { kind };
  renderSheet();
  if (!$('sheet').open) $('sheet').showModal();
  // State can change outside this page (CLI, a breach during staging); re-read so the sheet never shows a stale level.
  refresh().catch(() => {});
}

// ---------- sheets ----------

function sheetHeader(glyph, kind, title, subtitle) {
  const close = el('button', { className: 'icon-btn', type: 'button', ariaLabel: 'Close' }, icon('close'));
  close.addEventListener('click', () => $('sheet').close());
  return el('header', { className: 'sheet-head' },
    el('span', { className: `tile ${kind}` }, icon(glyph)),
    el('div', {}, el('h2', { id: 'sheet-title' }, title), subtitle ? el('p', { className: 'muted' }, subtitle) : null),
    close);
}
function renderSheet() {
  if (!openSheet) return;
  const body = $('sheet-body');
  if (openSheet.kind === 'robinhood') body.replaceChildren(...robinhoodSheet().filter(Boolean));
  if (openSheet.kind === 'wallet') body.replaceChildren(...walletSheet().filter(Boolean));
}

function robinhoodSheet() {
  if (!state.signed_in) {
    const go = el('button', { className: 'cta block', type: 'button' }, 'Sign in with Robinhood');
    go.addEventListener('click', signIn);
    return [
      sheetHeader('chart', 'robinhood', 'Connect Robinhood', 'Read this first. You can undo it at any time.'),
      el('div', { className: 'group' },
        el('h3', {}, 'Market Desk will be able to see'),
        el('ul', { className: 'plain' }, el('li', {}, 'All your Robinhood accounts, including account numbers'), el('li', {}, 'Your positions and balances'), el('li', {}, 'Your past orders')),
        el('p', { className: 'fine' }, 'Robinhood does not let anyone narrow this. Market Desk narrows what is used: your AI only ever gets a summary of positions, never account numbers.')),
      el('div', { className: 'group' }, el('h3', {}, 'Never allowed'), neverList()),
      el('p', { className: 'fine' }, 'During sign-in, Robinhood asks you to open an MCP account for agents. You need a primary account in good standing, and it counts toward Robinhood’s limit of 10 accounts.'),
      go,
    ];
  }
  const rh = state.robinhood ?? {};
  const a = rh.approvals;
  const recheck = el('button', { className: 'link', type: 'button' }, 'Check again');
  recheck.addEventListener('click', () => act(() => api('/api/robinhood/verify', {}), 'Connection checked.'));
  const checkApprovals = el('button', { className: 'link', type: 'button' }, 'Check approvals');
  checkApprovals.addEventListener('click', () => act(() => api('/api/robinhood/approvals', {}), r => (r.approvals_on ? 'Trade approvals are on.' : 'Trade approvals are off. Staging stays locked.')));

  const perms = [
    { level: 1, title: 'See my portfolio', text: 'Ideas take into account what you already hold.' },
    { level: 2, title: 'Preview orders', text: 'Robinhood checks the exact order. Nothing is placed.' },
    { level: 3, title: 'Stage orders for my approval', text: 'A limit order goes to your Robinhood app as a proposal. You place it there, or not.' },
  ].map(p => {
    const on = state.level >= p.level;
    const sw = el('button', { className: 'switch', type: 'button', role: 'switch', ariaChecked: String(on) }, el('span', { className: 'knob' }));
    sw.setAttribute('aria-label', p.title);
    sw.addEventListener('click', () => {
      const target = on ? p.level - 1 : p.level;
      act(() => api('/api/level', { level: target }), target >= p.level ? `${p.title}: on.` : `${p.title}: off.`);
    });
    const extra = p.level === 3 ? el('div', { className: 'requirement' },
      el('span', { className: `pill ${a?.on ? 'good' : 'bad'}` }, a ? (a.on ? 'Approvals on' : a.readable === false ? 'Approvals unreadable' : 'Approvals off') : 'Approvals not checked'),
      el('span', { className: 'muted' }, a ? `checked ${ago(a.checked_at)}` : ''), checkApprovals,
      el('details', { className: 'how', open: !a?.on && state.level >= 2 },
        el('summary', {}, 'How to turn on trade approvals'),
        el('ol', {}, el('li', {}, 'In the Robinhood app, open your MCP account tab.'), el('li', {}, 'Tap your connected agent.'),
          el('li', {}, 'Under Safety Controls, turn on Trade approvals.'), el('li', {}, 'Come back and tap Check approvals.')),
        el('p', { className: 'fine' }, 'Robinhood turns approvals off by default for outside AI agents. Market Desk will not stage anything while they are off, and it checks again right before every order.'))) : null;
    return el('li', { className: `perm${on ? ' on' : ''}` },
      el('div', { className: 'perm-text' }, el('strong', {}, p.title), el('span', { className: 'muted' }, p.text), extra), sw);
  });

  const maxOrder = el('input', { type: 'number', min: '1', step: '1', value: state.limits.max_order_usd, inputMode: 'decimal' });
  const maxDay = el('input', { type: 'number', min: '1', step: '1', value: state.limits.max_daily_staged_usd, inputMode: 'decimal' });
  const saveLimits = el('button', { type: 'button', className: 'secondary' }, 'Save');
  saveLimits.addEventListener('click', () => act(() => api('/api/limits', { max_order_usd: Number(maxOrder.value), max_daily_staged_usd: Number(maxDay.value) }), 'Limits saved.'));

  const disconnect = el('button', { type: 'button', className: 'danger-link' }, 'Disconnect Robinhood');
  disconnect.addEventListener('click', () => {
    if (disconnect.dataset.armed) { act(() => api('/api/robinhood/disconnect', {}), r => `Disconnected. ${r.also}`); return; }
    disconnect.dataset.armed = '1';
    disconnect.textContent = 'Tap again to disconnect';
    setTimeout(() => { delete disconnect.dataset.armed; disconnect.textContent = 'Disconnect Robinhood'; }, 4000);
  });

  return [
    sheetHeader('chart', 'robinhood', 'Robinhood', null),
    el('p', { className: 'status-line' }, el('span', { className: 'dot good' }), `Connected · checked ${ago(rh.verified_at)}`, recheck),
    rh.missing?.length ? el('p', { className: 'fine bad' }, `Robinhood does not currently offer: ${rh.missing.join(', ')}`) : null,
    el('div', { className: 'group' }, el('h3', {}, 'What Market Desk can do'), el('ul', { className: 'perms' }, perms)),
    el('div', { className: 'group' }, el('h3', {}, 'Never allowed'), neverList()),
    el('div', { className: 'group' }, el('h3', {}, 'Limits for staged orders'),
      el('div', { className: 'limits' }, el('label', {}, 'Per order', el('span', { className: 'input-money' }, '$', maxOrder)),
        el('label', {}, 'Per day', el('span', { className: 'input-money' }, '$', maxDay)), saveLimits)),
    disconnect,
  ];
}
function neverList() {
  return el('ul', { className: 'locked' }, ['Move money or change account settings', 'Trade while Robinhood approvals are off', 'Options, crypto or advanced orders', 'Trade outside your MCP account']
    .map(t => el('li', {}, icon('lock'), t)));
}

function walletSheet() {
  const w = state.wallet;
  const parts = [sheetHeader('wallet', 'wallet', 'Wallet', 'Robinhood Chain'),
    el('p', { className: 'warn' }, icon('lock'), el('span', {}, el('strong', {}, 'Market Desk will never ask for your seed phrase or private key. '), 'Anyone who asks is trying to steal from you.'))];
  if (!w) {
    const input = el('input', { placeholder: '0x…', autocomplete: 'off', spellcheck: false, className: 'mono' });
    const add = el('button', { type: 'button', className: 'cta block' }, 'Watch this wallet');
    add.addEventListener('click', () => act(() => api('/api/wallet/watch', { address: input.value.trim() }), 'Wallet added. It is watch-only.'));
    parts.push(el('label', { className: 'stack' }, 'Public address', input), el('p', { className: 'fine' }, 'Watching reads public balances only. Nothing to sign.'), add);
    return parts;
  }
  parts.push(el('div', { className: 'group' },
    el('p', { className: 'mono addr' }, w.address),
    el('p', { className: 'status-line' }, el('span', { className: `dot ${w.level === 'W1' ? 'good' : ''}` }), w.level === 'W1' ? `Proven yours · ${ago(w.verified_at)}` : 'Watch only')));
  if (w.level !== 'W1') {
    if (!w.pending_message) {
      const prove = el('button', { type: 'button', className: 'secondary block' }, 'Prove it’s mine');
      prove.addEventListener('click', () => act(() => api('/api/wallet/challenge', {})));
      parts.push(el('p', { className: 'fine' }, 'Sign a short message in your wallet. It proves the address is yours and cannot move funds.'), prove);
    } else {
      const sig = el('input', { placeholder: '0x… signature', autocomplete: 'off', spellcheck: false, className: 'mono' });
      const browserSign = el('button', { type: 'button', className: 'cta block' }, 'Sign with my browser wallet');
      browserSign.disabled = !window.ethereum;
      browserSign.addEventListener('click', async () => {
        try {
          const [account] = await window.ethereum.request({ method: 'eth_requestAccounts' });
          sig.value = await window.ethereum.request({ method: 'personal_sign', params: [w.pending_message, account] });
          await act(() => api('/api/wallet/verify', { signature: sig.value.trim() }), 'Wallet proven yours.');
        } catch (failure) { toast(failure.message ?? 'The wallet did not sign.', 'error'); }
      });
      const check = el('button', { type: 'button', className: 'secondary' }, 'Check');
      check.addEventListener('click', () => act(() => api('/api/wallet/verify', { signature: sig.value.trim() }), 'Wallet proven yours.'));
      parts.push(el('div', { className: 'group' }, el('h3', {}, 'Message to sign'), el('pre', { className: 'message' }, w.pending_message),
        browserSign, el('p', { className: 'fine' }, window.ethereum ? 'Or sign it in any wallet app and paste the signature.' : 'No browser wallet found. Sign it in your wallet app and paste the signature.'),
        el('div', { className: 'inline' }, sig, check)));
    }
  }
  const forget = el('button', { type: 'button', className: 'danger-link' }, 'Forget this wallet');
  forget.addEventListener('click', () => act(() => api('/api/wallet/forget', {}), 'Wallet forgotten.'));
  parts.push(forget);
  return parts;
}

async function signIn() {
  const win = window.open('about:blank', '_blank');
  try {
    const r = await api('/api/robinhood/start', {});
    if (win) { win.location = r.url; toast('Finish signing in in the new tab. This page updates when you come back.'); }
    else location.assign(r.url);
  } catch (failure) { win?.close(); toast(failure.message, 'error'); }
}

// ---------- orders ----------

function renderOrders() {
  const box = $('orders');
  if (!state.signed_in || state.level < 2) {
    const manage = el('button', { type: 'button', className: 'secondary' }, state.signed_in ? 'Turn on Preview orders' : 'Connect Robinhood');
    manage.addEventListener('click', () => openRobinhoodOrWallet('robinhood'));
    box.replaceChildren(el('div', { className: 'empty' }, el('p', {}, 'Ideas you accept in ./desk decide show up here, ready to review with Robinhood.'), manage));
    return;
  }
  if (!state.calls.length) {
    box.replaceChildren(el('div', { className: 'empty' }, el('p', {}, 'No accepted ideas yet.'), el('p', { className: 'fine' }, 'Run ./desk research, then ./desk decide.')));
    return;
  }
  const staged = new Map(state.stagings.filter(s => s.status === 'pending_approval').map(s => [s.call_id, s]));
  box.replaceChildren(el('ul', { className: 'cards' }, state.calls.map(c => {
    const waiting = staged.get(c.id);
    const draft = drafts.get(c.id) ?? { shares: '', limit: c.entry_price ?? '' };
    const shares = el('input', { type: 'number', min: '0', step: 'any', placeholder: '0', inputMode: 'decimal', ariaLabel: 'Shares', value: draft.shares });
    const limit = el('input', { type: 'number', min: '0', step: '0.01', value: draft.limit, inputMode: 'decimal', ariaLabel: 'Limit price' });
    const keep = () => drafts.set(c.id, { shares: shares.value, limit: limit.value });
    shares.addEventListener('input', keep);
    limit.addEventListener('input', keep);
    const review = el('button', { type: 'button', className: 'cta' }, 'Review order');
    review.addEventListener('click', () => reviewOrder(c, Number(shares.value), Number(limit.value), review));
    return el('li', { className: 'card' },
      el('div', { className: 'card-head' }, el('span', { className: `side ${c.side}` }, c.side.toUpperCase()), el('span', { className: 'ticker' }, c.symbol),
        waiting ? el('span', { className: 'pill good' }, 'Waiting in Robinhood') : null),
      c.thesis ? el('p', { className: 'muted' }, c.thesis) : null,
      waiting ? el('p', { className: 'fine' }, `${waiting.quantity} at ${money(waiting.limit_price)} sent ${ago(waiting.at)}. Place or cancel it in the Robinhood app.`)
        : el('div', { className: 'ticket-inputs' }, el('label', {}, 'Shares', shares), el('label', {}, 'Limit price', el('span', { className: 'input-money' }, '$', limit)), review));
  })));
}

async function reviewOrder(call, quantity, limitPrice, button) {
  button.disabled = true;
  button.textContent = 'Checking with Robinhood…';
  try {
    const p = await api('/api/stage/preview', { call_id: call.id, quantity, limit_price: limitPrice });
    openSheet = { kind: 'order' };
    $('sheet-body').replaceChildren(...orderSheet(p).filter(Boolean));
    if (!$('sheet').open) $('sheet').showModal();
  } catch (failure) { toast(failure.message, 'error'); }
  finally { button.disabled = false; button.textContent = 'Review order'; }
}

function holdButton(label, onDone, ms = 1200) {
  const b = el('button', { type: 'button', className: 'hold' }, el('span', { className: 'fill', ariaHidden: 'true' }), el('span', { className: 'label' }, label));
  let raf = 0, started = 0, done = false;
  const step = now => {
    const p = Math.min(1, (now - started) / ms);
    b.style.setProperty('--p', p);
    if (p >= 1) { done = true; onDone(); } else raf = requestAnimationFrame(step);
  };
  const start = e => { if (b.disabled || done) return; if (e.type === 'keydown' && (e.repeat || ![' ', 'Enter'].includes(e.key))) return; e.preventDefault(); started = performance.now(); raf = requestAnimationFrame(step); };
  const cancel = () => { if (done) return; cancelAnimationFrame(raf); b.style.setProperty('--p', 0); };
  b.addEventListener('pointerdown', start);
  for (const ev of ['pointerup', 'pointerleave', 'pointercancel', 'keyup', 'blur']) b.addEventListener(ev, cancel);
  b.addEventListener('keydown', start);
  b.addEventListener('click', e => e.preventDefault());
  return b;
}

function orderSheet(p) {
  const o = p.order;
  const rows = [['Limit price', money(o.limit_price)], ['Estimated cost', money(o.notional_usd)], ['Order type', 'Limit · good for the day'], ['Account', 'Your MCP account']];
  const reviewDetails = el('details', { className: 'how' }, el('summary', {}, 'What Robinhood returned'), el('pre', {}, JSON.stringify(p.robinhood_review, null, 2)));
  const timer = el('span', { className: 'muted' });
  const footer = el('div', { className: 'sheet-foot' });
  let left = p.expires_in_s;
  const tick = () => { timer.textContent = `Expires in ${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')}`; };
  tick();
  const interval = setInterval(() => {
    left -= 1; tick();
    if (left <= 0) { clearInterval(interval); footer.replaceChildren(el('p', { className: 'fine' }, 'This review expired so prices stay current. Close and review again.')); }
  }, 1000);
  $('sheet').addEventListener('close', () => clearInterval(interval), { once: true });

  if (p.can_stage) {
    const hold = holdButton('Hold to send to Robinhood', async () => {
      clearInterval(interval);
      timer.textContent = '';
      footer.replaceChildren(el('p', { className: 'muted' }, 'Checking approvals and sending…'));
      try {
        const r = await api('/api/stage/confirm', { preview_id: p.preview_id });
        footer.replaceChildren(r.status === 'pending_approval'
          ? el('div', { className: 'result good' }, icon('check'), el('div', {}, el('strong', {}, 'Waiting for you in Robinhood'), el('p', {}, r.next)))
          : el('div', { className: 'result bad' }, icon('alert'), el('div', {}, el('strong', {}, 'Check Robinhood now'), el('p', {}, r.alert))));
      } catch (failure) {
        footer.replaceChildren(el('div', { className: 'result bad' }, icon('alert'), el('div', {}, el('strong', {}, 'Nothing was sent'), el('p', {}, failure.message))));
      }
      refresh().catch(() => {});
    });
    footer.append(hold, el('p', { className: 'fine center' }, 'Right before sending, the desk checks that trade approvals are still on. Robinhood holds the order until you place it.'));
  } else {
    footer.append(el('p', { className: 'fine center' }, p.stage_blocker === 'staging needs level 3'
      ? 'This was only a preview. To send orders for approval, turn on “Stage orders for my approval” in Robinhood settings.'
      : p.stage_blocker ?? 'This order cannot be staged.'));
  }
  return [
    sheetHeader('chart', 'robinhood', 'Review order', null),
    el('div', { className: 'ticket' },
      el('p', { className: 'ticket-title' }, el('span', { className: `side ${o.side}` }, o.side.toUpperCase()), ` ${o.quantity} ${o.symbol}`),
      el('dl', {}, rows.map(([k, v]) => el('div', {}, el('dt', {}, k), el('dd', {}, v)))),
      el('p', { className: 'status-line' }, el('span', { className: 'dot good' }), 'Robinhood reviewed this order', timer)),
    reviewDetails, footer,
  ];
}

// ---------- services ----------

let services = null;
const SERVICE_LINKS = { trenches: 'Open data site', radar: 'Open radar dashboard' };
function renderServices() {
  const box = $('services');
  if (!services) { box.replaceChildren(el('p', { className: 'fine' }, 'Start the stack with ./desk up to see it here.')); return; }
  const rows = Object.entries(services).filter(([k]) => k !== 'connect').map(([key, s]) => {
    const state = s.missing ? 'Not built' : s.healthy ? 'Running' : s.running ? 'Starting…' : 'Stopped';
    const tone = s.healthy || (key === 'collector' && s.running) ? 'good' : s.missing ? '' : 'bad';
    const link = s.healthy && SERVICE_LINKS[key] ? el('a', { className: 'link', href: s.url, target: '_blank', rel: 'noopener' }, SERVICE_LINKS[key]) : null;
    return el('li', { className: 'svc' }, el('span', { className: `dot ${tone}` }), el('div', { className: 'row-text' }, el('strong', {}, s.title),
      el('span', { className: 'muted' }, key === 'collector' ? (s.running ? 'Running' : 'Stopped') : state)), link);
  });
  const radar = services.radar;
  const command = `claude mcp add market-desk --transport http ${radar.mcp}`;
  const copy = el('button', { type: 'button', className: 'secondary' }, 'Copy');
  copy.addEventListener('click', async () => {
    try { await navigator.clipboard.writeText(command); toast('Command copied. Paste it in your terminal.'); }
    catch { toast('Copy failed; select the command and copy it.', 'error'); }
  });
  const endpoint = el('div', { className: 'card endpoint' },
    el('div', { className: 'card-head' }, el('strong', {}, 'Your agent endpoint'), el('span', { className: `pill ${radar.healthy ? 'good' : 'bad'}` }, radar.healthy ? 'Live' : radar.missing ? 'Not built' : 'Offline')),
    el('p', { className: 'muted' }, 'One MCP address for any AI agent: Arb Radar strategies and signals, plus Robinhood Chain and Hyperliquid data. Read-only; no account data.'),
    el('div', { className: 'inline' }, el('code', { className: 'mono cmd' }, command), copy),
    radar.missing ? el('p', { className: 'fine' }, `Arb Radar is ${radar.missing}`) : null);
  box.replaceChildren(endpoint, el('ul', { className: 'list svc-list' }, rows));
}

// ---------- activity ----------

const TOOL_LABEL = {
  get_equity_positions: 'Read your positions', get_trade_approval_setting: 'Checked trade approvals', get_accounts: 'Found your MCP account',
  review_equity_order: 'Previewed an order', place_equity_order: 'Sent an order for your approval', get_portfolio: 'Read your portfolio',
};
function renderActivity() {
  const items = state.receipts.map(r => el('li', { className: r.ok ? '' : 'refused' },
    el('span', { className: `dot ${r.ok ? 'good' : 'bad'}` }),
    el('div', {}, el('strong', {}, TOOL_LABEL[r.tool] ?? r.tool), el('span', { className: 'muted' }, ` · ${ago(r.at)}`),
      el('p', { className: 'fine' }, r.ok ? r.purpose : `${r.purpose}: ${r.error ?? 'failed'}`))));
  if (!items.length) { $('activity').replaceChildren(el('li', { className: 'empty-line' }, el('p', { className: 'fine' }, 'Nothing yet.'))); return; }
  const shown = activityExpanded ? items : items.slice(0, 8);
  const more = items.length > shown.length ? el('li', {}, el('button', { type: 'button', className: 'link', onclick: () => { activityExpanded = true; renderActivity(); } }, `Show all ${items.length}`)) : null;
  $('activity').replaceChildren(...shown, ...(more ? [more] : []));
}

// ---------- refresh ----------

async function refresh() {
  state = await api('/api/state');
  services = (await api('/api/services').catch(() => ({ services: null }))).services;
  renderConnections(); renderServices(); renderOrders(); renderActivity();
  if (openSheet && openSheet.kind !== 'order' && $('sheet').open) renderSheet();
  const breach = state.breaches.at(-1);
  $('breach').hidden = !breach;
  if (breach) $('breach').replaceChildren(icon('alert'), el('span', {}, `Policy alert ${ago(breach.at)}: ${breach.note} (idea #${breach.call_id}). Check your Robinhood MCP account orders now. Staging is off until you turn it back on.`));
}

$('hero-connect').addEventListener('click', () => openRobinhoodOrWallet('robinhood'));
$('sheet').addEventListener('click', e => { if (e.target === $('sheet')) $('sheet').close(); });
$('sheet').addEventListener('close', () => { openSheet = null; });
window.addEventListener('focus', () => { refresh().catch(() => {}); });

if (!token) toast('Open this page from the link that ./desk ui printed.', 'error');
else refresh().catch(failure => toast(failure.message, 'error'));
