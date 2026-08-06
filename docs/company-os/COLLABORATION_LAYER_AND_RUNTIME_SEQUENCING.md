# Collaboration layer + agent runtime — sequencing decision

Status: **2026-08-05 · proposal, not adopted — except §3.1, which shipped.**
Frames three layers (durable core →
collaboration surface → heavy agent runtime) against what HEAD actually ships, and
corrects two sequencing assumptions that do not survive contact with the repo.

Canonical product path remains `docs/company-os/CANONICAL_PRODUCT_PATH.md`. This doc
decides ordering and runtime language, not product scope.

---

## 1. The layer model

| Layer | Role | Authority |
|-------|------|-----------|
| **Company OS** | World model + ledger: tasks, goals, DRIs, runs, evidence, memory, governance loop, receipts, multi-company isolation | **Authoritative** |
| **Collaboration surface** | Shared room where humans and agents talk, review, and drive work | Projection + driver, **never authority** |
| **Heavy agent runtime** | Stateful execution workshop for coding/research/ops agents | Reports into the ledger, holds no authority |

The load-bearing rule: **an agent posting "done" in a room is not the ledger marking it
done.** Channel activity may *create or update* graph objects through the governed
mutation path; it may never *be* the graph.

---

## 2. What already exists (measured at HEAD, 2026-08-05)

This inventory exists because two of the three layers are further along than a
greenfield framing suggests.

### Layer 2 — the collaboration surface is partly built

- **`src/company_os/agent_channel.rs` (3,633 lines)** — "IRC/mail-style
  direct/group/thread/broadcast messaging for agents, as a coordination *projection*."
  Append-only with a monotonic per-channel sequence, idempotent send, durable delivery
  cursor, explicit acknowledgement, expiring presence, moderation.
- **The authority invariant is already implemented and documented in the module
  header**: "Beads remains task/dependency authority and dialogue storage remains
  conversation authority… `task_id`/`run_id` are scope columns, **never authority
  foreign keys**." This is exactly the rule in §1 — it does not need to be designed,
  only extended.
- **Coordination evidence is unforgeable from outside**: send, delivery-cursor advance,
  and ack each mint an `authored_channel_*` receipt in the same transaction — a reserved
  namespace the public governance lane refuses.
- **AgentChat already ships as a running surface**: `docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md`
  brings up a Workspace at `127.0.0.1:3050/workspace/start` with an AgentChat runtime
  health endpoint, plus `AGENTCHAT_BRANDING_AND_MARKETING.md` and
  `AGENTCHAT_SALES_PROOF_PACK.md`.

**The actual gap is the human seat.** `agent_channel` is agent-to-agent coordination.
What is missing is humans and agents as co-equal members of the *same* room with
per-actor identity — not the channel substrate, not the receipt scheme, not the
authority boundary.

### Layer 3 — the heavy runtime already exists, in TypeScript

- **`src/company_os/rlm_repl.rs` (2,654 lines)**: "LLM writes TypeScript, the executor
  sandbox runs it with host-injected `tools.call()` (Company OS bridge), **results stay
  in session variables instead of a ReAct tool-use chat loop**."
- Supported by `code_mode_driver.rs` (1,777), `code_mode_transport.rs` (520),
  `code_mode_session.rs` (352), `rlm_tools_bridge.rs` (1,032).
- **It is sandbox-hardened.** `services/executor/src/kernel-sandbox.ts` adds a
  kernel-enforced boundary *under* application containment (Node `--permission
  --no-addons --disallow-code-generation-from-strings`, `validateSandboxUserCode`,
  execution-evidence tokens). Escape tests run with the application layer deliberately
  weakened and assert the kernel layer alone still blocks escape.
  See `docs/company-os/EXECUTOR_KERNEL_SANDBOX.md` for per-OS guarantees.
- **Python is a 27-line feature-gated stub.** `src/company_os/python_ffi.rs`: "Default
  Company OS does not initialize Python. Enable the `python-ffi` feature only for
  deployments that intentionally embed Python in-process."

### Layer 2/3 joint — the editor-facing protocol exists

