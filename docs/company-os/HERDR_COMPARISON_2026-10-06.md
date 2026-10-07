# Herdr comparison (2026-10-06)

## Scope

“Herdr” is taken to mean [Herdr.dev](https://herdr.dev/), whose site describes
itself as “the runtime coding agents run on.” This is a comparison of its
published product and docs with capabilities documented in this repository;
it is not a hands-on Herdr evaluation or a production-readiness audit.

## What Herdr has that Company OS does not document as a shipped equivalent

| Herdr capability | Herdr evidence | Company OS evidence and gap |
|---|---|---|
| **A persistent, attachable terminal runtime for coding agents.** A local Herdr server owns terminal panes; clients may detach while processes keep running. After a cold server restart, Herdr restores workspace layout, and supported agents can resume from native session references. | [Session state and restore](https://herdr.dev/docs/session-state/) distinguishes live process persistence on detach from restart recovery: a layout snapshot alone does not preserve arbitrary processes. | Company OS preserves the company task and its record when an agent session ends, and its native worker has lease-gated recovery. The current tree also includes an attended PTY primitive with attachable output ([`attended_session.rs`](../../src/company_os/attended_session.rs)); its child is set to `kill_on_drop`, and I found no durable server-owned pane/session registry or restart-restoration path comparable to Herdr. The runtime plan still marks non-native/provider-adapter recovery as open. See [Company OS: start here](COMPANY_OS_START_HERE.md) and the [native runtime program](../plans/2026-07-13-hsm-native-agent-runtime-program.md#2026-07-17-native-boundary-wiring). |
| **Pane-level agent state and an attention-first workflow.** Herdr detects supported agents as idle, working, or blocked; rolls status up to tabs/workspaces; can notify, wait, and attach directly to a specific agent. Its CLI/socket API can start agents, prompt them, and read output. | [Agents docs](https://herdr.dev/docs/agents/) and [agent automation docs](https://herdr.dev/docs/agent-automation/). | Company OS exposes tasks, approvals, run events, and evidence receipts, but the documented product path is centered on governed work and outcomes rather than a live queue of interactive terminal panes. The [AgentChat proof pack](AGENTCHAT_SALES_PROOF_PACK.md) documents tasks, approvals, and run receipts. |
| **One terminal workspace across SSH-connected machines.** Herdr can show local and SSH-connected machines/workspaces in one client. | [Connecting machines](https://herdr.dev/docs/connecting-machines/). | Company OS documents local operator surfaces and managed deployments, but I found no equivalent end-user SSH machine switcher for interactive agent sessions. |
| **A broad, drop-in coding-CLI runtime.** Herdr’s homepage says it detects 22 agent CLIs; its docs list integrations for tools including Claude Code, Codex, Cursor, OpenCode, Pi, and Gemini CLI. | [Herdr homepage](https://herdr.dev/) and [supported agents](https://herdr.dev/docs/agents/). | The dedicated Company OS vendor-CLI lane currently enumerates Claude Code, Codex, Gemini, and OpenCode; it runs them as governed workers rather than supervising arbitrary long-lived terminal sessions. See [`vendor_cli_lane.rs`](../../src/company_os/vendor_cli_lane.rs). |
| **A ready public install/distribution path.** Herdr publishes an Apache-2.0 install for macOS, Linux, and Windows. | [Herdr homepage](https://herdr.dev/) and [install docs](https://herdr.dev/docs/install/). | Company OS’s own product guide says the canonical Desktop shell’s packaged self-serve release gates are incomplete; the browser Console is still an internal/operator surface. See [Company OS: start here](COMPANY_OS_START_HERE.md). |

Herdr’s homepage also labels Herdr Cloud **coming soon**. Its published multi-machine workflow is based on connecting machines, including over SSH; the cloud waitlist is not evidence of an available hosted service.

## What Company OS brings to the comparison

These products sit at different layers. Company OS documents company-scoped
context, permissions, task ownership, human approvals, governed tool execution,
evidence and receipts, and retained organizational memory. Herdr focuses on
where coding-agent processes run and how a developer supervises them. The
Company OS distinction is the governed work record around agent execution; the
largest product gap exposed by Herdr is the live, persistent developer runtime
and its simple way to find the agent that needs attention.

## Sources and limits

Herdr sources above are first-party pages read on 2026-10-06. The “22 agents”
figure is Herdr’s own homepage claim. Its docs qualify restart behavior: normal
client detach leaves processes running, while a cold server restart restores
layout and only resumes agent conversations where supported integration
references exist. Company OS statements are based on repository docs and the
dedicated vendor-CLI adapter source, not a fresh installation or runtime probe.
