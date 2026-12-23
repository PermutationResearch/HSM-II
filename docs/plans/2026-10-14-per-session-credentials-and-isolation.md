# Per-session credentials and isolation

Status: design 2026-10-14, partly implemented on feature branches; see
"Implementation status". Tracked by epic `hsm-per-session-credentials-pdgj`.

## Decision

Every agent session, in Company OS and in the Zeron Company OS desktop app,
gets its own isolation boundary and its own credentials, issued when the
session starts and dead when it ends:

- one VM-backed sandbox per session;
- one model-provider credential per session;
- one GitHub credential per session, scoped to the repository it works on.

The long-lived root secrets (provider API keys, the GitHub App private key)
never enter a session. A host-side issuer holds them and hands each session a
derived credential that expires on its own.

**Expiry is the primary control; revocation at teardown is an optimization.**
Sessions crash, receive SIGKILL, or lose their host to sleep, and then no
teardown hook runs. A design that depends on the hook leaks credentials on
every crash. Each session credential therefore carries a lifetime of at most
one hour and is refreshed only while the session's lease is alive. Teardown
revokes early when it runs.

## Current state

Audited 2026-10-14 by static reading; nothing was run. Line references are to
the working trees on that date: root repo, and `external/company-os-desktop`
(branch `company-os`, HEAD `154fd57b`, dirty). The scope is every place a
model-driven session receives a credential, in both products.

### What already meets the pattern

- **Run capability grant** (`crates/company-os-run-capability`, `src/company_os/agent_runs.rs`):
  signed, per run, at most 3600 s, renewed while the run is live, refused once
  the run is no longer `running`. This is the model to copy.
- **Hardened coding worker** (`src/company_os/coding_worker_runtime.rs`): env
  cleared, credential-shaped names refused, one-time run token with a 900 s
  default, Seatbelt or Landlock with `(deny network*)`.
- **Code-mode cells and Docker bash**: no credentials passed, no network by
  default.
- **Credential gateway compose overlay**: the API sits on an internal network
  and only the gateway has egress.
- **CLI device exchange** (`src/company_os/cli_auth.rs`): short-lived, with a
  revoke route.

### Company OS gaps

| Surface | What reaches the session | Gap |
| --- | --- | --- |
| Vendor CLI lane (`vendor_cli_lane.rs`, `coding_worker_runtime.rs`, `services/vendor-cli-shim/src/index.ts`) | Raw vault provider key as env; the shared `HSM_EXECUTOR_CONTROL_TOKEN` (regenerated per stack start by `company-os-up.sh:628`, shared by every run); optionally the host Codex subscription login. The shim spawns the CLI without an env override, so the CLI inherits all of it. | Root secrets in a session whose Seatbelt profile is `(allow network*)` (`coding_worker_runtime.rs:700-703` says so). Scratch is removed on Drop, but no sweep exists for scratch dirs a crash leaves behind. |
| Claude harness (`services/claude-harness/src/runner.ts:624-637`) | All of `process.env` minus four HSM names, so any ambient `ANTHROPIC_API_KEY` or `GITHUB_TOKEN` reaches `claude`. | No isolation, open egress, ambient credentials. |
| Provider broker (`scripts/provider-broker-implementation`) | Codex `auth.json` copied per run (`:1456-1466`); the Claude Code login read from the Keychain (`:669`) and seeded per run; real user `HOME` and a full `PATH` (`:64-68`); OpenRouter called directly (`:2561`). | Owner subscription logins in every session; no sandbox; cleanup is an EXIT trap, so SIGKILL leaves the copies. |
| Native worker and Console chat (`model_gateway.rs`, Console `agent-chat-continual-stack.ts`) | OpenRouter key from host env or the vault, or the static `hsmgw_` token in boundary mode. The Console server posts the raw key to the harness. | Nothing issued per run; the gateway token never expires. |
| Company OS MCP server (`services/company-os-mcp-server/src/auth-files.ts`) | Root service bearer `COMPANY_OS_API_TOKEN` plus principal and grant files. | Root bearer reachable from same-user sessions. |
| Apple container tool (`src/tools/apple_container_tool.rs:282-306,325`) | The model names `env_allowlist` keys; the tool copies those host env values into the container with no credential filter, and the model also chooses `network`. | **A bug, not only a gap:** a model can move any host secret into a networked container. |
| Worker-environment lease (`migrations/20261002020000__agent_computer_runtime_leases.sql`, `src/company_os/worker_environment_lease.rs`) | n/a | The lease exists and binds workspace, terminal, browser and tools to a run, but has no `expires_at` and no credential identity, so nothing can revoke credentials per run. |
| `src/creds/broker.rs`, `src/credential_broker.rs` | Long-lived vault secret in plaintext; "revoke" flips a local row. | No runtime callers today; only `hsm_creds` uses the first. Misleading names. |

