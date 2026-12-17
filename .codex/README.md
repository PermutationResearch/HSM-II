# Codex harness boundaries and export guide

The harness extends standard Codex with personal workflows, project checks,
and connected services. Reproducing it requires the relevant scripts and
dependencies as well as configuration. Copying `config.toml` alone is insufficient.

The four groups below describe the existing setup and how to package it. They
are documentation categories, not an implemented installer or selectable profiles.

## Four groups

| Group                | Contents                                                                                                                                                                           | Dependencies and scope                                                                                                                            |
| -------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| Core personal setup  | Global `AGENTS.md`, model/reasoning preferences, command rules, plugin selections, project discovery index                                                                         | Standard Codex configuration. Project paths, trust decisions, and local permissions need review on the destination.                               |
| Optional skill packs | Design, research, planning, review, programming, teaching, operations, and specialist agent definitions                                                                            | Install the selected skills with their references, scripts, and assets. Some require local applications or services.                              |
| Project checks       | Repository instructions, compaction reminder, Hot Stove patterns, file-lease adapter, drift checks, Git gates, shared-tree diagnostics, governed Beads operations, and build queue | Belongs to this repository. Some hooks also depend on Company OS. Other repositories need their own conventions and checks.                       |
| Connected services   | Company OS, MailOps sales, Manager Syndicat/Enticy, Nestreva case memory, Agent-me, document conversion, and other configured MCP services                                         | Requires server implementations, runtimes, accounts, credentials, and any application data. A config entry alone does not establish availability. |

