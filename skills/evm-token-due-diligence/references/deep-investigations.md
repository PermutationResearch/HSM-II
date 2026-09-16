# Triggered deep investigations

Run a track only when its trigger fires. Stop when its evidence condition is met; otherwise state the residual unknown.

| Track | Trigger | Minimum evidence | Stop when | If incomplete |
|---|---|---|---|---|
| Full holder/Transfer replay | Supply does not reconcile; historical concentration matters; nonstandard accounting | All relevant Transfer and accounting-specific logs in the range, successful receipts where needed, and replayed balances | Pin supply reconciles or discrepancy maps to a named mechanism | Name missing ranges and unreconciled delta |
| Complete pool/position history | Removal path, lock claim, or material liquidity change | Pool liquidity events, position NFT transfers, locker events, and owners over time | Every material current position and historical principal withdrawal is attributed | Name uncovered pools, positions, or ranges |
| Launch-cohort accounting | Launch concentration, insider/dev selling, or dumping claim | Defined cohort plus allocation, proven sales, rebuys, transfers, fees, proceeds, and retained inventory | Wallet flows reconcile or reach identified commingling | List unresolved wallets and why |
| Fee wallet/cross-chain proceeds | Material fee accumulation, treasury use, or bridge legs | Per-asset reconciliation and end-to-end bridge matching | Each asset closes or remainder is explicitly bounded | State unbounded remainder and chain/asset |
| Proxy authority/bytecode reconstruction | Proxy, beacon, diamond, unverified source, mismatch, suspicious selectors | Follow the escalation ladder below | Every privileged executable path is established or mismatch characterized | Name unexplained selectors/paths |
| Reward epoch/backlog | Rewards or backing are material | Per-epoch conservation, entitlement, caps, duplicates, unpaid amounts, retained inventory, keeper liveness | Epochs reconcile and liveness is characterized | Name unreconciled epochs |
| External dependency/redemption | Utility or backing depends on another asset/system | Authority, liveness, failure mode, and holder exit for each dependency | Every material dependency is characterized | Name unreachable dependencies |
| Narrow operational attribution | Verdict depends on whether roles share an operator | Authenticated project-control evidence such as control signatures or records tied to the same key | Link is proven or is not provable with scoped evidence | Keep neutral roles and label hypothesis |

## Bytecode escalation ladder

1. Extract runtime, code hash, selectors, critical opcodes, and pinned authority/flag storage.
2. Search verified predecessors with the same hash and inspect compiler metadata to constrain the build.
3. Reconstruct storage and replay historical calls to privileged selectors from successful receipts.
4. Use decompilation only to generate hypotheses; test deeper hypotheses on a verified disposable fork with synthetic accounts and counterfactual labeling.

Decompiler output is not verified source. Claim executable equivalence only when compilation and byte comparison account for meaningful differences such as metadata, immutables, and constructor arguments.
