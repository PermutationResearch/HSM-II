# Company OS runtime plan: 2026 source review

Reference date: 2026-08-30  
Scope: verify the named claims in the pasted runtime-plan commentary, then state what the evidence changes in Company OS ordering.  
Evidence rule: primary papers, owning protocol/source repositories, and the repository's pinned architecture audit. `VERIFIED` means the cited source directly supports the claim; `INFERENCE` means the recommendation follows from evidence but was not itself tested; `UNVERIFIED` means the collected sources do not establish it.

## Executive finding

The proposed direction is mostly right: make one runtime path authoritative; define durable resume as effect semantics rather than transcript persistence; test cancellation and isolation; measure harness overhead; and keep external interoperability behind an adapter. The strongest evidence also moves **compaction fidelity** and **tool-schema budget/deferred discovery** earlier.

The pasted text nevertheless overstates the maturity and generality of several results. The five named 2026 papers exist, and their headline figures are accurate, but most are new preprints or single-study results. They support building conformance tests and Company OS benchmarks; they do not establish an ecosystem-wide consensus or universal production law.

## Claim-by-claim verdict

| Claim in the pasted text | Verdict | What the primary source actually establishes |
|---|---|---|
| *Resume Means Resume* defines six properties: prefix continuation, effect exactly-once, fork determinism, checkpoint validity, consume-once, and recovery determinism. | **VERIFIED** | The paper states exactly those six properties and reports a TLA+/TLAPS-checked reference model.[R1] |
| At pinned releases, LangGraph re-executed durably recorded work after `SIGKILL`; CrewAI reran completed effect-bearing methods; no two of five frameworks shared a conformance profile. | **VERIFIED, bounded** | These are the paper's reported measurements for LangGraph 1.2.9, CrewAI 1.15.2, LlamaIndex Workflows 2.22.2, pydantic-graph 1.107.1, and AutoGen AgentChat 0.7.5. The authors explicitly do **not** claim ecosystem prevalence or completeness.[R1] |
| Concurrent resume needs consume-once protection. | **VERIFIED as a measured failure mode; INFERENCE as Company OS design** | The paper reports concurrent delivery causing each of `k` resumptions to fire the gated effect, including cross-host duplication. A Company OS claim token or compare-and-set gate is a justified design response, but must be validated in this runtime.[R1] |
| *AgentRewind* says recovery must align agent context and environment state. | **VERIFIED** | AgentRewind records aligned checkpoints of agent context and a controlled environment, and evaluates rewind/resume on long-horizon engineering tasks.[R2] |
| Therefore every Company OS session must persist a git/worktree fingerprint. | **INFERENCE** | The paper supports paired context/environment checkpoints, not one universal git representation. Git HEAD, dirty-path digest, worktree ID, or a snapshot locator are implementation choices that Company OS must test.[R2] |
| *The Harness Effect* measured −38% tokens, −41% cost, and −44% median wall clock with models held constant. | **VERIFIED, narrow** | A Writer-authored study swapped the orchestration layer on 22 locked tasks and six models and reports those exact figures while quality moved 0.78→0.81.[R3] This is strong evidence to benchmark orchestration separately, not proof that all harness changes yield those savings. |
| Harness design is now an established field-wide result, and Pi beats heavier harnesses on cost per success. | **UNVERIFIED / overstated** | The collected evidence contains one controlled corporate study for the exact economics. No primary source collected here supports the Pi cost-per-success comparison. |
| *The Compaction Cliff* found Claude Code `/compact` retained 53% of safety rules after one round and 10% after five. | **VERIFIED, bounded** | The paper reports exactly this experiment on 20 production agent configurations using the Claude Code compaction prompt with Sonnet 4.6; it also reports its own typed retention method reaching 96% recall over five rounds.[R4] This is an independent study, not an Anthropic product guarantee. |
| Compaction therefore belongs in Company OS correctness testing, not only provider testing. | **INFERENCE, strong** | Safety/policy loss across repeated compaction directly threatens multi-day governance. Company OS should test preservation of policy, receipts, task anchors, and unresolved effects after one and five rounds.[R4] |
| Tool-schema compression overflows around 494 JSON schemas and remains operational beyond 800 compressed schemas. | **VERIFIED, experiment-specific** | With Claude Sonnet 4 at 200K context and synthetic tool sets, JSON overflow occurred at about 494 tools; TSCG fit at least 803. At 8K, 28 average 393-token JSON schemas already overflowed, while 44–50% compression restored RAG operation.[R5] |
| Sixty always-hot Company OS tools are already categorically in the danger zone. | **INFERENCE, not a verified threshold** | Risk depends on schema size, context window, history, and model. The source supports measuring the actual Company OS schema budget and using deferred discovery; it does not prove that 60 tools always fail.[R5] |
| Pi's winning baseline is exactly four built-in tools. | **CONTRADICTED for the current source snapshot** | Pi's current README describes a minimal/extensible philosophy but lists `read`, `bash`, `edit`, `write`, `grep`, `find`, and `ls` as built-ins (plus PowerShell on Windows), not four.[R6] The broader “small default surface” principle is supported; the count is stale or unsupported. |
| ACP already defines session creation/resume/cancel and is the right external control-plane shape. | **VERIFIED with an important limit** | ACP v1 defines `session/new`, optional `session/load`, optional `session/resume`, and cancellation; `cwd` and MCP server configuration are part of setup.[R7][R8] ACP does **not** by itself define Company OS effect exactly-once, ledger receipts, policy digest, principal authority, or environment rollback. |
| Codex and Claude already ship first-party ACP adapters. | **OVERSTATED / partly unresolved** | The ACP organization publishes a Claude Agent SDK adapter, but that is not evidence that Anthropic ships it as Claude Code's native protocol.[R9] The collected source showed the Zed `codex-acp` repository is archived, and did not establish a current first-party OpenAI Codex ACP implementation.[R10] Treat first-party Codex support as **UNVERIFIED**. |
| A2A is necessarily the wrong layer and MCP is only tools. | **PARTLY VERIFIED / partly design judgment** | ACP directly models editor/client↔agent sessions and embeds MCP server configuration, so ACP is the closer fit for an interactive harness adapter.[R7] The categorical A2A statement was not independently verified in this review. |
| Codex is the open reference for OS-level isolation; add TOCTOU, egress, secret-file, and cross-platform descendant-kill probes. | **RECOMMENDATION PLAUSIBLE; named research support unresolved** | The current HSM audit records source-visible sandboxing and explicitly says the production escape probe was skipped.[R11] No additional primary security paper was verified here. Keep the probes because they test Company OS risk, but do not present the pasted literature claim as established by this review. |

