# Research synthesis: architecture for a multi-surface agent OS

Date: 2026-09-03
Scope: How research literature informs a system combining CLI, SDK, API, ACP, MCP, A2A, Company Console, connectors, workers, memory, workflows, governance, evaluation, and copy-on-write workspaces.

## Executive conclusion

The literature points toward a **governed agent operating system** or **agent control plane**, not a monolithic agent framework. The stable center should be a small, provider-neutral runtime kernel that owns lifecycle, scheduling, context, capabilities, cancellation, and terminal outcomes. CLI, SDK, API, ACP, MCP, A2A, UI, voice, and connector integrations should terminate in thin adapters around that kernel.

The most important design rule is **one lifecycle and settlement authority**. Multiple protocols and clients are useful; multiple independent notions of task completion, permissions, memory truth, or side-effect success are dangerous.

No paper validates the entire production stack end to end. The recommendations below are a synthesis of results from agent-runtime, tool-use, multi-agent, safety, and evaluation research, with engineering conclusions clearly separated from reported findings.

## The architecture the papers imply

```text
Clients and protocols
  Console/Web | CLI | SDK | API | ACP | MCP | A2A | voice | webhooks
                              |
                    authenticated admission
              identity | capabilities | policy | budgets
                              |
                    one durable runtime kernel
       scheduler | session lifecycle | context | cancellation
       event stream | idempotency | recovery | terminal outcome
                              |
                 orchestrator + specialized workers
      tools | connectors | browser | code | VCS/CoW | external agents
                              |
                    verification and settlement
       environment state | approvals | receipts | audit | spend
                              |
                  evaluation and governed learning
       replay | pass-k reliability | skill candidates | promotion gates
```

The protocols are edge concerns. The kernel should not know whether a prompt arrived through ACP, MCP, an HTTP API, or a desktop viewport. Conversely, an adapter should not be allowed to invent a second task lifecycle or claim success without the kernel’s settlement evidence.

## Findings from primary papers

### 1. Put resource management in a kernel

**AIOS: LLM Agent Operating System** separates agent applications from LLM and tool resources through an AIOS kernel. Its kernel includes scheduling, context management, memory management, storage management, a tool manager, and access control; its SDK exposes those services to applications. The paper reports up to 2.1x faster execution in its evaluated serving scenarios [1].

**Application:** Keep `RuntimeSession`, scheduling, cancellation, context admission, tool admission, and terminal-result ownership below the protocol adapters. Treat the SDK as a safe application interface to those services, not as a second orchestration runtime.

### 2. Make the action loop explicit and typed

**ReAct** finds value in interleaving reasoning and actions: observations update plans and help handle exceptions [2]. **Toolformer** frames tool use as deciding which API to call, when to call it, which arguments to pass, and how to incorporate the result [3].

**Application:** Expose narrow, typed tools with schemas, validation, bounded outputs, and explicit observations. The model may propose an action, but the admission layer must validate capability, arguments, policy, and current state before execution.

### 3. Use hierarchical memory, not a larger transcript

**MemGPT** uses OS-inspired virtual context management: active context is moved between memory tiers and external storage, with interrupts controlling context exchange [4]. **Voyager** combines an automatic curriculum, an executable skill library, execution-error feedback, and self-verification [5]. **Reflexion** shows that linguistic feedback stored in episodic memory can improve later trials without changing model weights [6].

**Application:** Separate working context, episodic run memory, semantic company memory, and procedural skill artifacts. Reflection should produce a candidate memory or skill artifact; a verifier and promotion policy should decide whether it becomes durable shared capability.

### 4. Use an orchestrator with task and progress ledgers

**Magentic-One** uses a lead Orchestrator, specialized agents, an outer task ledger, and an inner progress ledger. The Orchestrator plans, delegates, tracks progress, detects stalls, replans, and terminates under bounded attempts or time. The system resets agent contexts when the plan changes and supports modular agent replacement [7].

**Application:** Use a durable task ledger plus a shorter-lived progress projection. Keep specialized workers replaceable. Replanning, stall detection, retry limits, and termination must be explicit state transitions, not informal prompt behavior.

### 5. Design an agent-computer interface, not just a human interface

**SWE-agent** reports that a purpose-built agent-computer interface materially changes performance. Its file viewer, editor, search/navigation, linting, and context-management affordances outperform a shell-only interaction in its evaluated software-engineering setting [8]. **OpenHands** combines agent extensibility, command-line and browser interaction, sandboxed code execution, multi-agent coordination, and benchmark evaluation in one platform [9].

**Application:** ACP, Console, and CLI should be projections optimized for their consumers, while all map to the same typed runtime events. Give each worker a task-appropriate action vocabulary instead of exposing the entire raw operating system or an unbounded MCP catalog.

### 6. Evaluate state transitions, policy compliance, and repeated reliability

