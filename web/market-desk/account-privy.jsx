// The Privy login surface for /account: Privy's own modal (email, social, wallet),
// embedded wallet created on login, identity token exchanged with this server for
// the participant session. Built by scripts/build-account.mjs into account-privy.js.
import React, { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { PrivyProvider, usePrivy, useIdentityToken } from '@privy-io/react-auth';
import { defineChain } from 'viem';

function robinhoodChain(chain) {
  return defineChain({ id: chain.chain_id, name: chain.name, nativeCurrency: { name: 'Ether', symbol: 'ETH', decimals: 18 },
    rpcUrls: { default: { http: [chain.rpc_url] } }, blockExplorers: { default: { name: 'Blockscout', url: chain.explorer } } });
}

function Session({ onSession, onSignedOut }) {
  const { ready, authenticated, user, login, logout } = usePrivy();
  const { identityToken } = useIdentityToken();
  const [state, setState] = useState('idle');
  const [error, setError] = useState(null);
  useEffect(() => {
    if (!ready || !authenticated || !identityToken || state !== 'idle') return;
    setState('exchanging');
    fetch('/api/account/privy', { method: 'POST', credentials: 'same-origin', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ identity_token: identityToken, address: user?.wallet?.address ?? null }) })
      .then(async r => { const body = await r.json().catch(() => ({})); if (!r.ok) throw new Error(body.error || `Request failed (${r.status})`); setState('done'); onSession(body.participant); })
      .catch(e => { setError(e.message); setState('failed'); });
  }, [ready, authenticated, identityToken, state]);
  useEffect(() => { if (ready && !authenticated && state !== 'idle') { setState('idle'); setError(null); onSignedOut(); } }, [ready, authenticated]);
  if (!ready) return <p className="account-note">Loading Privy…</p>;
  if (!authenticated) return <button type="button" className="btn98" onClick={() => login()}>Log in or sign up</button>;
  const who = user?.email?.address ? ` as ${user.email.address}` : '';
  return (
    <div className="account-privy-session">
      <p className="account-note">{state === 'exchanging' ? 'Confirming your session…' : state === 'failed' ? `Session failed: ${error}` : `Logged in${who}.`}</p>
      {state === 'failed' ? <button type="button" className="btn98" onClick={() => setState('idle')}>Retry</button> : null}
      <button type="button" className="btn98" onClick={() => void logout()}>Log out</button>
    </div>
  );
}

/** Mounts the Privy surface. `config` is /api/account/config; callbacks get the participant after the server session exists. */
export function mount(el, config, { onSession, onSignedOut }) {
  const chain = robinhoodChain(config.chain);
  const root = createRoot(el);
  root.render(
    <PrivyProvider appId={config.email_wallets.app_id} config={{
      loginMethods: ['email', 'wallet'],
      appearance: { theme: 'light', landingHeader: 'Robinhood Trenches', loginMessage: 'A wallet only you control. Sign-in never moves funds.' },
      embeddedWallets: { ethereum: { createOnLogin: 'users-without-wallets' } },
      supportedChains: [chain], defaultChain: chain,
    }}>
      <Session onSession={onSession} onSignedOut={onSignedOut} />
    </PrivyProvider>,
  );
  return { unmount: () => root.unmount() };
}