`crates/company-os-core/src/acp_session.rs` (493) and `crates/hsm-agent-cli/src/acp.rs`
(542), bead `hsm-acp-server-mode-4we` — "the third editor-facing surface, alongside the
A2A adapter and the OpenAI-compatible API," built so capability checks are "identical to
Console-originated runs (no privileged side door)."

---

## 3. Correction 1 — "solidify the core" is four named beads, three of which gate layer 2

The core is not vaguely unfinished. The open ready queue names the specific defects, and
they are not generic hardening — they are **preconditions for the collaboration layer's
value proposition**, which is a trustworthy attributable record.

| Bead | P | Finding | Why it gates layer 2 |
|------|---|---------|----------------------|
| `hsm-verified-local-identity-ledger-convergence-tbh.1` | P0 | Replace insecure local no-auth with verified principal sessions | Per-actor identity **is** the layer-2 membership primitive |
| `hsm-8op1` | P1 | Live `.env` sets `HSM_COMPANY_API_ALLOW_NO_AUTH=1` with neither bearer variable set, so `require_company_api_transport` returns `Ok(())` for **every** request | The outer auth layer is absent, not weakened, on every `/api/company/` route |
| `hsm-7pr8` | P1 | Runtime role holds direct `INSERT/UPDATE/DELETE` on the four authority-defining tables | The runtime can rewrite its own authority |
| ~~`hsm-hhpx`~~ | P2 | ~~Six `%_events`/`%_receipts` tables are runtime-rewritable with no append-only trigger~~ | **CLOSED 2026-08-05** — see §3.1 |

**`hsm-hhpx` is the one that directly contradicts the layer-2 premise.** The rule in §1
says HITL gates still apply — but the ledger recording *"a human approved this"* is
currently `UPDATE`/`DELETE`-able by the runtime role, with no append-only trigger and no
receipt of the rewrite. You cannot seat humans beside agents and promise attributable
approval while the approval log is mutable by the thing being approved.

Two honest scope limits on that claim, both from the bead's own verification:

- **`governance_events` is NOT runtime-rewritable.** The canonical receipt ledger the
  authorization story rests on holds no runtime `UPDATE`/`DELETE` grant. This is an
  audit-integrity gap on peripheral ledgers, not a hole in the governance ledger.
- **`hsm-8op1` is not total compromise.** Principal-token admission is a separate later
  layer and still fires, and the `tbh.1` fail-closed flip means `enforce_delegation` /
  `require_principal_token` now default TRUE (verified: 0 of 90 companies carry an
  explicit opt-out). What is lost is the outer layer of defense in depth — except on the
  three `/api/console/*` POST routes from `hsm-cjq0`, where `is_company_mutation` is
  false and the transport bearer is the *only* authority.

### 3.1 `hsm-hhpx` — closed 2026-08-05

`migrations/20260805120000__append_only_event_ledgers.sql` +
`tests/append_only_event_ledgers.rs` (12 tests). Applied to the live database and
verified by re-reading `pg_trigger` / `role_table_grants`, not by trusting the
migrate binary's exit message.

There were **seven** ledgers, not six. `run_execution_events` — run evidence, the
most central of the set — was missed by the original survey because it *does*
carry a trigger: `run_execution_events_sync_parent_sequence_trg`, a `BEFORE
INSERT` sequence-sync, which made a trigger count of 1 read as "protected."

