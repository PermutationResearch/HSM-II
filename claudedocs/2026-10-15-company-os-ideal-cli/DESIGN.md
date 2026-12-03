# The ideal Company OS CLI — research and design

Date: 2026-10-15. Status: **proposal, nothing implemented.** Evidence is the
current source (paths below) plus external research (URLs inline).

## 1. Where we are

Company OS already has a serious operator CLI. Its core is sound, and its edges
are ragged.

**Keep these strengths:**
- The server's canonical payload is the default output, and the typed stderr
  errors are `approval_required`, `company_os_api_error`, and `company_os_cli_error`.
- `--dry-run` runs the real handler, including pre-reads, then captures the
  mutation (`cli.ts:1135-1150`).
- `--confirm` is explicitly *not* an approval. The server enforces principal,
  spend, and Gate checks.
- `--idempotency-key` is sent as the `Idempotency-Key` header.
- Login is PKCE or device-code, and only a refresh token is stored, in the keychain or a 0600 file.
- `events --follow` and `task run --watch` stream NDJSON and stop on the
  canonical terminal flag.
- The CLI and the MCP server share one transport, `createCompanyOsToolHandlers`
  (`client.ts`, 84 handlers).

**Pain, verified in source:**

| # | Problem | Evidence |
|---|---------|----------|
| P1 | There are two layers under one name. `status`, `doctor`, `chat`, and `run` mean different things in each. The operator `status` and `doctor` cannot be reached from a checkout. | `scripts/company-os:79`, CLI_REFERENCE.md "Two layers" |
| P2 | There are two bin spellings, `companyos` and `company-os`, and the docs mix them. | `package.json` bin |
| P3 | Every error exits 1: usage errors, auth, approval-required, 404, 409, and 5xx. | `cli.ts:1493` |
| P4 | The CLI does not detect a TTY or honor `NO_COLOR`. Pretty JSON is the default even for a human. `--json` is *rejected* on most commands but accepted on `mcp`. | `grep isTTY` finds nothing; CLI_REFERENCE.md |
| P5 | Flags are inconsistent. The company is `--company` on some commands and `--company-id` on others. `--quiet` works only on some commands. Pagination (`--limit/--offset`) is missing on several lists. There is no cursor and no `--all`. | `cli.ts:361`, `mcp-cli.ts:74-78` |
| P6 | `--help` after any command prints the whole monolithic help. There is no per-command help. | `cli.ts:355-358` |
| P7 | Completions are zsh only. They come from a hand-kept `COMMAND_SURFACE` that already drifts: it lacks `action` and `--through-seq`. | `cli.ts:456`, `cli-completions.ts:11-76` |
| P8 | At least three hand-rolled parsers. One global `BOOLEAN_OPTIONS` set leaks across commands. | `cli.ts:236`, `mcp-cli.ts`, `action-cli.ts` |
| P9 | The CLI verbs (`cli.ts`), MCP schemas (`tool-definitions.ts`), Rust vocabulary (`operator.rs`), and completions are four definitions that drift. For example, `operator.rs:317` marks Pause `Unsupported`, but the CLI ships `run pause`. | as cited |
| P10 | **The refresh token is single-use, so concurrent invocations log the machine out.** Agents parallelize tool calls, so this breaks agent use of the CLI. | `scripts/company-os-today.mjs:11` |
| P11 | Useful operator functions live outside the CLI. `today` (what needs me), run dump, readiness, map, and native doctor are separate `.mjs` and `.sh` scripts. | `scripts/company-os-*.mjs` |
| P12 | The launcher rebuilds `dist/` only when it is *missing*, not when it is stale. A stale build silently hides `src/` changes. | `scripts/company-os:48-52` |

**Measured:** a warm `node dist/company-os-cli.js --help` takes about 0.16–0.20 s,
against about 0.04 s for bare `node -e 0`. Startup is not the bottleneck today,
so it does not justify a rewrite.

## 2. What "ideal" means (research consensus)

Sources: clig.dev, the Heroku CLI style guide, `gh` formatting, kubectl,
Terraform and Pulumi plan/preview, clispec.dev (a v0.3 candidate), Anthropic's
*Writing tools for agents*, OpenAI's function-calling guide, and the Arize
MCP-vs-CLI eval. The full citation list is in §7.