GitHub: no session receives a GitHub token directly. Writes go through the
VCS broker (separate OS user) and the destination-scoped `git_push` tool.
The unsandboxed claude-harness and provider-broker sessions, however, run
with the real `HOME`, so any host `gh` or git login is reachable from them.

### Zeron desktop gaps

| Surface | What reaches the session | Gap |
| --- | --- | --- |
| ACP adapter process (`crates/harness/src/acp/mod.rs:3106-3166`) | The governed lane calls `env_clear()` (`:3139`) and rebuilds env from the grant, but the broker it starts restores the real `HOME` and `PATH`. The LocalDevelopment lane inherits the full ambient env. | No sandbox or VM; the agent runs as the user and can read `~/.hsmii`, `~/.ssh`, `~/.config/gh`. No egress enforcement (the policy `egress_domain` is advisory). |
| Desktop worker token (`company_auth/device_refresh.rs:271-376`) | Up to 60 min token under a 24 h delegation, cached on disk in `~/.hsmii/company-os-desktop-agents/<company>.env`. | Contradicts the in-code promise of "kept only in the host runtime" (`company_auth.rs:698-700`). No revoke call exists in the desktop crates; each exchange inserts a new token. |
| Provider credentials (via the provider broker above) | OpenRouter key from the repo `.env`; Codex and Claude Code subscription logins copied into per-run dirs. | Same as the Company OS broker row: root secrets in the session, SIGKILL leaves copies. |
| MCP sidecar (`provider-broker-implementation:448-455`) | The worker token file plus the long-lived API bearer file. | Root bearer inside the adapter's process tree. |
| Process lifecycle (`acp/mod.rs:3106-3166` vs `process/owned.rs:6-9`) | n/a | The governed spawn does not call `child::configure`, so the adapter gets no new process group and the group kill on Drop is likely ineffective (inferred, untested). |
| Host secrets on disk (`~/.hsmii`) | API bearer, operator secret, platform principal token, run-capability signing key, a `*-permanent-owner.json` recovery file, tenant `.env` files: all mode 600, months old, same UID as the agent. | Any same-user agent can read them; no rotation seen. |
| GitHub | Desktop issues none; the agent reaches the user's ambient `gh`/git/ssh identity through the real `HOME`. | Unscoped, the user's full identity. |

## Design

### 1. The session is the run

A session credential belongs to one run (company, run ID) and lives no longer
than that run's own capability: the run deadline plus a minute for
settlement, capped at an hour. The issuer keeps validity in its own memory, so
no database row has to expire: a token is checked against the issuer on every
request, revoked when the run settles, and dies with the issuer process.

The worker-environment lease (`company_worker_environment_leases`) is still
the place to bind per-run *resources* (workspace, terminal, browser, VM). It
needs no credential columns for this design. Receipts carry credential IDs,
upstream and lifetime, never values, in the run log and the
`hsm_worker_receipts` trace target.

The Zeron desktop app's per-run object is the run capability grant. Desktop
task credentials now live only in that run's owner-only scratch directory and
are revoked server-side when the run settles.

