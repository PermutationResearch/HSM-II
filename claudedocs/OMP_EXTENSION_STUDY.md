# OMP extension system study — what Company OS would need

Date: 2026-08-27. Sources: `~/.omp` (oh-my-pi 17.3.5 install), `@earendil-works/pi-coding-agent`
`dist/core/extensions/{types,loader,runner}.d.ts`, `tools/omp-extensions/*`, and a code survey of
`src/company_os` harness/extension seams.

## 1. How omp's extension system works

Oh-my-pi (omp, the pi fork this machine runs) has **one** extension mechanism: an in-process
TypeScript module that default-exports a factory `(pi: ExtensionAPI) => void`. Everything —
guards, new tools, slash commands, UI, even alternate model providers — is expressed through that
single API. Key properties:

**Loading & distribution.** Extensions are npm packages (or bare dirs) whose `package.json`
declares entry points under a `"pi": { "extensions": [...] }` field. `omp plugin install
./tools/omp-extensions` symlinks the local dir into `~/.omp/plugins/node_modules/` and records
`{version, enabled, enabledFeatures}` in `omp-plugins.lock.json`. TS sources are loaded directly
via jiti (no build step). `omp plugin doctor` validates against the current API. Peer-deps pin the
host API (`@earendil-works/pi-ai >= 0.80.0`).

**Event taxonomy (~30 events, three powers).** The `ExtensionAPI.on(...)` surface splits into:
- *Veto/rewrite seams* (handler return value changes behavior): `tool_call` (block + reason, or
  mutate `event.input` in place; a `terminate` hint can end the turn), `tool_result` (replace
  content/isError), `context` / `before_provider_request` / `before_provider_headers` (edit the
  LLM payload), `before_agent_start` (replace system prompt), `input` (transform/handle),
  `user_bash` (substitute execution), `session_before_{switch,fork,compact,tree}` (cancel),
  `project_trust` (decide trust).
- *Observe-only lifecycle*: `agent_start/end/settled`, `turn_start/end`, `message_*`,
  `tool_execution_*`, `model_select`, `session_start/shutdown`, `after_provider_response`.
- *Registration*: `registerTool` (LLM-callable, TypeBox schema, custom rendering, per-tool
  sequential/parallel execution mode, prompt snippet injection), `registerCommand` (slash),
  `registerShortcut`, `registerFlag`, `registerProvider` (whole model catalogs incl. OAuth),
  renderers/markdown transformers, plus `sendMessage`/`sendUserMessage` (steer/followUp/nextTurn)
  and `appendEntry` (session-persisted, non-LLM state).

**Context handed to handlers.** `ExtensionContext` gives read access to session, model registry,
context usage, abort signal, and a mode-aware UI facade (`select/confirm/input/notify`, widgets,
custom editors) that degrades across `tui|rpc|json|print`. Command handlers get a superset with
session control (`newSession`, `fork`, `navigateTree`, `switchSession`, `reload`).

**Containment.** Per-handler errors are caught and surfaced as `ExtensionError` to listeners —
one failing extension doesn't kill the session. Runtime replacement invalidates stale instances
(`assertActive`/`invalidate`). But extensions run **in-process with full Node authority**: no
sandbox, no capability grants, no resource quotas. Trust is the install decision plus
`project_trust`. That is the big philosophical difference from Company OS's own posture.

## 2. How this repo already uses it

`tools/omp-extensions` (`company-os-omp-extensions`, symlinked into `~/.omp/plugins`) exercises
most of the API and is the concrete evidence for what a lane needs:

| Extension | Mechanism used | Role |
|---|---|---|
| `company-os-governance.ts` | `tool_call` (pre) + `tool_result` (post), fail-closed | Bridges every omp tool call to the Company OS guard hook (`HSM_COMPANY_OS_NATIVE_GUARD_HOOK`, phases `pre`/`post`, JSON over stdio, 1 MiB output cap). Denials carry the bounded `hsm.company_os.native_action_denial_ref.v1` receipt ref. Tracks bounded `eval`-wrapper calls so nested MCP invocations inherit an active parent tool-use id. Guard error ⇒ block; unsettled post ⇒ error result. |
| `git-guard.ts` | `tool_call` block on regex | Ports the `trauma_guard.py` shared-worktree rule into the omp lane, because omp cannot read `.codex/hooks.json`. |
| `papercut.ts` | `registerTool` + `registerCommand` | Friction log appended to `~/.omp/agent/papercuts.md`. |
| `sandbox/index.ts` | **replaces the built-in `bash` tool** | OS-level sandboxing (sandbox-exec/bubblewrap) with per-project JSON config — shows built-in tool substitution. |
| `unified-edit.ts`, `btw.ts` | tool override + custom UI/session entries | Upstream (mitsuhiko/agent-stuff) edit-format swap and a side-channel Q&A overlay. |

The README states the operative pain point: Claude Code and Codex get guard rules through their
own hook configs, "omp does not read those hooks, so this applies the same rule here." Every rule
is currently ported by hand, per harness, in that harness's native idiom.

## 3. What Company OS has today (survey results)

Three separate systems exist; none of them is an omp-style lane extension mechanism:

1. **Per-lane guard wiring, duplicated per harness.** One shared brain —
   `.codex/hooks/company_os_governance_hook.py` (modes `off|audit|enforce`) — reached three
   different ways: `.codex/hooks.json` (codex), `.claude/settings.json` hooks (claude-code), and
   the omp TS extension above. It POSTs to `POST .../agent-hooks/admission` and
   `.../agent-hooks/receipts`, served by `src/company_os/agent_hooks.rs` (`post_admission` ~L228,
   `post_receipt` ~L492), which revalidates mutation authority, task lease, and spend, and appends
   `agent_tool_admitted` / `agent_tool_admission_refused` / `agent_tool_receipt` events to
   `governance_events` (schemas `hsm.company_os.agent_hook.{admission,receipt}.v1`; refusals always
   mint a `refusal_receipt_id`). `trauma_guard.py` is wired separately, and only for two of the
   three lanes.

