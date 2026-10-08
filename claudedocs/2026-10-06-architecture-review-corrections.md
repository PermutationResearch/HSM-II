# Architecture review corrections — 2026-10-06

Replacement text for sections of the 238-section Company OS architecture review
(sections 1–230 delivered) whose claims were wrong or have gone stale. Each
block replaces the named section's verdict paragraph in the reviewer's format.
Everything not listed here was not re-reviewed. Sections 231–238 were never
reviewed.

Checked against `integrate/p0-consolidation` at `7c0ec183` plus the changes
noted per section.

## 6. Context engine — first paragraph unchanged; replace the last sentence

The resolver's comments say authorization happens upstream; the HTTP handler
does resolve a principal and derive role from that identity. That boundary
needs to stay explicit as the resolver grows. `src/company_os/context.rs` is
tracked and currently modified in the shared working tree, so line-level
details may change before they are committed.

*Was:* "This file is untracked in the current working tree." It is tracked
(`git ls-files` lists it); the working-tree copy is modified.

## 15. SDK — append

`company-os-sdk` is a git submodule. Its working tree currently carries
uncommitted changes (including the `context/resolve` additions noted in
section 19), so what is "public" depends on which submodule commit is pushed
and pinned.

## 19. Developer experience — replace bullet A

* **A — Context for an existing agent:** The authenticated context-resolution
  route exists in the server (`context.rs`). The `company-os-sdk` submodule's
  working tree adds `/api/company/companies/{company_id}/context/resolve` to
  the OpenAPI contract and to both the TypeScript and Python clients, but those
  changes are not committed in the submodule. Until they are committed,
  published, and pinned, external developers cannot rely on them. This should
  become the simplest integration path.

*Was:* "I found no context/resolve entry in the public OpenAPI contract or
SDK."

## 25. Sandboxing and execution — append

One profile leaked authority across its boundary: the vendor CLI lane injected
the deployment-wide `HSM_EXECUTOR_CONTROL_TOKEN` into the environment of the
executor MCP server that the model-driven CLI starts. That token reached
elicitation responses (`POST /elicit/respond`), host shell, Python and
code-mode sessions, and Company OS MCP calls. The lane now receives only a
per-run token: random, hash-stored, bound to company, run, task, attempt and
clone root, expiring with the run's deadline, and accepted only for code-only
`POST /execute` with a fixed working directory and timeout. Fixed in
RUN_TOKEN_COMMIT.

## 105. Context caching — replace the third sentence

The repository has closed one of the gaps it previously recorded: since
`c6ef0b91` (2026-09-28), persistent memory entry and chunk vectors record
their embedding space, surface, and source digest; retrieval uses a vector
only when its digest matches current content, and backfill re-embeds missing,
wrong-space, or stale vectors (`company_memory_hybrid.rs`). Remote tool-schema
revision invalidation is still not established.

*Was:* "persistent vectors lack equivalent content/model revision fencing,"
cited from `evidence-replay-and-cache-boundaries.md`, which predated the fix.
That doc has been corrected in DOCS_COMMIT.

## 127. SDK redesign — replace the second and third sentences

The repository has two JavaScript-family SDKs: `sdk/javascript` provides
helpers for the governed extension lifecycle, while `company-os-sdk/typescript`
and `company-os-sdk/python` are general Company OS clients (see sections 15 and
186). The redesign is therefore a narrowing of the existing general client
around the small API concepts above, not new work.

*Was:* described a general client for context, runs and actions as future
work, contradicting sections 15 and 186.

## 144. CLI execution — replace "governed tools remain outside the CLI's direct control"

Governed tools are reached only through the executor MCP server. Until
RUN_TOKEN_COMMIT, that server ran inside the CLI's process tree holding the
shared executor control token, so the model could reach host-control routes
directly. It now holds a per-run token limited to code-only `POST /execute`.
Separately, the MCP evidence journal lived in the CLI's writable scratch tree,
so the model could forge or delete evidence. The executor now journals
run-token executions itself and the host collects them through a control-only
close route (EVIDENCE_PR).

## 210. Tenant deletion — correct one anchor

The conflicting runbook claim is at
`docs/security/key-management.md:143`, not line 133.

## Correction to the meta-review of this document

The meta-review said sections 105 and 224 both repeated the stale vector
fencing gap. Section 224 does not: it discusses the process-wide embedding
cache and the opt-in eval cache, and its claims stand. Only section 105 needed
correcting.
