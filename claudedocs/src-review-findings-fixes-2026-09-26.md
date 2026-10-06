# src review findings: fixes (2026-09-26)

Branch `fix/src-review-findings`, worktree `.claude/worktrees/src-review-findings`, base `3632ef64`.
Source list: the unverified findings from the paused src line-by-line review (`claudedocs/src-line-review/`).
Every finding was re-checked against HEAD before any change.

## Verification status

| Check | Result |
|---|---|
| Root `cargo check` / `cargo test` | **NOT RUN.** Disk had 1.7 GiB free; a worktree root check costs ~3 GiB. Nothing on this branch has been compiled by cargo. |
| Scratch `rustc --test` on verbatim copies of pure helpers | Run, red on old code, green on new: fence escaping, secret-key matcher, UTF-8 truncation (4 files), chunker/HIL-eval loops, replay outcome, skill trust, onboarding safety mode, issuance claims, network detection, sk- marker, failure redaction, write resolver, embeddings space check, verifier/retry parsing, autocontext gate, region gate, cxo threshold, run_steer generation, risk gate. |
| Console `node --test scripts/prompt-data-fence.test.mjs` | 7/7 pass; new test fails against the HEAD implementation (6/7). |
| `bash scripts/agent-red-squigglies.sh` | PASS |
| `#[sqlx::test]` / `#[tokio::test]` additions (~25) | Written, **not executed** (no Postgres run; root test build does not fit this machine). Needs CI (`postgres-sacred-loops`). |
| rustfmt | Clean on every touched file except drift that already existed at HEAD (`http_tasks.rs:494`, `memory_engine.rs:1121`). |

## Findings

Verdicts: CONFIRMED (fixed), PARTIAL, NOT REPRODUCED, DECISION (confirmed, no code change — needs an owner decision).

### Authorization and tenant isolation
- `admission_control.rs:1135`, `http_governance.rs:262` — CONFIRMED. Added `AND adapter_type IS NULL`. ~20 more sites elsewhere lack it (follow-up task chip).
- `mcp_registry.rs:887` — CONFIRMED. `list_registry` now requires `require_company_read_principal`.
- `pack_registry.rs:301,:937`, `snapshot_service.rs:287`, `store_promotion.rs:619` — CONFIRMED. Read principal required on each HTTP handler (in-process `*_inner` NIF surface unchanged).
- `runtime_policy_deltas.rs:478` — CONFIRMED. Review rejects proposer == reviewer (same rule as verify / trace-router).
- `http_tasks.rs:2449` — CONFIRMED. Subtree fence also applied to `checked_out_by`.
- `http_onboarding.rs:511` — CONFIRMED. Fails closed: onboarding can no longer install `auto` for any action type; automation goes through the governed policy-rule route.
- `company_skills.rs:148` — CONFIRMED. `sha256-attestation` no longer reaches `trusted`; only ed25519 from `HSM_COMPANY_SKILL_TRUSTED_SIGNERS`. **Note:** that variable is set nowhere in the repo, so skill enablement via this route is now unavailable until an operator configures signers.
- `run_capability_actions.rs:804` — CONFIRMED. Compares `native_tools`, `budget_monthly_cents`, `guardrail_contract_digest`.
- `promotion_registry.rs:172` — DECISION. `company_eval_runs` has no snapshot-binding column; options: (A, recommended) migration adding held-out snapshot ids stamped by the evaluator; (B) require only run-after-experiment (partial).
- `coding_worker_runtime.rs:2813` — DECISION. Moving the journal doesn't help (the in-sandbox runner writes it). Options: (A, recommended) executor-attested evidence (per-attempt secret/MAC from the out-of-sandbox executor service); (B) stop counting journal records as verified.
- `run_story.rs:596,:740` — CONFIRMED. Masking keyed on the branch run's own status.
- `agent_transport_adapter.rs:1206` + console twin `prompt-data-fence.ts` — CONFIRMED. Adjacent `<` pairs are split, so no `<<<` run of any length survives; a lone `<` is untouched.
- `hsm_creds.rs:321` — CONFIRMED. JSON imports have `secret` fields redacted.
- `hsm_diagnostic.rs:21` — CONFIRMED. Redacts `*DATABASE_URL*`, `*_PASS`, `*PASSPHRASE*`, `*DSN*`.