### 2. Session credential issuer and gateway (in the Company OS process)

The issuer and the proxy that honors its tokens run inside the Company OS API
process (`src/company_os/session_gateway.rs`), not in a separate daemon:

- that process already decrypts company provider keys from
  `company_credentials` for the vendor lane, so the key never has to move;
- revocation is a map delete in the same process that checks tokens, so it
  takes effect on the next request;
- if the process dies, every session token dies with it;
- local development and the desktop get it without another daemon. The
  compose credential-gateway container did not start in the local launcher,
  so extending only that container would have left local sessions on raw keys.

Each token (`hsmst_` + 48 hex) is bound to one company, run and upstream,
with an expiry and an optional token budget (`HSM_SESSION_GATEWAY_TOKEN_BUDGET`,
off by default). The route `/api/session-gateway/<upstream>/...` is mounted as
a reviewed public route: a session must not hold the API bearer, so the
session token is the only credential checked there. Each upstream has a fixed
base and a fixed method/path allowlist; request and response headers are
allowlisted. In a compose deployment the per-upstream base can point at the
existing credential gateway (`HSM_SESSION_GATEWAY_<UPSTREAM>_UPSTREAM`).

Token budgets count the usage numbers the provider reports in the response
(largest value per usage key, summed). A response that pushes a session over
budget completes; the next request is refused.

### 3. Model provider credential per CLI

| CLI | Base-URL override | Status |
| --- | --- | --- |
| Claude Code | `ANTHROPIC_BASE_URL` (origin; CLI appends `/v1/messages`; `ANTHROPIC_API_KEY` sent as `x-api-key`) | Session token via the gateway |
| Codex | none by env; `openai_base_url` in `config.toml`; uses `/v1/responses` only | Vault key, logged as unbrokered |
| Gemini CLI | `GOOGLE_GEMINI_BASE_URL` (path shape unverified) | Vault key, logged as unbrokered |
| OpenCode | provider `baseURL` in `opencode.json` | Vault key, logged as unbrokered |

Subscription logins (Codex `auth.json`, Claude Code OAuth) cannot be proxied:
they are consumer logins, not API keys. They remain explicit operator
opt-ins.

Anthropic's Admin API cannot create API keys, so minting a short-lived
upstream key per session is not available; Workload Identity Federation could
later replace the gateway's root key with a short-lived one.

### 4. GitHub credential: one App token per push

Sessions do not push; `git_push` does, on the host, after the tool registry
authorizes the destination. With a GitHub App configured
(`HSM_GITHUB_APP_ID`, `HSM_GITHUB_APP_PRIVATE_KEY_FILE`), every push mints an
installation token limited to that one repository and `contents: write`,
passes it to that single `git` process through env-only config with every
credential helper disabled, and revokes it when the push ends. GitHub expires
it after an hour regardless. Without an App, pushes use the host Git identity
and say so in the tool output; `HSM_GITHUB_PUSH_REQUIRE_APP=1` refuses them
instead. SSH remotes are not covered.

An installation token cannot be limited to a branch: protect `main` with a
branch rule that the App cannot bypass.

### 5. Isolation: one VM per session

Spike on this Mac (macOS 26.5.1, Apple `container` 1.5.0, kata kernel
6.18), 2026-10-14:

| Question | Result |
| --- | --- |
| VM on a `--internal` network reaches a host service on all interfaces | yes |
| ... reaches the internet by IP or DNS | no, both blocked |
| ... reaches a host service bound to 127.0.0.1 | no |
| First start, image not unpacked | about 18 s |
| Warm start | about 2 s |
| Disk per unpacked image | about 1.26 GiB (from a 3.5 MB Alpine image) |

`container system start --app-root <path>` moves all container data, so
images can live on an external volume instead of the internal disk.