Native Codex provides the extension mechanisms: configuration, skills, hooks,
MCP connections, and plugins. Our additions are their installed contents and
operating policies. Browser/computer use and document plugins should be recorded
as installed dependencies rather than described as custom harness implementations.
See the [official configuration guide](https://learn.chatgpt.com/docs/config-file/config-advanced)
and [plugin architecture](https://developers.openai.com/plugins/concepts/plugins).

## What actually enforces a rule

**Instruction** means the agent is told to follow a workflow. **Warning** means
a check reports a problem while allowing work to continue. **Gate** means the
invoked check or authority can refuse an operation. A gate still needs its
documented activation and execution path.

| Capability                                                                               | Mechanism                      | Activation and limits                                                                                                                                                                                                      |
| ---------------------------------------------------------------------------------------- | ------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Planning, risk preflight, honest completion reports, email requirements, durable lessons | Instruction                    | Applicable `AGENTS.md` and skills. These are not independent runtime enforcement.                                                                                                                                          |
| Specialist skills and code reviewer                                                      | Instruction                    | Loaded or delegated for a matching task; installation does not mean every workflow runs on every task.                                                                                                                     |
| Instruction recovery after compaction                                                    | Reminder hook                  | `SessionStart` matching `compact` names applicable instruction files to reread. It does not reread them for the model and fails open on errors.                                                                            |
| Hot Stove command patterns                                                               | Pre-tool gate                  | Active patterns in `.cass/traumas.jsonl` and `~/.cass-memory/traumas.jsonl`, evaluated through the governance adapter's ordinary pre-tool path. Covers matching commands, not all possible harmful actions.                |
| Interactive file leases                                                                  | Warning hook                   | Audit-mode post-tool path, a supported structured edit, a valid local binding, and a reachable Company OS. Conflicts warn after the edit; failures allow work to continue. Session-end cleanup attempts to release leases. |
| Company OS admission and receipts                                                        | Conditional gate               | Governed task context and the running authority service. Audit mode reports governance failures as warnings. See [hook modes](hooks/README.md#modes).                                                                      |
| Post-edit drift checks                                                                   | Warning script by default      | Agent instructions require `scripts/agent-red-squigglies.sh` after edits. The current Codex hook configuration does not invoke it automatically. `--strict` makes warnings fail the script.                                |
| Commit and push checks                                                                   | Git gates                      | Installed Git hook dispatcher invokes the repository wrappers. Includes staged-file checks and broader branch checks; see [local checks](../docs/LOCAL_CHECKS_AND_CI.md).                                                  |
| Shared-tree doctor                                                                       | Diagnostic script              | Run explicitly as instructed. Fatal findings return exit 1; warnings remain visible. It does not lock files or repair other sessions' edits.                                                                               |
| Governed Beads changes                                                                   | Wrapper gate                   | Mutations through `scripts/br-governed.mjs` get dependency, concurrency, and ledger checks. Instructions require the wrapper; raw CLI access is not removed.                                                               |
| Heavy-build serialization                                                                | Queue in the build wrapper     | Builds using `scripts/cargo-reliable.sh` take turns. Raw build commands do not automatically join the queue; queue I/O failures warn and permit an unqueued build.                                                         |
| Regression proofs and trajectory replay                                                  | Workflow plus checks           | Instructions require a regression test to fail without the fix. Recorded proofs have a replay script; pre-push also replays golden tool trajectories. This is not continuous background evaluation.                        |
| tldraw desktop integration                                                               | Optional agent and launch hook | The global hook supplies server context when the tldraw specialist starts and the desktop server is running. Export its referenced helper scripts with the agent definition.                                               |
| Trace review and prompt improvement                                                      | Optional service workflow      | Agent-me and evaluation tools must be invoked with their dependencies available. Installed tooling does not imply automatic learning or promotion from every conversation.                                                 |

Hook execution also depends on Codex loading and trusting the relevant hook
definitions. Configuration on disk, a loaded tool, and a successful live probe
are different evidence. Service health must be checked separately.

## Export contents

| Source                                                                     | Include                                                                                           | Destination work                                                                                                                                |
| -------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| `~/.codex/AGENTS.md` and `~/.codex/config.toml`                            | Personal instructions and chosen native settings                                                  | Merge with destination settings; preserve host or organization requirements.                                                                    |
| `~/.codex/rules/`, `agents/`, and `hooks.json`                             | Command rules, specialist agents, global hook wiring                                              | Review approvals and copy every referenced implementation, including helpers outside `~/.codex`. Re-establish hook trust on the destination.    |
| `~/.codex/skills/` and `~/.agents/skills/`                                 | Selected skill folders, references, scripts, and assets                                           | Resolve symlinks and overlapping names. Preserve disabled selections; do not silently merge different workflows.                                |
| `~/.codex/project-index.md`                                                | Cross-project directory of leads                                                                  | Rewrite and verify workspace paths. It is not an authoritative inventory of current checkouts.                                                  |
| Repository `AGENTS.md`, `.codex/`, relevant skills and docs                | Project instructions, hook adapters, agent definitions, configuration, and operating references   | Keep with the project; update the absolute Company OS MCP working directory for the destination checkout.                                       |
| Repository scripts, `.githooks/`, `.pre-commit-config.yaml`, eval fixtures | Actual implementations and the dependency manifests they reference                                | Install dependencies and the Git hook dispatcher; copy referenced support modules, not just entry-point scripts.                                |
| MCP servers, local apps, and plugin selections                             | Server code or installable packages, versions where available, and non-secret connection settings | Install runtimes/apps/plugins, rewrite executable paths, and reconnect accounts. Keep Company OS governance optional for ordinary personal use. |
| Task ledgers, memory, traces, cases, and business databases                | Explicitly selected application data                                                              | Treat as a separate data migration with its own scope and verification. A settings export does not include this data by default.                |

Provision credentials through the destination's supported authentication flow;
keep bearer tokens, API keys, and local authentication stores out of a reusable
settings package. Export Hot Stove rules only after reviewing their patterns
and references for the destination context.

The repository config records intended defaults. Host-managed requirements and
session overrides can change effective settings, so a file export is not proof
that the destination has identical effective permissions.

## Keep the setup understandable

- Keep general personal behavior in global instructions and project conventions
  in the closest repository instructions.
- Choose an entry skill for a task; use its focused subskills when needed.
  Overlapping installed skills are candidates for review, not permission to
  delete or disable them automatically.
- Add a deterministic check for a repeated, detectable mistake. Keep judgment
  and task-specific guidance in instructions.
- Describe every protection by its mechanism and activation conditions. Use
  “configured,” “invoked,” and “verified” according to the available evidence.
- Validate only the exported layers: settings and links first, local checks
  next, then live probes for the services being installed.

For implementation details, start with the [hook adapter](hooks/README.md),
[skills contract](../docs/AGENT_SKILLS.md),
[drift and shared-tree diagnostics](../docs/company-os/AGENT_CONTEXT_AND_RED_SQUIGGLIES.md),
and [governed task operations](../docs/company-os/GOVERNED_BEADS_OPERATIONS.md).