**ToolSandbox** evaluates stateful tools, implicit dependencies, on-policy conversation, and intermediate as well as final milestones. It identifies state dependency, canonicalization, and insufficient-information cases as difficult even for strong models [10].

**τ-bench** evaluates agents with domain APIs and policy guidelines by comparing final database state to an annotated goal state. It adds `pass^k` to measure reliability over repeated trials; its reported success was below 50% and retail `pass^8` below 25% for the evaluated function-calling agents [11].

**TheAgentCompany** evaluates workplace tasks spanning browsing, coding, program execution, and coworker communication. Its abstract reports that the strongest evaluated agent completed 30% of tasks autonomously, with long-horizon work remaining difficult [12]. **OSWorld** similarly reports a large gap between humans and agents on open-ended computer tasks, using execution-based evaluation in real desktop environments [13].

**Application:** A successful final message is not sufficient. Grade the resulting task/environment state, policy compliance, intermediate milestones, artifact identity, and side effects. Track single-run success, `pass^k`, cost, latency, recovery, and human intervention rate.

### 7. Treat tool output and external content as hostile input

**AgentDojo** models agents acting over untrusted data and includes realistic email, banking, and travel tasks. It reports that tool-returned content can hijack agents through prompt injection and that both task completion and defenses remain difficult [14]. **ToolEmu** uses an emulated tool environment and safety evaluator to probe high-stakes failures; its reported study found a substantial fraction of evaluated failures were valid real-world risks [15]. **InjecAgent** reports indirect-prompt-injection vulnerabilities in tool-integrated agents, including a 24% attack success rate for its ReAct-prompted GPT-4 setting [16].

**Application:** Separate instructions, data, observations, and tool results in the event model. Use least-privilege capabilities, provenance labels, isolation, confirmation for irreversible effects, and independent policy checks. CoW protects workspace state; it does not by itself protect credentials, outbound APIs, or the model from malicious instructions in retrieved content.

## Mapping to the current HSM-II shape

| Literature requirement | HSM-II-aligned architectural response |
|---|---|
| One kernel and resource manager | `hsm-agent-core` plus `RuntimeSession`; product and protocol callers remain adapters |
| Typed action interface | Native `ToolRegistry`, MCP bridge, schemas, policy admission, and bounded tool results |
| Durable task/progress state | Company OS task/run ledger, event stream, context recovery, receipts, and projections |
| Specialized workers | Native worker, external worker, coding/RLM lanes, browser and connector adapters |
| Safe execution environment | Executor/sandbox plus VCS broker and CoW workspace isolation |
| Interoperable edges | REST/OpenAPI, Python/TypeScript SDKs, ACP, MCP, A2A contracts, streaming transports |
| Human control | Approvals, governance events, spend limits, refusal receipts, and policy gates |
| State-based verification | Artifacts, diff review, snapshots, run settlement, eval packs, and replay evidence |
| Governed learning | Skill candidates, trace-to-skill promotion, evaluation, verifier review, and rollback |

The main architectural risk is surface proliferation creating duplicate authority. ACP, MCP, A2A, SDKs, and channel adapters should all map into the same admission, event, execution, and settlement contracts.

## Non-negotiable design rules

1. **One lifecycle owner.** Every accepted turn has one ordered event stream and one terminal outcome. Adapters cannot infer success from a partial stream or a provider message.
2. **Capabilities over ambient access.** A tool, connector, worker, and agent receive an explicit scoped capability with expiry, tenant binding, effect class, and budget.
3. **Data is not instruction.** Tool output, documents, email, web pages, and remote-agent messages are untrusted observations unless separately authorized as instructions.
4. **State is the authority.** Use database/environment/artifact state and policy checks to settle work; do not use the final natural-language answer as proof that an effect occurred.
5. **Idempotency and reconciliation are mandatory.** Network retries and process death make ambiguous outcomes normal. Every external effect needs a request identity, durable receipt, and a reconciliation path; “exactly once” should not be assumed from a client retry.
6. **Budgets are first-class.** Bound model calls, tool calls, tokens, wall time, concurrency, storage, network egress, and spend independently. Backpressure belongs in the kernel.
7. **Human gates protect irreversible effects.** Deletion, publication, money movement, privilege changes, external communication, and promotion need explicit policy and, where configured, human approval.
8. **Learning produces candidates.** Reflection, self-critique, and skill synthesis may create proposals, but promotion must be evaluated, attributable, reversible, and separately authorized.
9. **Evaluate the real composition.** Test the whole route—protocol, admission, worker, tool, state change, verification, and recovery—in realistic stateful environments, not only isolated prompt quality.

## Practical build order suggested by the literature

