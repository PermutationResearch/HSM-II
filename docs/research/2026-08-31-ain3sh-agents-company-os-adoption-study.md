# `ain3sh/.agents` → Company OS adoption study

Date: 2026-08-31
Source: <https://github.com/ain3sh/.agents>
Pinned source commit: [`b89d502cda076d88fce1ac09ca072e7d82b04feb`](https://github.com/ain3sh/.agents/commit/b89d502cda076d88fce1ac09ca072e7d82b04feb)
Study method: temporary local clone, source and configuration inspection, and comparison with the current Company OS documentation and runtime seams. No upstream code was copied and no runtime behavior was changed.

## Executive decision

`ain3sh/.agents` is a thoughtful personal agent-harness repository, not a Company OS architecture. Its strongest ideas are small, composable controls around a coding-agent session:

1. one canonical foreground validator runner;
2. explicit context packets for handoff and pickup;
3. structured lifecycle-hook inputs, outputs, and instruction injection;
4. session-end artifact capture and stale-workspace cleanup; and
5. procedure-oriented harness optimization and verification checklists.

Company OS already owns the harder product concerns that this repository leaves to local files and shell conventions: tenant and principal authority, task/run identity, append-only receipts, approvals, budgets, context policy, provider execution, cancellation, checkpoints, replay, worktree leases, and promotion gates. The correct adoption strategy is therefore to adapt the upstream ergonomics onto existing Company OS contracts, not to install `.agents` as a second runtime or filesystem ledger.

Recommended priority:

- **Do now:** a typed, receipt-backed validator invocation; a first-class context-packet projection over task/run/session state; and a machine-readable verification/evidence packet.
- **Pilot:** bounded post-tool instruction rules, long-prompt conflict analysis, and a VCS-broker-backed worktree environment verifier/reseed flow.
- **Defer or reject:** personal prompt/SOUL files, Factory/Droid registration, the local model proxy, OAuth-token shell helpers, and wholesale import of the 61-skill corpus.

## 1. What the upstream repository contains

The pinned tree contains four layers:

| Layer | Observed contents | Interpretation |
| --- | --- | --- |
| Repository policy | Root [`AGENTS.md`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/AGENTS.md) and [`.agents/AGENTS.md`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/.agents/AGENTS.md) | Human/agent instructions, conventions, and local workflow policy |
| Harness integration | [`configs/droid.toml`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/configs/droid.toml), typed hook utilities, event-specific Python hooks | Factory Droid/Claude-compatible lifecycle integration |
| Workflow assets | [`commands/`](https://github.com/ain3sh/.agents/tree/b89d502cda076d88fce1ac09ca072e7d82b04feb/commands), [`scripts/run-check`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/scripts/run-check), statusline and workspace helpers | Slash-command workflows, check execution, status display, and local workspace management |
| Skill corpus | [`skills/`](https://github.com/ain3sh/.agents/tree/b89d502cda076d88fce1ac09ca072e7d82b04feb/skills) | 61 reusable skill packages, mostly personal or domain-specific |

The concrete inventory is:

- **61 skill packages:** `ast-grep`, `caveman`, `cli-creator`, `code2paper`, `consolidate-test-suites`, `create-agent-plugins`, `create-ios-apps`, `design-doc`, `dsx`, `elixir`, `excalidraw`, `frontend-design`, `generate-image`, `git-advanced`, `grill-me`, `harness-optimization`, `linear-cli`, `lolbin-audit`, `manim-video`, `ml-evaluation`, `ml-research`, `ml-training`, `motion-polish`, `notion-cli`, `open-pr`, `opentui`, `organize-file`, `paper2code`, `paperclip`, `patch-coherence`, `plannotator-compound`, `plannotator-setup-goal`, `plannotator-visual-explainer`, `pliny-jailbreak-llms`, `pr-context`, `pr-description`, `pretext`, `prompting-gemini`, `quality-ship`, `react-doctor`, `react-patterns`, `record-wayland-desktop`, `repo-conventions`, `retrospective`, `review-pr`, `root-cause-analysis`, `single-canon`, `slack-cli`, `split-pr`, `stack-cli`, `step-through`, `structural-review`, `sync-target`, `ticket-branch`, `typst`, `update-skill`, `vicinae-todo`, `voice`, `vscode-workspace`, `worktree-setup`, and `zoom-out`.
- **Four workflow commands:** [`address-review.md`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/commands/address-review.md), [`explain-diff.md`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/commands/explain-diff.md), [`implement.md`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/commands/implement.md), and [`post-review.md`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/commands/post-review.md).
- **30 hook/config utility files:** typed hook I/O and config helpers, session-start environment and instruction loading, pre-tool policy/check/commit/tirith/RTK/workspace guards, post-tool instruction injection, pre-compaction instructions, prompt-conflict detection, session-end artifact/workspace cleanup, and statusline/debug utilities. The upstream hook inventory and operating model are summarized in [`hooks/README.md`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/hooks/README.md).
- **Model-proxy files:** [`model-proxy/`](https://github.com/ain3sh/.agents/tree/b89d502cda076d88fce1ac09ca072e7d82b04feb/model-proxy), a local routing/lifecycle convenience layer rather than a governed model authority.

## 2. Architecture and useful upstream patterns

### 2.1 Lifecycle hooks are small policy adapters

The upstream hook system groups behavior by lifecycle event and emits typed hook decisions or additional context. `SessionStart` can load environment values and conditional instruction files; `PreToolUse` can deny unsafe or non-canonical commands; `PostToolUse` can select instruction fragments based on tool name and bounded output fields; `PreCompact` supplies compaction guidance; `UserPromptSubmit` can block a prompt; and `SessionEnd` stores a small artifact tail and retires workspaces. See the event inventory and failure behavior in [`hooks/README.md`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/hooks/README.md#L7-L43) and the hook registration in [`configs/droid.toml`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/configs/droid.toml#L1-L210).

The important design lesson is the separation between:

- event parsing and typed input/output;
- matching/configuration;
- static instruction content; and
- the harness-specific adapter that turns a decision into a hook response.

The limitation for Company OS is that an upstream hook is a local process decision. It is not authoritative until Company OS revalidates tenant, task, run, lease, capability, budget, approval, and current policy state.

### 2.2 `run-check` creates a single observable validation grammar

[`check_guard.py`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/hooks/pre_tool_use/check_guard.py#L1-L14) rejects direct validator commands and requires the canonical foreground shape:

```text
~/.agents/scripts/run-check <label> [--cwd <directory>] [--env KEY=VALUE]... -- <validator argv...>
```

The wrapper in [`scripts/run-check`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/scripts/run-check#L1-L19) creates bounded logs, mirrors live output, starts a new process group, forwards termination signals, waits for cleanup, and returns the validator’s exit status. The guard also refuses shell composition, redirects, background execution, and non-canonical runner paths ([`check_guard.py`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/hooks/pre_tool_use/check_guard.py#L185-L214)).

This is valuable because a check becomes an attributable event with one command shape, one log location, one exit code, and clear cancellation semantics. It is not sufficient as-is: the upstream log is local, labels are user-controlled, and there is no tenant-bound evidence receipt or validation claim reuse.

### 2.3 Context packets make handoff explicit

The upstream handoff proposal defines a project-local `.agent/context/` root containing packets, loops, session indexes, and relevant-file indexes. A packet carries identity, intent, context, constraints, decisions, confirmed and suggested files, a drafted next prompt, validators, and open questions. `/handoff` writes the packet and `/pickup` renders from it without silently mutating it. See the pinned proposal’s schema and command semantics in [`2026-01-02-unify-handoff-pickup-loops-via-project-local-context-packets.md`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/2026-01-02-unify-handoff-pickup-loops-via-project-local-context-packets.md#L1-L145).

This is the upstream repository’s clearest product idea. It makes “what the next agent needs” explicit instead of relying on a transcript, and it distinguishes curated files from automatically suggested files. However, the pinned tree contains the design proposal rather than a complete packet/loop implementation. It should therefore be treated as a useful schema and UX concept, not as proven runtime behavior.

### 2.4 Structured post-tool instructions reduce prompt drift

The post-tool instruction hook matches tool name and selected output fields, then renders bounded instruction files into additional context ([`hooks/post_tool_use/instructions.py`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/hooks/post_tool_use/instructions.py#L1-L40)). The TOML rules demonstrate exact output matching for events such as review/spec approval ([`configs/droid.toml`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/configs/droid.toml#L110-L173)). This can turn a tool result into a deterministic next-step reminder without putting all procedure text into the base prompt.

The danger is instruction injection or accidental authority escalation. Matching must be schema-aware, fields must be bounded and allowlisted, and injected content must remain guidance unless it passes the normal Company OS policy boundary.

### 2.5 Long-prompt conflict analysis is a useful attended-mode guard

[`conflict_guard.py`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/hooks/user_prompt_submit/conflict_guard.py#L1-L9) counts tokens, stores prompts above a threshold, and directs the operator to a short conflict-analysis command. The stored filename includes a timestamp, session prefix, and prompt digest ([`conflict_guard.py`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/hooks/user_prompt_submit/conflict_guard.py#L110-L142)).

The technique is appropriate for an attended Console warning or a preflight review, but not as an unconditional production block: long prompts can be legitimate, the filesystem copy can contain secrets, and “conflict analysis” must not become an unreviewed authority to rewrite user intent.

### 2.6 Session artifact capture and workspace cleanup are operationally practical

The session-end hook stores a bounded tail and current todo snapshot ([`store_artifacts.py`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/hooks/session_end/store_artifacts.py#L1-L12)), while the workspace hooks reap dead processes, stale sockets, and idle workspaces. The configuration explicitly distinguishes session-owned cleanup from global cleanup and documents fail-open behavior ([`configs/droid.toml`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/configs/droid.toml#L198-L210)).

Company OS should expose the same human-friendly projection, but the source of truth must remain the run/session ledger and VCS broker rather than a best-effort local tail.

### 2.7 Harness optimization is a procedure, not a new runtime

The [`harness-optimization` skill](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/skills/harness-optimization/SKILL.md) and its procedure reference emphasize measuring the harness, identifying repeated failure modes, and validating changes with a matrix rather than trusting anecdotal quality. The related [`quality-ship`](https://github.com/ain3sh/.agents/tree/b89d502cda076d88fce1ac09ca072e7d82b04feb/skills/quality-ship), [`root-cause-analysis`](https://github.com/ain3sh/.agents/tree/b89d502cda076d88fce1ac09ca072e7d82b04feb/skills/root-cause-analysis), [`single-canon`](https://github.com/ain3sh/.agents/tree/b89d502cda076d88fce1ac09ca072e7d82b04feb/skills/single-canon), and [`step-through`](https://github.com/ain3sh/.agents/tree/b89d502cda076d88fce1ac09ca072e7d82b04feb/skills/step-through) packages reinforce this operating discipline.

This aligns well with Company OS’s existing eval, trace, promotion, and post-edit drift gates. The transferable unit is the evidence/checklist format, not the exact wording of the skills.

## 3. Company OS parity and gap matrix

| Upstream concept | Company OS status | Assessment |
| --- | --- | --- |
| Event-oriented lifecycle hooks | **Already covered, with stronger authority** by [`src/company_os/agent_hooks.rs`](../../src/company_os/agent_hooks.rs) | Company OS validates bounded effect metadata, tenant/task identity, active leases, approvals, and writes governed admission/refusal/tool receipts. Add adapters only where a real harness lacks the seam. |
| Canonical validator command | **Useful gap** | [`src/company_os/validation_broker.rs`](../../src/company_os/validation_broker.rs) already has claims, leases, fingerprints, attempts, reusable proof, and receipts. It needs a single typed process-invocation contract that carries exact argv/cwd/environment policy, streaming output, process-group cancellation, exit status, and evidence linkage. |
| Handoff/context packet | **Partial / useful gap** | Task `context_notes`, `llm-context`, workspace pointers, memory, run/session projections, and checkpoint/resume exist. There is no single named packet that materializes intent, constraints, decisions, file sets, validators, and next prompt as one versioned artifact. |
| Context budgeting and compaction guidance | **Already covered** by [`src/company_os/context_policy.rs`](../../src/company_os/context_policy.rs), [`src/company_os/compaction_guidelines.rs`](../../src/company_os/compaction_guidelines.rs), and runtime context crates | Company OS has role/phase policies, marker preservation, learned proposals, replay, and governed activation. Import the packet’s explicit preservation fields, not another compaction engine. |
| Checkpoint/resume/replay | **Already covered and more durable** by [`crates/hsm-agent-runtime/src/resume.rs`](../../crates/hsm-agent-runtime/src/resume.rs), snapshots, journals, and run projections | Upstream’s local artifact approach should not replace the Company OS checkpoint and receipt model. |
| Session tail/todo capture | **Partial projection** | Durable run events and session state exist; add an operator-oriented export that is bounded, redacted, and linked to immutable run/session IDs. |
| Worktree setup and cleanup | **Mostly covered; one gap remains** | [`src/company_os/workspace_lease.rs`](../../src/company_os/workspace_lease.rs) and [`src/company_os/vcs_broker.rs`](../../src/company_os/vcs_broker.rs) already bind workspaces to admitted runs and isolation receipts. The existing system-map gap is first-class managed reseed with conflict preview and recovery UX. |
| Long-prompt conflict guard | **Pilot candidate** | Useful as an attended preflight and context-quality signal; must redact/bound storage and never replace user confirmation or task authority. |
| Output-driven instruction injection | **Pilot candidate** | Adapt through the existing hook/guardrail boundary with typed matchers, static allowlisted content, size caps, provenance, and a “guidance only” decision. |
| 61 skills | **Selective reuse only** | Company OS already has a strict skill catalog and promotion/evidence paths. Import a skill only for a concrete workflow, after review and secret/instruction-boundary checks. |
| Local model proxy | **Reject as a product dependency** | Model selection and provider authority belong to Company OS gateway/binding/governance. A developer-local proxy can be an optional dev adapter with no authority. |
| OAuth shell helper | **Reject** | The upstream [`use-cc-oauth.sh`](https://github.com/ain3sh/.agents/blob/b89d502cda076d88fce1ac09ca072e7d82b04feb/scripts/use-cc-oauth.sh) generates shell commands containing OAuth material. Company OS must use credential services and never expose tokens in commands, prompts, or logs. |

The relevant Company OS operating rule is already explicit: the canonical product path is the governed Console/native worker/runtime path, while legacy or file-policy paths are not production defaults ([`CANONICAL_PRODUCT_PATH.md`](../../docs/company-os/CANONICAL_PRODUCT_PATH.md)). The upstream repository should be subordinate to that rule.

## 4. Recommended implementation plan

### A. Do now: typed validator runner and evidence receipt

Extend the validation broker with a provider-neutral invocation contract, for example:

```text
ValidationInvocation v1
  validation_key / task_id / run_id / company_id
  label
  argv[]                 # exact executable and arguments, no shell string
  cwd_capability         # broker-resolved workspace, never arbitrary caller path
  environment            # explicit allowlist plus secret references, not values
  foreground = true
  timeout / output caps
```

The broker should own process-group creation, output streaming, bounded durable artifact capture, signal forwarding, reaping, exit-code normalization, and a receipt containing the invocation digest, validator version, policy fingerprint, start/end, result, and log/artifact references. Refusal must use the existing reason-coded receipt contract. Preserve the current `ValidationClaim`/proof reuse path: a runner result is evidence, not permission to skip current admission.

Acceptance evidence:

- shell composition, backgrounding, arbitrary cwd, unapproved environment, and oversized output are refused;
- cancellation leaves no child process or stale claim;
- the same exact fingerprint can reuse a valid proof;
- a changed validator, workspace, policy, or external snapshot cannot reuse it;
- the run/session projection shows the command identity and result without secret values.

### B. Do now: context packet v1 as a Company OS projection

Add a versioned packet schema over existing task/run/session state, not a second `.agent/context` ledger. Suggested fields:

```text
packet_schema
packet_id / company_id / task_id / run_id / session_id
intent
context_refs[]
constraints[]
decisions[]
confirmed_files[]       # path + observed digest + source
suggested_files[]       # path + digest + confidence + source
next_prompt
validators[]
open_questions[]
source_checkpoint / source_digest
created_by / created_at / expires_at
```

Store the canonical bounded/redacted representation with the task/run evidence model; render Markdown for operators and a compact prompt for pickup. On pickup, re-resolve tenant/principal/task authority, verify file digests and workspace lease, discard stale suggestions, and emit a packet-read receipt. `next_prompt` is guidance, not an instruction that bypasses policy. This gives Company OS the best upstream UX while retaining durable identity, provenance, and replay.

### C. Do now: verification/evidence packet

Adapt the upstream `harness-optimization` and `quality-ship` procedure into a machine-readable closeability artifact. It should link:

- scoped diff and working-tree attribution;
- validator invocation/proof receipts;
- focused tests, build/type/lint results, and runtime probes;
- review verdict and unresolved questions;
- claim confidence (`proven`, `unverified`, `blocked`, or `failed`);
- the exact source revision and environment fingerprint.

This should project existing `run_execution_events`, review artifacts, promotion gates, traces, and task settlement rather than creating a parallel checklist database. The operator view can look like an upstream todo/quality report; the ledger remains authoritative.

### D. Pilot: bounded instruction rules

Implement a narrow rule form at the Company OS hook boundary:

```text
rule_id / version
match: event + typed tool/result fields
include: immutable instruction asset ID
limits: max bytes, max matches, expiry
effect: guidance | require_review
```

Only allow exact, schema-validated fields; never interpolate raw tool output into executable instructions. Record the matched rule and asset digest in the run evidence. Begin with low-risk reminders such as “after a review result, show the relevant diff,” and measure whether the rule reduces repeated omissions before expanding it.

### E. Pilot: prompt conflict and session export UX

Use the upstream conflict guard as an attended-mode warning when a prompt exceeds the resolved context budget or contains contradictory task constraints. Save only a bounded, redacted digest and references; keep raw prompt storage governed and opt-in where it could contain credentials or customer data. Offer a conflict report as a task artifact, not an automatic rewrite.

Add a bounded “session handoff export” combining task context, recent terminal events, active validators, open questions, and next legal actions. Make it readable in the Console and reproducible from a checkpoint.

### F. Pilot: environment verification and managed reseed

Use the upstream `worktree-setup` and `vscode-workspace` ideas to define a Company OS environment check: workspace lease, VCS identity, source revision, required tools, process health, and workspace digest. Route all path creation, reseed, conflict preview, and retirement through the VCS broker. This directly addresses the existing managed-worktree-reseed gap in the Company OS system map; it must not introduce caller-supplied arbitrary paths.

### G. Defer or reject

- Do not import personal tone, SOUL, or global prompt files into Company OS policy.
- Do not register Factory/Droid-specific commands as a second Company OS control plane.
- Do not make the model proxy an execution dependency or source of provider authority.
- Do not use shell-generated OAuth helpers or print credentials into commands.
- Do not import broad domain skills until a concrete Company OS task needs them and the skill has a bounded contract, owner, test, and promotion evidence.

## 5. Security and operational caveats

1. **Local files are not tenant isolation.** `.agents` artifacts, prompt caches, logs, and workspace indexes need permissions, redaction, retention, and company/run linkage before they can hold Company OS data.
2. **A hook decision is advisory until revalidated.** Between hook emission and effect execution, leases, approvals, budgets, policy, and task state can change. Company OS must recheck at the effect boundary.
3. **Prompt and tool output are untrusted input.** Do not let output-driven instruction interpolation become an indirect command or policy channel.
4. **Validation success is not authorization.** A passing check proves something about a fingerprinted state; it does not authorize a deployment, merge, close, or business mutation.
5. **Process cleanup is part of correctness.** Any runner must handle signals, process groups, timeouts, partial output, child reaping, and interrupted claims. “The command returned” is not enough.
6. **The upstream packet proposal is not implementation evidence.** Treat its schema as a design input until Company OS has red/green contract tests, durable receipts, stale-packet refusal, and replay evidence.
7. **Model routing belongs to Company OS.** A local proxy may be useful for development, but it cannot override host model binding, provider policy, tenant budgets, credential custody, or usage accounting.

## 6. Bottom line

The repository offers a good local ergonomics layer around an agent: make checks canonical, handoffs explicit, hooks typed, sessions recoverable, and verification procedural. Company OS should absorb those ideas as thin projections and adapters around its existing runtime and ledger. The first implementation slice should be the validator/evidence contract, followed by the context packet and verification packet. Those three improvements would capture most of the upstream value while strengthening, rather than fragmenting, Company OS’s canonical execution and governance path.
