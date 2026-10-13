# Wallet sign-in and participants (`/account`, `/api/account/*`)

Anyone can take part with a wallet they control. Today that is an injected extension (MetaMask, Rabby, any EIP-1193 provider); an embedded wallet created from an email plugs into the same route once a provider is configured, because both sign the same message.

## How sign-in works

1. `POST /api/account/challenge` `{address}` returns a server-authored EIP-4361 message: this host, the address, chain 4663, a one-time nonce, issue and expiry times (5 minutes), and a statement saying the signature can never move funds.
2. The wallet signs it with `personal_sign`.
3. `POST /api/account/verify` `{address, signature, nonce, method}` recovers the signer (`eth-signature.mjs`, noble secp256k1 + keccak), requires it to equal the claimed address, consumes the nonce, upserts the participant row and sets an `HttpOnly; SameSite=Strict` session cookie (HMAC over wallet and issue time, 7 days, `Secure` when the origin is https).
4. `GET /api/account/me`, `POST /api/account/logout`, `GET /api/account/balances` (read-only `balanceOf` across the platform token, watched assets and every official stock token, cached 60 s per wallet).

`GET /api/account/config` reports whether sign-in is available, whether email wallets are enabled and through which provider, the chain parameters, and participant counts. The page renders from it: no email button appears until a provider is configured, and the connect button is disabled while the server cannot verify signatures.

## Storage and privacy

`runtime/participants.sqlite` (override `PARTICIPANTS_PATH`): wallet, first and last sign-in, sign-in count, method (`injected` | `email`), provider name, and only a SHA-256 of the email when a provider reports one. The session secret is `PLATFORM_SESSION_SECRET` or a generated `runtime/session-secret` (0600). The platform never holds keys, never signs for a user and never sees an email in clear.

## Configuration

- `PUBLIC_ORIGIN`: the origin users see (used for the sign-in message and the `Secure` cookie flag); otherwise derived from the request host, honoring `x-forwarded-proto` when `TRUST_PROXY=1`.
- `PUBLIC_RPC_URL`: if set, the page offers `wallet_addEthereumChain` for Robinhood Chain to wallets that do not know it.
- Sign-in needs `@noble/curves` and `@noble/hashes` (pure JS, audited); without them the server starts and reports `sign_in: unavailable`.

## Privy: the normal login

Chosen by the founder on September 13, 2026. With Privy configured, `/account` shows Privy's own modal button: email code, social accounts and existing wallets in one place, an embedded wallet created on first login (`createOnLogin: users-without-wallets`), Robinhood Chain as the default chain. The React surface is `account-privy.jsx`, bundled by `npm run build:account` (esbuild) into the same-origin `account-privy.js` (about 5 MB, served gzip), loaded only when the config says Privy is on. The hand-made extension cards remain the fallback when Privy is not configured.

Session exchange: after login the page posts Privy's identity token (an ES256 JWT, issuer `privy.io`, audience the app id, subject the user's DID, `linked_accounts` stringified) to `POST /api/account/privy`. `privy-auth.mjs` verifies it with Node's own crypto against the dashboard verification key; the wallet the page names must be one the token vouches for, otherwise the embedded wallet is used; the participant row is written with method `privy` and the email hashed; the same session cookie, `/me`, `/balances` and logout apply. Privy's "Log out" also clears the server session.

Configuration (all three required, otherwise Privy stays off and the server says why at boot):

- `PRIVY_APP_ID`: the app id from the Privy dashboard.
- `PRIVY_VERIFICATION_KEY`: the app's verification key (SPKI PEM, `\n` escapes accepted, or JWK JSON). In the dashboard, "Return user data in an identity token" must be on.
- `PUBLIC_RPC_URL`: Robinhood Chain's RPC, so embedded wallets know the chain.

When Privy is on, responses carry the content-security-policy Privy documents for its React SDK (Cloudflare challenge scripts, inline styles, blob images, `auth.privy.io` and `*.rpc.privy.systems` connections, Privy and WalletConnect frames). Off, the strict policy is unchanged.

Checks: `node --no-warnings tests/participants.test.mjs`, `node tests/eth-signature.test.mjs`, `node tests/privy-auth.test.mjs`, `node tests/account-browser.test.mjs`. A live Privy login needs the three variables above and a real app; the browser test drives the page with a fake surface module.