## Recommended Company OS ordering

### P0 — correctness before interoperability

1. **Finish one canonical execution authority and retire the legacy control loop.** One policy gate, journal/effect ledger, cancellation domain, and terminal grammar must govern AgentChat, workers, CLI, and adapters. This recommendation is primarily repo-derived: the pinned audit found the minimal Rust kernel sound but the shipping path still coupled to `EnhancedPersonalAgent`, eager tools, heuristic routing, and model-emitted JSON control flow.[R11]
2. **Specify and test a resume contract.** Persist a session cursor, policy/principal binding, effect ID plus arguments digest and disposition, compaction generation, and environment checkpoint locator. Test crash after effect/before receipt, crash after receipt, partial write, provider disconnect, restart, and two concurrent resumptions. The acceptance criterion is semantic continuation and consume-once—not “a JSON file exists.”[R1][R2]
3. **Keep cancellation and isolation probes alongside resume.** Prove descendant cleanup, incomplete-effect journaling, path/symlink escape refusal, secret non-readability, and real egress denial. The research support for the exact probe list is incomplete, but the current HSM audit also leaves the production boundary unprobed.[R11]

### P1 — context and harness economics

4. **Promote compaction/recall into a tested runtime module.** Run one- and five-round retention tests for policy text, refusal reasons, receipts, unresolved effects, artifact locators, and task intent. Keep large tool outputs addressable outside the prompt and recall them by stable ID. The paper verifies the loss mode; the exact Company OS retention policy remains to be designed.[R4]
5. **Measure the real schema budget before completing a 60-tool typed migration.** Typing every tool behind one policy/journal seam remains correct, but do not expose all definitions eagerly. Benchmark empty, deferred, and full surfaces on the intended hosted/local models at fixed context and quality budgets. Record schema, system, replay, and tool-result tokens separately.[R3][R5]
6. **Run the provider/model matrix, including compaction.** Cover tool-call parsing/retry, parallel calls, usage accounting, reasoning-item round-trip, long-trace compaction/recall, and model switching against the same journal grammar. The pasted text's exact cross-provider failure frequencies were not verified, so Company OS needs its own evidence.