So `container network create --internal` gives default-deny egress with the
host reachable, and no proxy is needed for that rule. The session gateway must
also listen on the internal network's host address. Unpacked images are large
and must be pruned; an early spike run left five 1.1 GiB snapshots and took
the internal disk to 0.75 GiB free.

Running a vendor CLI inside the VM still needs a Linux image with that CLI,
the clone mounted read-only, scratch HOME mounted, and the gateway URL on the
host address. Firecracker covers Linux hosts; it needs KVM.

## Delivery sequence

Each step stands on its own and is worth shipping without the next. Both
products share the issuer and the gateway; each has its own wiring.

0. **Stop the leaks that need no new infrastructure.**
   - Apple container tool: refuse credential-shaped and non-allowlisted host
     env names; take `network` from policy, not from the model.
   - Desktop: keep the worker token in memory as the code promises, revoke it
     when the run settles, and put the ACP adapter in its own process group.
   - Claude harness and vendor shim: build the child env from an allowlist
     instead of inheriting `process.env`.
   - Sweep stale per-run scratch and credential copies on startup.
1. **Issuer, lease expiry and gateway session tokens (Company OS).** Add
   `expires_at` and credential identity to the worker-environment lease; the
   issuer mints per-session, expiring, spend-capped `hsmgw_` tokens bound to
   it; add an Anthropic upstream; move the vendor CLI lane, claude-harness and
   native worker onto session tokens; replace the shared executor control token
   with a run-scoped one.
2. **Zeron desktop onto the same issuer.** The provider broker gets a gateway
   session token instead of the repo `.env` key and copied subscription logins;
   the MCP sidecar gets a run-scoped token instead of the API bearer; the agent
   gets a scratch `HOME`, not the real one. Subscription logins stay only as an
   explicit, receipted break-glass opt-in.
3. **GitHub App tokens** for any session that needs Git: one hour, scoped to
   one repo, minimum permissions, revoked at settlement; branch rules on
   `main`; fix the `ghs_` scanner rule.
4. **Retire or relabel the env-var brokers** in `src/creds/broker.rs` and
   `src/credential_broker.rs`.
5. **One VM per session with default-deny egress**, for both the Company OS
   vendor lane and the desktop ACP adapter: Apple `container` on macOS,
   Firecracker on Linux; only the gateway and GitHub reachable.

## Acceptance criteria

- **Crash leaves nothing usable.** SIGKILL a session's host process. Within
  the credential lifetime its gateway token gets HTTP 401 and its GitHub token
  is revoked or expired. The reaper records both outcomes.
- **Normal teardown revokes at once.** After a clean settlement, both
  credentials are refused on the next request. Receipts list issued and
  revoked credential IDs and no values.
- **No root secret inside a session.** A scan of the session's environment and
  filesystem finds no provider API key, no GitHub App private key, and no
  long-lived token.
- **Scope holds.** A session's GitHub token gets HTTP 403 pushing to another
  repository and is refused pushing directly to `main`.
- **Spend cap holds.** A session token over its spend ceiling is refused,
  while another session's token keeps working.
- **No cross-session reuse.** Session A's token is refused after A's lease
  settles, even while session B is active.
- **Desktop holds nothing durable.** After a desktop run settles, or the app
  quits, no worker token file exists under `~/.hsmii/company-os-desktop-agents`,
  the run's worker token is refused, and no copied provider login remains in a
  temp dir. After SIGKILL of the app, the next launch sweeps leftovers and the
  token is expired within its lifetime.
- **Desktop agent cannot read host secrets.** From inside a desktop session,
  `~/.hsmii`, `~/.ssh`, `~/.config/gh`, `~/.codex` and `~/.claude` are not
  readable.
- **The model cannot pull host env into a sandbox.** An `apple_container`
  call naming a credential-shaped or unlisted host variable is refused.
- Each acceptance test is shown to fail with the issuer bypassed (for
  example, the gateway falling back to the static token) before it passes.

## Non-goals

- Multi-tenant hosting, Workload Identity Federation, and automated Anthropic
  Console key management.
