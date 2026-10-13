# Stock tape activity evidence

The tape admits exact official stock contract addresses. Contract authenticity does not establish why a wallet received or sent tokens.

## Labels

- **Buy / Sell:** local supported-pool swap, both wallet settlement legs verified, direct transaction-sender attribution, and safe/finalized block classification.
- **Received / Sent:** the successful transaction receipt contains a nonzero transfer of the official token to/from that wallet. This does not prove payment, intent, or finality.
- **Claimed:** every incoming transfer of the token came from a contract that emitted `Claimed(uint256 indexed id, address indexed account, uint256 amount, uint256)` for this wallet and this exact amount in the same receipt. This identifies a claim from a per-asset claim contract; it does not establish what the entitlement was for, who funded the contract, or whether anything was paid. A `Claimed` log for another wallet, another amount, or from a contract other than the sender leaves the row at Received.
- **Airdrop:** every incoming transfer's sender pushed the same token to at least ten distinct wallets in the same receipt, with no `Claimed` for this wallet and no PoolManager funding. This identifies a disperse-style push; it does not establish a promotion, a payment, or any other purpose. Fewer than ten recipients stays Received.
- **Distributed:** the receipt shows the V4 PoolManager funding an intermediary that forwards the same token to multiple recipients, including the wallet. This is a protocol distribution/fee payout classification, not proof of a purchase or cash payment.
- **Mint received / Burned:** the corresponding transfer endpoint is the zero address. These labels describe the emitted transfer, not the issuer's economic purpose.
- **Transfer in / out:** the wallet both received and sent the token in the transaction. A single source amount cannot represent those gross movements.
- **Unverified:** receipt missing, stale, unsuccessful, malformed, mismatched, or no qualifying movement. Provider Buy/Sell labels remain source claims in row details.
- **1 of N recipients:** for Received, Distributed, Mint received and Transfer in/out rows, the number of distinct wallets that received the same token in the same receipt (burns to the zero address excluded). `recipient_count` is receipt evidence only; a 208-wallet batch is not a trade, but the count does not establish rewards, withdrawals or any other purpose either. Verified swaps and Unverified rows carry no count.

Provider prices and dollar values remain estimates, not verified spending. If the reported quantity differs from the verified receipt movement, the total dollar value is withheld. Current market quotes do not create activity.

Receipt checks use the existing RPC budget, at most eight transactions per refresh, a 150-transaction memory cache and 60-second expiry. Missing checks fail closed to Unverified; no extra history files are written. The feed still covers retained source activity, not all chain activity. Genuine purchases without sufficient local swap/settlement evidence may appear as transfers or Unverified.

## Investigated September 8, 2026

- [MU batch](https://robinhoodchain.blockscout.com/tx/0x4f63e0ad479cf4a58b30e33767ffce0098d8f529eb35e5e0ddf9fba19b877d26): 100 stock transfers. Wallet `0x06de9c48b1e639ed5c13ec8fbd4080a38e39f2d1` received 0.036290675500944151 MU; wallet `0x44fbe0006661d6d17188f1f6d42b32b5577179f7` received 0.043606229942795458 MU. The receipt does not establish their payment.
- [TSLA batch](https://robinhoodchain.blockscout.com/tx/0xd0e41965e7dd0d573c6cb2bc570facfb3778964356870c1d76565ae1e1d87db4): wallet `0x551ee8420d4a1711e5f63eb47c532738940805c8` received 0.018825635013318791 TSLA; the receipt does not establish its payment.
- [Protocol distribution batch](https://robinhoodchain.blockscout.com/tx/0x237e7aef203cc44bb87b0f87a79cf653c153320a6d74a24733c4c848d09691cc): the receipt shows PoolManager funding an intermediary that fans AAPL/CANAL out to multiple recipients. Those recipient rows are labeled **Distributed**; the graph does not establish a purchase or cash payment.
- The sending proxies point to the same implementation, `0x3b09F732d0919e767B17B97D8D30dB0c624591bc`. A public signature directory maps one emitted topic to `Claimed(uint256,address,uint256,uint256)`. Neither this signature nor proxy identity establishes whether the delivery represents rewards, a withdrawal, or purchased-stock settlement. Verified implementation source was unavailable during inspection, so the UI does not guess that purpose.

## Investigated September 13, 2026

- [MSFT batch](https://robinhoodchain.blockscout.com/tx/0x07e99b9ce551bb619d15384b68b61091c6568c794c51de751e8d84ed1f918a83): a relayer (274,585 transactions sent) bundled 135 claims through Multicall3 `aggregate3`. Per-asset claim contracts for MSFT (58), AMZN (47), QQQ (13), RDDT (8), NVDA (4) and USDG (5) each transferred the asset to the claimant and then emitted `Claimed` with `id` 0, the claimant, the amount and a trailing 0. The four stock claim contracts share byte-identical code; the MSFT one still held 0.22 MSFT afterwards. No payment moved in the transaction. The public RPC refused `eth_getLogs` and Blockscout refused API reads, so who funds the claim contracts and their verified names remain unknown.
- [MU batch](https://robinhoodchain.blockscout.com/tx/0x4b37f2abd7530b3cf8ae836c12e6f6879e815452e165173c0fb92f8722f159b4): a plain wallet funded a disperse contract and called `disperseToken(address,address[],uint256[])` to push 0.292 MU to 207 wallets. No claim, no payment: these rows are labeled Airdrop with `recipient_count` 208.

The live dashboard built on these labels is described in `STOCK-PULSE.md`.

Checks: `node tests/stock-activity.test.mjs`, `node tests/stock-tape.test.mjs`, `node tests/stock-tape-browser.test.mjs`.