`dead_star_royalty_events` could not take a blanket guard. Despite the
event-shaped name it holds mutable settlement state that `dead_star.rs`
legitimately advances, so it got a constrained trigger: identity, attribution and
amount immutable; settlement one-shot and one-way to either terminal state
(`settled` or `cancelled`, both admitted by the column's own CHECK); `DELETE`
refused. It keeps `UPDATE` because settlement needs it — the trigger is what
constrains it.

**The trigger is the enforcement; the grant is defense in depth.** A trigger binds
every role including the table owner, a grant binds only the role it names. Both
were proved separately on the live database inside rolled-back transactions: as
`hsm_company_runtime` the rewrite is `permission denied`; as the owner, which
still holds the grant, the same rewrite is `hitl_override_events is append-only`.

### Consequence for sequencing

Layer 2 does not need the whole core "rock solid" first — that framing is too coarse and
would stall indefinitely. It needs **these four** closed, because each is load-bearing
for the specific promise the room makes. Everything else in the core can proceed in
parallel.

---

## 4. Correction 2 — the runtime choice is TS-vs-Python, not whether to add one

The proposal to "plug in an IPython kernel as the optional heavy runtime" assumes that
slot is empty. It is not. `rlm_repl.rs` already implements the described pattern —
persistent session variables, host-injected tools, skills, sub-agents — and it is the
*hardened* path, with a kernel sandbox and escape tests behind it.

Adding IPython therefore does not fill a gap. It adds a **second stateful runtime in a
second language**, and inherits three costs:

1. **The containment story restarts from zero.** Node's `--permission` model has no
   Python equivalent. Every guarantee in `EXECUTOR_KERNEL_SANDBOX.md` would need to be
   re-established for a Python process, and the escape tests rewritten.
2. **The only existing Python seam is strictly worse.** `python_ffi.rs` is in-process
   PyO3 — no process boundary at all, which is the opposite of the executor's direction.
   A real IPython path would mean a new out-of-process kernel service, not enabling that
   feature flag.
3. **Two `tools.call()` bridges to keep at parity.** `rlm_tools_bridge.rs` is 1,032 lines
   of Company OS surface; a divergent Python bridge is a second place for a capability
   check to go missing — precisely the failure mode `acp_session.rs` was written to
   prevent ("a method gets added, nobody writes down which scope it needs").

### Recommendation

**Keep TypeScript as the default heavy runtime.** Treat a Python/IPython kernel as a
*separately justified* addition, gated on a concrete workload that TS demonstrably
cannot serve — realistically: numeric/scientific work needing the PyData stack in-process
(pandas, numpy, scipy, sklearn) where shipping data across the tool bridge is the
bottleneck. Research and coding agents as such are **not** that justification; they are
already served.

If that workload materialises, the shape is an out-of-process kernel service behind the
existing executor transport, reusing `rlm_tools_bridge` semantics — not PyO3, and not a
parallel bridge.

---

## 5. Recommended sequence

1. **Close the four gating beads.** `hsm-hhpx` is **done** (§3.1). Remaining:
   `tbh.1`, `hsm-8op1`, `hsm-7pr8`.
   *`hsm-8op1` is operator action: it means minting and storing a secret, so it
   is the one item here that cannot be closed by an agent.*
2. **Add per-actor attributable signatures** over events already written, alongside the
   existing hash chain (`dialogue_store.rs` does per-frame SHA-256 + previous-frame hash
   — tamper-evidence, but not attribution). This is `tbh.1`'s acceptance extended one
   step, and it is what makes a shared human/agent room trustworthy.
3. **Extend `agent_channel` to seat humans**, reusing the existing sequence/cursor/ack/
   receipt machinery and the `task_id`-is-scope-not-authority rule. Wire channel
   decisions into the governed mutation path so they create/update graph objects through
   HITL gates rather than beside them.
4. **Leave the runtime alone.** Layer 3 is built. Revisit only against §4's gate.

## 6. Non-goals

- **Adopting Nostr as a substrate.** Swapping a Postgres ledger with real referential
  authority for a signed event log with none loses the `authored_*` reserved-namespace
  receipt scheme, DRI ownership edges, and multi-company isolation. Keypairs are worth
  adopting as a *credential format the principal registry issues and verifies* — not as
  a replacement for the registry.
- **A second `tools.call()` bridge**, in any language, without §4's justification.

## 7. Open questions for the DRI

- Does the human seat land in AgentChat (already shipping) or in a new surface? This doc
  assumes AgentChat.
- Is git/forge-in-the-room in scope? Substantial machinery already exists —
  `vcs_broker.rs` (12,188), `workspace_clone.rs`, `governed_diff_review.rs`, review
  delivery/manifest/annotation stores — so "branch as channel" is closer than a forge
  build implies, but repo *hosting* is genuinely absent.
- Signature scheme and key custody for step 2 — unspecified here on purpose; it is the
  one real architecture decision in the sequence.