1. **stdout is data, stderr is everything else.** On a TTY, output is for a
   human. Off a TTY, it is JSON. `--json` is accepted everywhere. Honor
   `NO_COLOR` and `TERM=dumb`.
2. **The CLI describes itself.** `schema` and `<cmd> --help --json` work
   offline and without auth. They return every command's args, flags, effects
   (read-only, idempotent, or mutating), output kind, and exit codes. Algolia
   and clispec.dev both converge on this.
3. **Errors are actionable and typed.** Each failure kind has a stable exit
   code. The error JSON on the final stderr line carries `kind`, `message`,
   `hint` (the exact next command to run), and `retryable`. "Pending approval"
   is an outcome, not a crash.
4. **The CLI never blocks an agent.** It prompts only when stdin is a TTY. Every
   prompt can be answered with a flag. `--no-input` and `COS_NO_INPUT=1` fail
   fast with the missing flag named.
5. **Risk-scaled confirmation and plan→apply.** Every mutation supports
   `--dry-run`. A risky action returns a plan with a digest, and apply must
   present that digest. Terraform documents no stale-plan guarantee, so Company
   OS binds the digest itself, and approvals already bind digests server-side.
6. **Token-lean defaults.** Output is concise by default and `--detail` adds
   more. Names appear next to ids. Lists have default limits and resumable
   cursors. `--fields` selects fields. Anthropic measured concise responses at
   about one third of the tokens.
7. **One source of truth generates the CLI parser, help, completions,
   `schema`, MCP tool definitions, docs, and the agent skill file.** This
   removes drift (P7, P9).
8. **CLI plus a short skill beats a wide MCP surface for coding agents.** In
   the Arize eval correctness was a wash, but MCP cost more than 6× on hard
   tasks. Zechner replaced 13–18k tokens of MCP definitions with a README of
   about 225 tokens. Keep MCP for non-shell clients, remote/OAuth use, and
   non-developers.
9. **Agent onboarding is one command:** Stripe's `stripe agent setup --client
   claude-code|codex|cursor [--json|--status]`.
10. **An escape hatch exists:** `gh api METHOD PATH`, with pagination. It is
    still governed, because the server enforces policy.

## 3. Target shape

**One name: `company-os`, aliased `cos`.** `companyos` stays as a deprecated
alias that warns once on stderr. **One parser:** the TypeScript CLI owns every
verb, and the shell launcher becomes a thin exec into it.

```
cos                       # TTY: "what needs me" summary + top commands. Non-TTY: help JSON.
cos today                 # pending approvals, blocked/failed runs, at-risk obligations, spend alerts
cos status                # ONE answer: stack health + signed-in principal + bound company + MCP grant
cos doctor [--check stack|auth|server|mcp|codex]   # merged; nonzero exit lists failed checks

cos up | down | logs      # top-level aliases of `cos stack up|down|logs`
cos stack install|upgrade|rollback|uninstall|purge

cos login | logout        # unchanged semantics
cos company list|use|show
cos task  list|show|create|assign|run|cancel|events
cos run   list|show|events|timeline|diff|pause|resume|steer|rewind|replay|fork|select-winner
          #   `ps` → `run list`; `inspect/what/why` → `run show`; launcher dump → `run show --full`
cos approval list|show|approve|reject       # `approvals` kept as alias of `approval list`
cos receipt  list|show|verify
cos verify   task|run
cos memory   search
cos usage | cost | stats
cos mcp      status|tools|connectors|serve
cos agent    setup --client claude-code|codex|cursor|omp [--status] [--json]
             # writes MCP config (today's `connect`) AND a short CLI skill file