### Agent sandbox (`coder_assistant/tools.rs`)
- `:191` Observe mode — CONFIRMED. Refuses write/edit/bash.
- `:1603` symlink escape — CONFIRMED. Deepest existing prefix is canonicalized; escaping or dangling links refused. Residual TOCTOU (link swapped after resolution) not covered.
- `:1810` network block — CONFIRMED. Case-insensitive URLs, `/dev/tcp`, network clients in command position, scp/rsync remotes, git remote verbs; unparseable targets fail closed in allowlist mode. **Still a string heuristic, not a sandbox** (no interpreter sockets, indirection, implicit fetchers); only macOS `sandbox-exec` actually denies sockets.
- `:1439` failed-command redaction — CONFIRMED.
- `:144` `sk-` marker — CONFIRMED. Token-boundary match.
- `:563` synthetic evidence — CONFIRMED. Evidence comes from the executor's audit log. **Behavior change:** the first write/edit/bash of a session is refused until a read/grep/find/ls has succeeded. Alternative: drop the evidence term.
- `ouroboros_gate.rs:138` ReviewRequired — PARTIAL. Under the default config ReviewRequired only arises for SelfModification, which always convenes the council, and council approval *is* the required review. Latent gap for non-default configs fixed at the root in `phase2_risk_gate.rs` (ReviewRequired always sets `council_required`). An "Allow-only" fix was rejected: it made non-creator self-modification permanently unapprovable.
- `plugin_lifecycle.rs:181` — CONFIRMED. Checksum over canonical JSON with `checksum_sha256` removed (`manifest_checksum_sha256`).

### Silent data loss and false success
- `agent_runs.rs:2728`, `context_map_promotion.rs:291` — CONFIRMED. INSERT errors propagate.
- `hypergraphd.rs:157` — CONFIRMED. Unreadable world file is renamed to `*.corrupt-<ts>` before starting fresh.
- `schema_catalog.rs:964` — CONFIRMED. Non-text columns decoded by Postgres type (numeric as string).
- `human_access/mod.rs:758` — CONFIRMED. Unknown company returns 404, no pending event.
- `state_first_runtime/mod.rs:318` — PARTIAL. The governance refusal receipt was always written; the settlement insert is a no-op on a conflict either way. The receipt now carries `turn_id`. Test added.
- `agent_channel.rs:1397` — DECISION (no change). Confirmed, but the agent's fix (withhold everything behind a pending delayed message) was reverted: `deliver_at` is unbounded, so one far-future message would freeze the channel for all cursor readers. Options: (A) server-returned `next_after_seq` that never passes the lowest pending delayed sequence, clients dedupe by id; (B) cap `deliver_at` and accept bounded head-of-line blocking; (C) per-reader delivery state.
- `model_gateway.rs:813` — PARTIAL. Spend logging now retries (5 attempts, backoff) and returns an awaitable handle. The spend-cap race is **not** fixed: the proposed row lock released before any cost exists, so it closed nothing and added FK-lock contention on `companies`; reverted. A real fix needs a spend reservation at admission. Retries can double-record on an ambiguous commit (over-counts, the safe direction for caps).
- `autocontext/agent_loop.rs:479` — CONFIRMED. Re-validation carries forward stats.