1. Stabilize the kernel/runtime and its event, cancellation, idempotency, and terminal contracts.
2. Put all clients and protocols behind that contract: Console, CLI, SDK, ACP, MCP, A2A, voice, and webhooks.
3. Make tool and connector capabilities typed, searchable, scoped, and policy-checked; keep the model-facing catalog small per task.
4. Make task/progress ledgers and recovery durable before expanding multi-agent workflow patterns.
5. Add sandboxed workers and CoW/VCS publication with explicit effect receipts and reconciliation.
6. Build state-based evaluation packs, repeated-trial reliability, prompt-injection tests, and realistic workplace/computer-use scenarios.
7. Add governed skill promotion and self-improvement only after replay, rollback, and independent verification are reliable.

## Bottom line

Research supports describing this as a **multi-surface, governed agent operating system**: a durable kernel/control plane with specialized workers and a broad adapter perimeter. It does not support claiming that the collection of protocols itself creates reliable autonomy. The differentiator has to be the hidden middle—admission, durable state, isolation, verification, reconciliation, and learning governance—not the number of interfaces exposed at the edge.

## References

1. K. Mei et al., “AIOS: LLM Agent Operating System,” arXiv:2403.16971, 2024. [arXiv](https://arxiv.org/abs/2403.16971).
2. S. Yao et al., “ReAct: Synergizing Reasoning and Acting in Language Models,” arXiv:2210.03629, 2022. [arXiv](https://arxiv.org/abs/2210.03629).
3. T. Schick et al., “Toolformer: Language Models Can Teach Themselves to Use Tools,” arXiv:2302.04761, 2023. [arXiv](https://arxiv.org/abs/2302.04761).
4. C. Packer et al., “MemGPT: Towards LLMs as Operating Systems,” arXiv:2310.08560, 2023. [arXiv](https://arxiv.org/abs/2310.08560).
5. G. Wang et al., “Voyager: An Open-Ended Embodied Agent with Large Language Models,” arXiv:2305.16291, 2023. [arXiv](https://arxiv.org/abs/2305.16291).
6. N. Shinn et al., “Reflexion: Language Agents with Verbal Reinforcement Learning,” arXiv:2303.11366, 2023. [arXiv](https://arxiv.org/abs/2303.11366).
7. A. Fourney et al., “Magentic-One: A Generalist Multi-Agent System for Solving Complex Tasks,” arXiv:2411.04468, 2024. [arXiv](https://arxiv.org/abs/2411.04468).
8. J. Yang et al., “SWE-agent: Agent-Computer Interfaces Enable Automated Software Engineering,” arXiv:2405.15793, 2024. [arXiv](https://arxiv.org/abs/2405.15793).
9. X. Wang et al., “OpenHands: An Open Platform for AI Software Developers as Generalist Agents,” arXiv:2407.16741, 2024. [arXiv](https://arxiv.org/abs/2407.16741).
10. J. Lu et al., “ToolSandbox: A Stateful, Conversational, Interactive Evaluation Benchmark for LLM Tool Use Capabilities,” arXiv:2408.04682, 2024. [arXiv](https://arxiv.org/abs/2408.04682).
11. S. Yao et al., “τ-bench: A Benchmark for Tool-Agent-User Interaction in Real-World Domains,” arXiv:2406.12045, 2024. [arXiv](https://arxiv.org/abs/2406.12045).
12. F. F. Xu et al., “TheAgentCompany: Benchmarking LLM Agents on Consequential Real World Tasks,” arXiv:2412.14161, 2024. [arXiv](https://arxiv.org/abs/2412.14161).
13. T. Xie et al., “OSWorld: Benchmarking Multimodal Agents for Open-Ended Tasks in Real Computer Environments,” arXiv:2404.07972, 2024. [arXiv](https://arxiv.org/abs/2404.07972).
14. E. Debenedetti et al., “AgentDojo: A Dynamic Environment to Evaluate Prompt Injection Attacks and Defenses for LLM Agents,” arXiv:2406.13352, 2024. [arXiv](https://arxiv.org/abs/2406.13352).
15. Y. Ruan et al., “Identifying the Risks of LM Agents with an LM-Emulated Sandbox,” arXiv:2309.15817, 2023. [arXiv](https://arxiv.org/abs/2309.15817).
16. Q. Zhan et al., “InjecAgent: Benchmarking Indirect Prompt Injections in Tool-Integrated Large Language Model Agents,” arXiv:2403.02691, 2024. [arXiv](https://arxiv.org/abs/2403.02691).

## Verification limits

Paper titles, identifiers, dates, and abstracts were checked against the corresponding arXiv records on 2026-09-03. Selected design sections were checked through the ar5iv HTML render for AIOS, Magentic-One, ToolSandbox, and SWE-agent. Numerical results are reported as stated in the cited abstracts or paper text; this note is a literature synthesis, not a new benchmark or a claim that every cited mechanism is production-ready.