cos api      GET|POST PATH [-f k=v] [--input @file|-] [--all]   # escape hatch, mutations need --confirm
cos schema   [CMD]          # offline, versioned command tree
cos completion bash|zsh|fish
```

Every verb is noun→verb. The old spellings (`ps`, `inspect`, `what`, `why`,
`approvals`, `connect`) stay as documented aliases. None of them is removed.

### Global flags (on every command, from one table)

| Flag / env | Meaning |
|---|---|
| `--json` / `--format json\|table\|ids\|ndjson` | `table` is the default on a TTY and `json` everywhere else. `--table` and `--quiet` stay as aliases. |
| `--fields a,b,c` | Project fields from list and show payloads. A bare `--fields` lists the available ones. |
| `--company ID_OR_SLUG` / `COS_COMPANY` | One spelling. `--company-id` is kept as an alias. |
| `--limit N`, `--cursor C`, `--all` | Every list command takes these. The output carries `next_cursor`. |
| `--dry-run`, `--confirm`, `--idempotency-key K` | Unchanged semantics. On a TTY without `--confirm`, the CLI shows the dry-run plan and prompts y/N instead of failing. |
| `--no-input` / `COS_NO_INPUT=1` | Never prompt. Off a TTY this is implied. |
| `--no-color` / `NO_COLOR` | Standard behavior. |
| `--detail` | Full payload. The default is concise. On a TTY the concise view is a table. Off a TTY the default stays the canonical payload, so existing agents and scripts keep working. |

### Exit codes (published in `cos schema`)

| Code | Kind | Retryable |
|---|---|---|
| 0 | ok | — |
| 1 | generic / unexpected | no |
| 2 | usage (bad flag or argument) | no |
| 3 | auth_required / session_expired | no. The hint is `cos login`. |
| 4 | confirmation_required (`--confirm` missing) | no. The hint is the same command with `--confirm`. |
| 5 | approval_pending (the server parked the action for a human) | no. The hint is `cos approval show ID`. |
| 6 | not_found | no |
| 7 | conflict (409, idempotency or stale digest) | no |
| 8 | policy_denied (403, Gate, spend) | no |
| 9 | unavailable (network or 5xx) | **yes** |
| 10 | check_failed (`doctor` or `verify` drift) | no |

The stderr error JSON gains two fields, `hint` and `retryable`. The existing
`error` field keeps its values, so current parsers do not break.

## 4. The one structural change: a command spec

Add `src/cli-spec/`, a declarative table defined with zod, since zod is already
a dependency. Each entry holds:

```ts
{ id: "approval.approve", path: ["approval","approve"], aliases: [["approval","decide","--decision","approved"]],
  args: z.object({ approvalId: z.string().uuid(), reason: z.string().optional() }),
  effects: "mutating", requiresConfirm: true, idempotency: "optional",
  output: { kind: "data", listPath: null, tableColumns: [...] },
  handler: "company_os_decide_workflow_approval", mcpTool: true,
  summary: "...", examples: ["cos approval approve 0f3… --reason 'Checked draft' --confirm"] }
