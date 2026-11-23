// The account page must not wait for the multi-MB Privy bundle: the session
// check and status text depend only on /api/account/config and /me. The bundle
// is fetched when the user asks for the Privy login, or in the background when
// an existing email-wallet session needs Privy's log-out.
// UI_ROOT (default: the repo) lets the red/green proof serve an older copy.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';
const root = process.env.UI_ROOT ? new URL(`file://${process.env.UI_ROOT.replace(/\/?$/, '/')}`) : new URL('../', import.meta.url);
const wallet = '0x' + 'ab'.repeat(20), now = Math.floor(Date.now() / 1000);
const config = { schema: 'account/v1', chain: { chain_id: 4663, name: 'Robinhood Chain', rpc_url: 'https://rpc.example/4663', explorer: 'https://robinhoodchain.blockscout.com' }, sign_in: 'available', sign_in_note: '', email_wallets: { enabled: true, provider: 'privy', app_id: 'app123456789', script: '/account-privy.js', note: 'Privy.' }, platform_token: null, participants: { participants: 1, email_wallets: 0, open_challenges: 0, session_ttl_seconds: 604800 }, domain: 'stocks.test' };
const surface = "export function mount(el,c,cb){const b=document.createElement('button');b.id='fake-privy-login';b.textContent='Log in or sign up';el.append(b);return {unmount(){el.replaceChildren();}};}";
const browser = await chromium.launch(launchOptions());
async function scenario(name, session, run) {
  const page = await browser.newPage(), seen = { me: 0, bundle: 0 };
  let releaseBundle; const bundleHeld = new Promise((resolve) => { releaseBundle = resolve; });
  const errors = []; page.on('pageerror', (error) => errors.push(error.message));
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.host !== 'stocks.test') return route.abort();
    if (url.pathname === '/api/account/config') return route.fulfill({ json: config });
    if (url.pathname === '/api/account/me') { seen.me += 1; return session ? route.fulfill({ json: { participant: session } }) : route.fulfill({ status: 401, json: { error: 'not signed in' } }); }
    if (url.pathname === '/api/account/balances') return route.fulfill({ json: { schema: 'account-balances/v1', wallet, probe: 'unavailable', checked: 0, errors: 0, as_of: now, note: 'n/a', assets: [] } });
    if (url.pathname === '/account-privy.js') { seen.bundle += 1; await bundleHeld; return route.fulfill({ body: surface, contentType: 'text/javascript' }); }
    const file = url.pathname === '/account' ? 'account.html' : url.pathname.slice(1);
    if (!['account.html', 'account.js', 'account.css', 'stocks.css', 'win98.css', 'shell.js'].includes(file)) return route.abort();
    return route.fulfill({ body: await readFile(new URL(file, root)), contentType: file.endsWith('.js') ? 'text/javascript' : file.endsWith('.css') ? 'text/css' : 'text/html' });
  });
  try { await page.goto('http://stocks.test/account'); await run(page, seen); assert.deepEqual(errors, [], `${name}: page errors`); }
  finally { releaseBundle(); await page.close(); }
}
try {
  await scenario('signed out', null, async (page, seen) => {
    await page.waitForFunction(() => /Not signed in/.test(document.querySelector('#account-status').textContent), null, { timeout: 4000 })
      .catch(async () => { throw new Error(`session check waited on the Privy bundle: status "${await page.locator('#account-status').innerText()}", /me requests ${seen.me}, bundle requests ${seen.bundle}`); });
    assert.ok(seen.me >= 1, '/api/account/me was requested while the bundle is still unresolved');
    assert.equal(seen.bundle, 0, 'the bundle is not requested before the user asks for the Privy login');
    await page.locator('#account-privy-open').click();
    await page.waitForFunction(() => document.querySelector('#account-privy-open')?.textContent === 'Loading login…');
    assert.equal(seen.bundle, 1, 'clicking log in requests the bundle once');
  });
  await scenario('email-wallet session', { wallet, first_seen: now, last_seen: now, logins: 2, method: 'privy', provider: 'privy', has_email: true }, async (page, seen) => {
    await page.waitForFunction(() => /Signed in as 0xabab/.test(document.querySelector('#account-status').textContent), null, { timeout: 4000 })
      .catch(async () => { throw new Error(`signed-in state waited on the Privy bundle: status "${await page.locator('#account-status').innerText()}"`); });
    await page.waitForFunction(() => document.querySelector('#account-signout').hidden, null, { timeout: 4000 });
    assert.equal(seen.bundle, 1, 'an email-wallet session loads Privy in the background for its log-out');
  });
  await scenario('wallet-extension session', { wallet, first_seen: now, last_seen: now, logins: 2, method: 'injected', provider: null, has_email: false }, async (page, seen) => {
    await page.waitForFunction(() => /Signed in as 0xabab/.test(document.querySelector('#account-status').textContent), null, { timeout: 4000 });
    assert.equal(await page.locator('#account-signout').isVisible(), true, 'the page owns sign-out for extension sessions');
    assert.equal(seen.bundle, 0, 'an extension session never loads the Privy bundle');
  });
  console.log('account init: session check does not wait for the Privy bundle; bundle loads only on login click or for email-wallet sessions passed');
} finally { await browser.close(); }