- Replacing Company OS approvals, budgets, or effect admission. Session
  credentials narrow what a compromised session can do; they do not replace
  governance.

## Open questions

- Does GitHub cap installation-token minting? The docs found so far state no
  cap.
- The `ghs_<app id>_<JWT>` scanner rule is built from GitHub's description of
  the new format, not from a real token.
- Codex: does `openai_base_url` in a generated `config.toml` accept a gateway
  URL, and with or without `/v1`?

## Implementation status (2026-10-14)

| Bead | Branch | State |
| --- | --- | --- |
| `.1` model-chosen container network | `fix/apple-container-host-env` | done; host-env read was already fixed on main (`6161ea9c`) |
| `.2` child env allowlist, crash sweep | `fix/session-env-allowlist` | done |
| `.3` desktop task credential lifecycle | desktop `feat/desktop-session-credentials` + root `feat/desktop-run-task-binding` | built on whole-tree snapshots of uncommitted work; server revoke test not run (test Postgres I/O-starved) |
| `.4` issuer and gateway | `feat/session-credential-issuer` | Claude Code lane only; claude-harness executor token split to `.9` |
| `.5` desktop on the issuer | `feat/session-credential-issuer` (route) + `feat/desktop-run-task-binding` (broker) | OpenRouter runs get a run-scoped token with their grant; subscription logins and the real HOME unchanged |
| `.6` GitHub App tokens | `feat/github-app-push-tokens` | code and fake-GitHub tests; no App registered yet |
| `.7` env-var brokers | `chore/retire-env-var-brokers` | dead broker deleted, live one relabeled |
| `.8` VM per session | none | spike only (above) |

Verification on 2026-10-14:

- Rust, on `integrate/per-session-credentials` (.1 .2 .4 .5 .6 .7 merged on
  origin/main 5fc8c22e): 25/25 new tests pass; `cargo check --bin hsm_creds`
  passes.
- Desktop `zeron-harness` lib tests for run_grant_file and device_refresh:
  18/18 pass (after repairing a stale fixture in the snapshot, `58b4ad6b`).
- claude-harness `npm test` 32/32; broker run-dir, session-credential and
  provider-history scripts pass; TS and shell tests shown red with the fix
  reverted.
- Mutation-auth inventory: no findings beyond origin/main, which itself fails
  with 24 pre-existing errors.
- Not run: the `.3` server sqlx revoke test.

## Sources

Checked 2026-10-14 against official documentation:

- GitHub installation tokens (one-hour expiry; `repositories`, `repository_ids`, `permissions`):
  https://docs.github.com/en/rest/apps/apps#create-an-installation-access-token-for-an-app
- GitHub revoke installation token:
  https://docs.github.com/en/rest/apps/installations#revoke-an-installation-access-token
- Anthropic Admin API (cannot create keys):
  https://platform.claude.com/docs/en/manage-claude/admin-api
- Anthropic key expiry, Workload Identity Federation:
  https://platform.claude.com/docs/en/manage-claude/authentication
- Anthropic workspace spend limits:
  https://platform.claude.com/docs/en/manage-claude/workspaces#workspace-limits
- Apple `container` (one VM per container; Apple silicon, macOS 26):
  https://github.com/apple/container and
  https://github.com/apple/container/blob/main/docs/technical-overview.md
- Firecracker requires KVM:
  https://github.com/firecracker-microvm/firecracker/blob/main/docs/getting-started.md
- Lima `vz`: https://lima-vm.io/docs/config/vmtype/vz/

Related plans: `2026-10-02-agent-computer-runtime.md` (lease),
`2026-09-07-credential-boundary-deployment.md` (gateway),
`2026-10-09-company-os-mxc-sandbox-assessment.md` (sandbox backends).
Related beads: `hsm-r1bi` (self-refreshing worker identity),
`hsm-harness-known-gaps-tmdw.6` (container hardening).