```

The following are all generated from this table:
- the argv parser, which replaces the `parseCliArgs` if-chain and the three parsers (P8)
- per-command `--help` and `--help --json` (P6)
- `cos schema` (§2.2)
- completions for bash, zsh, and fish (P7)
- the MCP `tool-definitions.ts` entries for commands marked `mcpTool` (P9)
- the `CLI_REFERENCE.md` command tables
- the agent skill file written by `cos agent setup`

A contract test diffs the spec against the Rust `operator_vocabulary()` output
and fails when a disposition disagrees. That test would have caught the Pause
drift.

**Why TypeScript rather than a Rust rewrite now:** the 20k-line client already
holds hard-won auth and keychain code and 35 test files, and its startup is
about 0.2 s. A Rust `clap` single binary remains a valid *later* option for
installs without Node. The spec makes that port mechanical. Do not start with it.

## 5. Fix first: the concurrent-refresh race (P10)

Agents run tool calls in parallel, so today two concurrent `cos` invocations can
both spend the single-use refresh token, and the machine gets logged out.
Fix it client-side:
- Hold an advisory file lock (`cli-refresh.lock`, 0600, next to the
  credential) across the refresh call.
- Cache the short-lived access token in memory and in a 0600 file with
  `expires_at`. Readers reuse it until about 30 s before expiry.
- After the lock is acquired, re-read the credential, because another process
  may have rotated it already.

This needs no protocol change. It needs a regression test that spawns N
parallel refreshes and must fail without the lock.

## 6. Phasing

| Phase | Scope | Breaking? |
|---|---|---|
| **0 — safety** | Refresh lock and access-token cache (P10). The launcher rebuilds when `src` is newer than `dist` (P12). | No |
| **1 — contract** | Exit-code map, `hint`, and `retryable`. `--json` accepted everywhere. TTY detection and `NO_COLOR`. `--no-input`. | Exit codes change from 1 to specific codes. Document it as a CLI contract change. |
| **2 — spec** | The `cli-spec` table, generated parser, per-command help, `schema`, and bash, zsh, and fish completions. Port commands family by family, with the existing `cli.test.ts` as the parity oracle. | No (aliases kept) |
| **3 — unify** | The launcher forwards everything to one parser. Collisions are resolved: `status` and `doctor` merge, and `run show --full` replaces the launcher dump. `cos` alias. `today` promoted from `company-os-today.mjs`. | Launcher `status` output changes |
| **4 — agents** | `agent setup` (MCP config plus skill file), `api` escape hatch, `--fields`, `--all`, cursors. MCP tool definitions generated from the spec, with a vocabulary drift test. | No |
| **5 — later** | Dynamic id completion (cached and time-bounded), an inbox TUI over `today`, `trigger` sandbox events, and an evaluation of a Rust single binary. | — |

Phases 0 and 1 are small and independent. Phase 2 is the big lever. Every later
phase gets cheaper once the spec exists.

## 7. Sources

- clig.dev: https://clig.dev/ · NO_COLOR: https://no-color.org/
- Heroku CLI style: https://devcenter.heroku.com/articles/cli-style-guide
- gh formatting: https://cli.github.com/manual/gh_help_formatting · gh api: https://cli.github.com/manual/gh_api · gh env: https://cli.github.com/manual/gh_help_environment
- Stripe agent setup: https://docs.stripe.com/cli/agent/setup · triggers: https://docs.stripe.com/stripe-cli/triggers
- kubectl jsonpath: https://kubernetes.io/docs/reference/kubectl/jsonpath/ · API concepts (cursors, dry-run): https://kubernetes.io/docs/reference/using-api/api-concepts/ · kubectl diff: https://kubernetes.io/docs/reference/kubectl/generated/kubectl_diff/
- Terraform plan: https://developer.hashicorp.com/terraform/cli/commands/plan · Pulumi preview: https://www.pulumi.com/docs/iac/cli/commands/pulumi_preview/
- clispec (v0.3 candidate, unstable): https://clispec.dev/
- Algolia CLI for agents: https://www.algolia.com/blog/engineering/we-rewrote-the-algolia-cli-for-ai-agents
- Rewrite your CLI for agents: https://justin.poehnelt.com/posts/rewrite-your-cli-for-ai-agents/
- Anthropic, writing tools for agents: https://www.anthropic.com/engineering/writing-tools-for-agents · code execution with MCP: https://www.anthropic.com/engineering/code-execution-with-mcp
- OpenAI function calling: https://developers.openai.com/api/docs/guides/function-calling
- Zechner, MCP vs CLI: https://mariozechner.at/posts/2025-11-02-what-if-you-dont-need-mcp/ · Arize eval: https://arize.com/blog/mcp-vs-cli-skills/ · Zuplo: https://zuplo.com/blog/2026/01/14/cli-or-mcp · Ronacher: https://lucumr.pocoo.org/2025/8/18/code-mcps/
- clap_complete (dynamic completion is `unstable-dynamic`): https://docs.rs/clap_complete/latest/clap_complete/
- Stainless CLI (experimental): https://www.stainless.com/docs/targets/cli · Speakeasy (alpha): https://www.speakeasy.com/docs/cli-generation · Restish: https://rest.sh/

**Not verified:** the oclif 12-factor article (HTTP 403); the CLIs of flyctl,
Vercel, Linear, Railway, Supabase, and Tailscale; jj's op-log; the `AI_AGENT`
and `CLAUDECODE` agent-detection env vars (known only from third-party
libraries, so use them for output tuning only, never for authorization); and
Node versus Rust startup figures beyond the local measurement above.