### Crashes, hangs, wedges
- `auth.rs:514` / `teamd.rs:92` — CONFIRMED. No nested `block_on`. **Behavior change:** teamd now refuses to start if `api_keys.json` fails to load (was: start empty, then overwrite every tenant's keys).
- `hsm_hil_eval.rs:310`, `memory_engine.rs:510`, `personal_agent.rs:779` — CONFIRMED. Loops always advance / exit on EOF.
- `company_ralph.rs:149`, `memory_summaries.rs:14,:42`, `paperclip_import.rs:583`, `expression_pack.rs:133` — CONFIRMED. Char-boundary-safe; expression_pack off-by-one fixed.
- `company_ralph.rs` `extract_inline` (follow-up) — CONFIRMED. The `REASON:` offset was found in `line.to_uppercase()` and used to slice `line`. `ΐ` before the label panicked (`byte index 22 is out of bounds`) or cut off the start of the reason. `ﬁ`/`ı` put the label's `:` into the reason. `ß` is harmless (2 bytes → `SS`, also 2 bytes). Labels are now matched ASCII-case-insensitively on `line`'s own bytes. The next-line `REASON:`/`FEEDBACK:` strips use the same helper; they could not panic before. Scratch `rustc --test` on the extracted real functions: 8/8 green; 2 new tests red on HEAD.
- `code_mode_driver.rs:472,:501` — CONFIRMED. Argument checked before persisting; checkpoint rolled back when dispatch fails.
- `agents.rs:2000,:2011` — CONFIRMED. Decoded as `Option<String>` (explicit turbofish).

### Logic
- `agent_core/transport.rs:75` — CONFIRMED. Tool-call ids are UUIDs.
- `autocontext/mod.rs:399` (and `find_playbooks`) — CONFIRMED. Boost only applies to relevant items.
- `hsm_longmemeval_agent_chat.rs:761,:868,:548` — CONFIRMED. Exact verdict prefix; retry classification walks the error chain.
- `company_resilience/detector.rs:433` — CONFIRMED. Discovery via `companies` (no RLS), per-company work stays tenant-scoped.
- `run_execution_events.rs:259` — CONFIRMED. Parent is the previous event's `event_id`.
- `review_maps.rs:96` — NOT REPRODUCED. Mirrors a deliberate fail-closed SQL invariant (`20260803200000__review_delivery_batches.sql:1112`).
- `region_promotion_gate.rs:81` — CONFIRMED. Compares p99 growth.
- `run_steer.rs:205` — CONFIRMED. `cancel_queued` bumps a generation; `SteerReceiver` discards older input. Sentinel constant and the worker's dead sentinel branch removed.
- `cxo_insights.rs:555` — CONFIRMED. 5% relative drift threshold (matches the repo's material-change fraction).
- `http_companies.rs:3998` — CONFIRMED. Time-to-first-value from one task's own span.
- `paperclip_parity.rs:1658` — CONFIRMED. Sorted on typed timestamps.
- `personal_agent.rs:2074` — CONFIRMED. `/model qwen3.5` now selects `qwen3.5:35b-a3b` (was `qwen3.5-9b-q4km` under a 35B label) and `/model qwen` selects `qwen3:8b` (was `qwen3-8b`, not an Ollama tag), via shared consts and a pure `model_switch_target`; tags checked on ollama.com/library. Two tests red→green in a scratch rustc harness only.
- `ollama_client.rs` / `host_model_binding.rs` Ollama cloud tags (follow-up) — CONFIRMED. `-cloud`/`:cloud` tags (TUI default `qwen3-coder:480b-cloud`) were sent to OpenRouter verbatim, and OpenRouter has no such ids. First applied session beautiful-mayer's routing patch (`cloud_wire_model_id`): a tag stays on the local Ollama daemon unless `CLOUD_MODEL_ID` translates it (unbound) or an `openrouter` binding owns it. Then `company_adopted_fallback` labels these tags provider `ollama` instead of `openrouter`. That label had sent company-adopted tags to OpenRouter from both the native client and `agent_transport_adapter::from_company_gateway`. The tag match now precedes the `gpt-` prefix guess, so `gpt-oss:120b-cloud` is not labelled `openai`; `:free` stays `openrouter`. `try_cloud_chat_env` (Ralph's OpenRouter-first path) declines a tag through the pure `env_cloud_chat_model_id`. **Behavior change:** that path now also strips `openrouter/<vendor>/` from overrides such as `RALPH_OPENROUTER_MODEL`, like every other cloud call. `validate_host_model_binding` is unchanged. Scratch cargo harness: the real `host_model_binding.rs` via `#[path]` plus `ollama_client.rs` items extracted by name, 23/23 green. The 3 new tests failed before the fix. The `try_cloud_chat_env` / `get_cloud_config` wiring was not compiled.

### Claimed but not delivered
- `api/mod.rs:1032` `council_propose` — CONFIRMED. Runs the council in-process (no LLM mode), records the decision, returns it. No console consumer.
- `cass/embedding.rs:138` — CONFIRMED. Hash vectors labelled `cass-lexical-hash-v1` and stay the default; real embeddings opt-in via `HSM_CASS_SEMANTIC_EMBEDDINGS=1`; cross-space similarity is 0. Same placeholder exists in `llm/engine.rs:48`, `navigation/search.rs:253`, `navigation/indexer.rs:388`, `prolog_embedding_bridge.rs:321`.
- `extension_rollout.rs:519`, `extension_provider_authority.rs:301`, `mcp_lifecycle.rs:130` — DECISION (docs only). No production code mints extension capability tokens at all, so live extension dispatch always refuses; the gates are dormant, not bypassed. Recommendation: put `extension_trust::mint_capability_token` under `cfg(test)` now; wire rollout + provider authority when a token issuer is built; per-company MCP connector host for `mcp_lifecycle`.

## Out-of-scope follow-ups surfaced
- ~20 owner/admin checks missing `adapter_type IS NULL` (task chip created).
- `/model claude|gpt|kimi` cloud routing gap in `ollama_client.rs` (task chip).
- ~~`company_ralph::extract_inline` case-folding byte index~~ — fixed (see Crashes).
- DECISION: `validate_host_model_binding`'s `openrouter` arm still accepts `-cloud`/`:cloud` tags (`cloud_named`), so a host-selected `openrouter` binding for a tag still reaches OpenRouter and fails. Kept because checks are to be preserved; tightening it changes the receipt/provider contract.
- DECISION: its `ollama` arm refuses any `gpt-` model as cloud-like, so the native client refuses `gpt-oss:120b-cloud` (and a local `gpt-oss:20b`) even with provider `ollama`, while `agent_transport_adapter` serves it from the daemon.
- Unauthenticated reads also in `http_governance` (`list_governance`, `list_policy_rules`), several admission GET routes, `connectors.rs get_connector_catalog`.