2. **A declarative adapter catalog, not a hook registry.** `src/company_os/adapter_protocol.rs`
   (`AdapterManifest`, schema `hsm.company_os.adapter.v1`) declares per-lane execution mode,
   capabilities, transcript/artifact/receipt contracts; `vendor_cli_lane.rs` binds real vendor CLIs
   (ClaudeCode/Codex/Gemini/OpenCode) to it. Nothing in Rust says "lane X must load guard Y" —
   lane-side wiring lives outside Company OS's authority in each harness's config.

3. **A native extension platform for Company OS's own surface.** `extension_platform.rs`,
   `extension_trust.rs`, `extension_registry.rs`, `extension_host.rs` (deny-by-default
   `HostPolicy` with per-capability grants/quotas: `Tool`, `Exec`, `Http`, `Session`, `Ui`,
   `Event`), `extension_host_dispatch.rs`, `extension_transport.rs`, WASI runtime crates, and wire
   contracts in `crates/hsm-api-contract/src/extension.rs` (`ExtensionManifest`, lifecycle
   `Initialize…Shutdown`). This is the *inverse* of omp's model: extensions request capabilities
   and Company OS admits each effect — but there is **no synchronous intercept-and-veto seam over
   another agent's tool-call stream**. An installed Company OS extension today cannot do what
   `git-guard.ts` does.

## 4. The gap, precisely

omp's `ExtensionAPI` proves out a shape Company OS lacks: a **harness-side extension contract**
where small, composable units can (a) veto/rewrite tool calls before execution, (b) settle/rewrite
results after, (c) register tools/commands into the lane, and (d) observe lifecycle — with per-unit
error containment and a lockfile-pinned distribution story.

Company OS's consequences of not having it:

- **Rule drift across lanes.** Every guard (governance bridge, trauma rules, future canaries) is
  re-implemented per harness in three config dialects. The 2026-08-19 worktree-destruction
  incident happened in exactly the one lane that hadn't received the port yet.
- **No server-side authority over lane wiring.** Company OS cannot assert "this lane runs with
  the governance interceptor enabled"; it can only fail closed at admission when the hook happens
  to call in. A lane launched without the extension silently bypasses pre-admission (audit trail
  catches nothing because nothing calls in).
- **Interception logic can't reuse the trust machinery.** `extension_trust`/`extension_host`
  already model capability grants, quotas, and revocation — but lane guards live entirely outside
  them, as unsandboxed scripts with full authority.

## 5. What "something similar" would need

Not a port of the whole ExtensionAPI — Company OS should not adopt omp's in-process-full-authority
trust model. The valuable core is the **event taxonomy + veto contract + registry**, re-based on
Company OS's existing pieces:

1. **A lane-interceptor contract (the `tool_call`/`tool_result` subset).** Define a
   transport-neutral contract — roughly the guard hook's existing JSON protocol, promoted from
   convention to versioned schema: `pre(intent) -> {allow | deny(reason, denial_ref) |
   rewrite(input)}` and `post(outcome) -> {settle | rewrite(result) | fail}`. `agent_hooks.rs`
   admission/receipts is already the server half; what's missing is the pluggable *chain* in front
   of it. omp's semantics worth copying verbatim: mutate-in-place argument rewriting, `terminate`
   hint, fail-closed on interceptor error, per-interceptor error containment.

2. **A server-owned lane-extension registry.** Extend `AdapterManifest` (or a sibling table) with
   `required_interceptors` / `optional_interceptors` per lane, so "omp must run
   company-os-governance + git-guard" is a fact Company OS stores, versions, and can audit —
   including a liveness check: admission can require proof that the declared interceptor chain is
   actually installed (e.g. the extension sends its lockfile digest in the pre payload; a lane
   whose chain digest is absent/stale is refused). That closes the silent-bypass hole.

3. **Thin per-harness shims, fat shared core.** Keep one shim per harness dialect (omp TS
   extension, claude-code/codex hook entry) whose only job is event adaptation; all rules live in
   the shared chain distributed from the registry. `git-guard`'s regex should exist once, as data
   (like `.cass/traumas.jsonl` already is), evaluated by the shared core in every lane.

4. **Reuse the native extension platform for authoring.** The natural v2: a new capability class
   in `extension_host` — `Intercept { lane, events }` — so a trust-registry-vetted (ideally WASI)
   Company OS extension can subscribe to a lane's tool-call stream with deny-by-default grants and
   quotas. That gives omp-class extensibility with Company OS-class containment, and makes lane
   guards first-class governed artifacts (rollout, telemetry, revocation) instead of scripts.

5. **Registration surface, later.** omp's `registerTool`/`registerCommand`/`registerProvider` maps
   to Company OS's existing MCP tool exposure and `ExtensionManifest.mcp`/`contributions`; no new
   mechanism needed there — only the interception seam is genuinely missing.

## 6. Suggested minimal slice

1. Version the guard-hook JSON protocol as a contract type in `hsm-api-contract` (it is already
   the de facto interface for three lanes; the omp test `tests/company-os-governance.test.ts`
   pins it only from the TS side).
2. Add interceptor-chain declarations to `adapter_protocol` manifests + a chain-digest field in
   the admission payload; refuse (or audit-alarm, in `audit` mode) when a lane admits without its
   required chain.
3. Move `trauma_guard` rules to shared data consumed by all three shims, deleting the hand-ported
   `git-guard.ts` regex.
4. Only then consider the `Intercept` capability in `extension_host` as the durable home.