### P2 — external adapter after internal semantics

7. **Make the external lane ACP-shaped, not ACP-owned.** Map ACP session lifecycle, cwd, permissions, updates, and cancellation to the canonical runtime, while placing Company OS principal/capability scope, policy digest, receipts, artifact locators, transcript ownership, and worktree/snapshot identity in versioned capabilities or metadata. Do not imply that ACP `session/resume` supplies exactly-once effects; that remains Company OS authority.[R1][R7][R8]

Defer additional built-in tools, UI breadth, and more integrations until P0/P1 gates are measured. This ordering preserves the pasted plan's core insight while avoiding two traps: treating very new single-paper measurements as universal laws, and letting protocol adoption outrun crash/effect semantics.

## Sources

- **[R1]** Sajjad Khan, “Resume Means Resume: A Machine-Checked Conformance Contract for Checkpoint, Interrupt, and Resume Semantics in Workflow Persistence Layers,” arXiv:2608.03836v3, 2026-08-08. <https://arxiv.org/abs/2608.03836>
- **[R2]** Yu Zhuang et al., “AgentRewind: Recoverable Execution for Long-Horizon LLM Agents,” arXiv:2608.14380v1, 2026-08-14. <https://arxiv.org/abs/2608.14380> and authors' code <https://github.com/Futuresis/replay-agent-recorder>
- **[R3]** Muayad Sayed Ali et al. (Writer, Inc.), “The Harness Effect: How Orchestration Design Sets the Token Economics of Enterprise Agentic AI,” arXiv:2607.06906v1, 2026-07-08. <https://arxiv.org/abs/2607.06906>
- **[R4]** Saber Zerhoudi, Jelena Mitrović, and Michael Granitzer, “The Compaction Cliff in Long-Running AI Agent Memory,” arXiv:2608.22752v1, 2026-08-24; author version of CIKM 2026. <https://arxiv.org/abs/2608.22752>
- **[R5]** Furkan Sakizli, “Tool-Schema Compression Enables Agentic RAG Under Constrained Context Budgets,” arXiv:2605.26165v1, 2026-05-24. <https://arxiv.org/abs/2605.26165>
- **[R6]** Pi coding-agent README, owning source repository (accessed 2026-08-30). <https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/README.md>
- **[R7]** Agent Client Protocol, “Session Setup,” owning specification repository (accessed 2026-08-30). <https://github.com/agentclientprotocol/agent-client-protocol/blob/main/docs/protocol/v1/session-setup.mdx>
- **[R8]** Agent Client Protocol, “Cancellation,” owning specification repository (accessed 2026-08-30). <https://github.com/agentclientprotocol/agent-client-protocol/blob/main/docs/protocol/v1/cancellation.mdx>
- **[R9]** Agent Client Protocol organization, “ACP adapter for the Claude Agent SDK” (accessed 2026-08-30). <https://github.com/agentclientprotocol/claude-agent-acp>
- **[R10]** Zed Industries, archived `codex-acp` repository metadata (accessed 2026-08-30). <https://github.com/zed-industries/codex-acp>
- **[R11]** HSM-II pinned local source audit, 2026-08-30. [hsm-ii-agent-runtime-architecture-fitness-audit-2026-08-30.md](./hsm-ii-agent-runtime-architecture-fitness-audit-2026-08-30.md)

## Limitations

This was a focused verification, not a systematic literature review. The paper results were checked from their primary texts, but their artifacts were not rerun. Repository links were inspected at their current default branches rather than pinned commits. Security/TOCTOU literature, A2A's exact scope, “addressable logs/ARC/CompactBench,” provider reasoning-item failure rates, and first-party OpenAI Codex ACP support remain unresolved and should not be stated as verified.
