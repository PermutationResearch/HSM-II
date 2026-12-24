# Local agent coding stack

**Date:** 2026-12-22 · **Branch:** `feat/local-code-index` · **Owner decisions:** free and local instead of Turbopuffer; build on ovnfs, vibemon and Tern; drive the work through Beads.

## Goal

An agent on this Mac can find code by meaning, by keyword and by exact text; work in its own checkout; run untrusted commands in a microVM; and hand back a reviewed diff. No code, vector or query leaves the machine.

**Done means:** from one command, an agent gets an isolated checkout with a fresh index, finishes a task, passes the operator's check, and leaves a diff that has not touched the source tree.

## Reference design, and what changes locally

| Cursor-style part                     | Here                                                                                                                          | Reason                                    |
| ------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------- |
| Merkle tree of SHA-256 hashes         | Same (G1)                                                                                                                     | Cheap change detection                    |
| Tree-sitter chunking                  | Same (G2)                                                                                                                     | Chunks match functions and types          |
| Turbopuffer namespaces                | One SQLite file, one namespace per checkout (G3)                                                                              | Free, local, no service to run            |
| Dense + BM25, fused with RRF          | Same (G4)                                                                                                                     |                                           |
| Hosted embedding model                | Ollama `qwen3-embedding:0.6b`, already installed (G3)                                                                         |                                           |
| Instant Grep                          | Trigram index, then confirm against the file (G5)                                                                             |                                           |
| No plaintext on the server            | Store keeps hashes, paths, line ranges, vectors and contentless word indexes; text is read from disk and hash-checked (G4)    | A stale index can never show wrong lines  |
| Teammate index copy, simhash, proofs  | **Not built.** Vectors are keyed by chunk hash and shared by all namespaces, so a second checkout re-embeds only what differs | One user, one machine                     |
| Sync every few minutes                | `watch` (G6)                                                                                                                  |                                           |
| Path obfuscation                      | **Not built**                                                                                                                 | The index is on the same disk as the code |
| Cloud agents (Anyrun)                 | vibemon microVMs behind the existing `SandboxProvider` (G9)                                                                   |                                           |
| Model router, multi-agent coordinator | **Already in Company OS** (`model_gateway`, subagent grants)                                                                  | No second router                          |

Not used: **dquickts** (no durable-JavaScript need yet) and **abkit** as a separate dependency (omp and Tern already use it when it is installed).

## Known constraints

- Measured 2026-12-22 on this Mac: about 6.6 chunks/s to embed with other builds running, and 17 s for the first call while the model loads. A repository of 45,000 chunks therefore takes roughly two hours the first time. Keyword and exact search must be complete before any vector exists.
- 16 GB RAM and a nearly full disk. New code stays out of the root crate, which needs about 7 GB to compile.
- vibemon publishes no macOS binary. The program must be built from source with a pinned nightly toolchain (2.2 GB). Its release does include a ready-made aarch64 guest kernel and agent (`vmon-assets-aarch64.tar.gz`, 16 MB), so Docker is not needed.
- When this plan was written, no benchmark compared `oc persist` with roboomp. The recorded `oc persist` run used scripted model replies, and its own notes say no quality claim follows. G10 runs the comparison before choosing.

## Phase 1: code index

New workspace crate `crates/company-os-code-index`, binary `code-index`. It does not depend on the root crate or Postgres.

### G1 Merkle change detection

Walk a checkout with gitignore rules, hash files with SHA-256, and derive directory hashes from sorted child names and hashes. The root hash names an exact state of the checkout. Skip re-reading a file when its size, times and inode match; the walk visits every file's metadata anyway, so files are compared directly rather than folder by folder. Never follow symlinks; skip binaries, files over 1 MiB, and likely secrets (`.env*`, private keys).

**Accept:** an unchanged tree reports no changes; an edit, add, delete and rename each report exactly the affected files; an ignored or secret file never enters the tree.

### G2 Syntax-aware chunking

Tree-sitter for Rust, Python, JavaScript, TypeScript/TSX, Go, Java, C and C++. A chunk is a function, type or similar unit; oversized units split at child boundaries; small neighbours merge. Other text files, and files that fail to parse, use line windows.

**Accept:** chunks cover every non-blank line exactly once, in order; a one-function edit changes only that function's chunk hash.

### G3 Local store and embedding cache

SQLite in WAL mode under the user's state directory, mode 0600. Vectors are keyed by (model, chunk hash) and shared across namespaces. Embedding runs in batches, commits after each batch, and resumes after interruption. If Ollama is down, indexing still finishes and status reports what is missing.

**Accept:** a second checkout of the same content makes zero embedding calls; killing the embedder loses at most one batch; no source line can be found in the database file.

### G4 Hybrid search

BM25 over identifier-aware words, plus exact cosine scan, fused by reciprocal rank (k = 60). Results are path and line range. The client reads the lines from disk and drops any hit whose content hash no longer matches.

**Accept:** results state which signals found them; a file edited since indexing is never shown with stale text; search works with no vectors.

### G5 Exact search

Trigram index narrows candidate files; each candidate is then checked against the file on disk. Queries under three characters fall back to a scan.

**Accept:** output equals a full scan on the same tree, for literal and regular-expression queries.

### G6 Background sync

`code-index watch` repeats the sync on an interval (default 180 s) under a per-namespace lock.

**Accept:** an edit becomes searchable by keyword within one interval; two watchers cannot corrupt one namespace.

### G7 Agent access over MCP

`code-index mcp` serves `code_search`, `code_grep` and `code_index_status` over stdio, restricted to the root it was started with.

**Accept:** a scripted MCP client completes initialize, list and call; a path outside the root is refused.

### G8 Retrieval benchmark

Fixed queries with known answers over this repository. Compare keyword, vector and hybrid by recall@5, recall@10 and latency, with queries written before results are seen.

**Accept:** results and the command to reproduce them are committed. Hybrid stays the default only if it beats keyword alone.

### G13 Company OS search backend

`src/company_os/colgrep_bridge.rs` already chooses between two outside search tools, zvec-grep and ColGREP. Neither is installed on this Mac. Add `code-index` as a third backend, so company agents reach it through the existing `workspace_colgrep` tool, route and permission checks. Do not add a second route.

**Accept:** with `HSM_WORKSPACE_SEARCH_BACKEND=code-index`, the existing route returns results from the index; a company cannot search outside its own home folder; the other two backends behave as before.

## Phase 2: isolation

### G9 vibemon sandbox provider

Build vibemon from a pinned commit onto the LaCie drive, then add `VibemonProvider` beside `LocalProcessProvider` in `crates/company-os-remote-exec`. Share the ovnfs checkout into the VM with `ovnfs share` and `vmon --remote-fs`. Network off by default.

**Accept:** the exec server's grant, timeout and teardown checks pass against a real microVM; a command in the VM cannot read the Mac's home folder; destroy leaves no VM behind.

**Built (2026-12-22):** vibemon v0.4.1 (`4023d599`), started directly as `vmon vmm`, without its server or templates. The guest has no shell, so the checks live in their own test file, `tests/vibemon.rs`, with a compiled probe instead of the shell scripts the local tests upload. Run them with `scripts/vibemon-sandbox-check.sh`. Details: `docs/company-os/remote-execution-backend.md`. Coding agents still run on the host (G11): the guest has no compilers or tools to work with yet.

### G11 Agent run command

`scripts/agent-stack.sh run <task>`: open an ovnfs checkout, sync its index, start the agent, run the operator's check, and print the diff. It never applies the diff by itself. The agent is told the `code-index` commands in its task, because `oc persist` has no option to add an MCP server for one run. A sandbox rule refuses writes to the source folder.

**Accept:** the source tree is byte-identical after a run; a failed check gives a nonzero exit and keeps the checkout for inspection.

**Corrected (2026-12-22):** the first version could not run a single command with the real agent. The omp extension in `tools/omp-extensions` already puts each shell command in a sandbox, and macOS refuses a sandbox inside another one. The tests missed it because they replaced the agent. Now that extension confines the agent's shell commands, and a test runs the real agent with a scripted model. omp's own edit tools are outside that sandbox, so the script warns if the source changed during the run instead of preventing it. The same sandbox keeps the agent from reaching Ollama on this computer, so its `code-index search` finds text matches only, without vectors. A replacement agent (`AGENT_STACK_LOOP`) and the final check still run under the stricter rule.

## Phase 3: agent loop and surface

### G10 Choose the agent loop

Run `oc persist` and roboomp on the same fixed tasks, model, spending limit and checks. Report pass rate, cost and time. Until then G11 uses `oc persist`, because it is installed and needs no GitHub bot account.

**Accept:** a committed table with raw run records, and a decision that follows from it.

**Status (2026-12-22):** done. `oc persist` stays the default. Hidden tests passed: `oc persist` 7/12 and roboomp 6/12, which is no real difference. With two fixes, `oc persist` took a median 76 s against 193 s and about a third of the cost. Tables, records and limits are in `bench/agent-loops`.

### G12 Tern surface

Add index status, search and "start agent run" to `integrations/tern-companyos`, calling the same commands.

**Accept:** each action works from the Tern palette and shows failures as text.

## Port to Blood (2026-12-23)

The owner asked for this stack, and the parts of Stencil's and omp's tools we use, in Blood. It is on branch `feat/code-index-blood`, in `tools/`; `tools/README.md` lists the programs and what each replaces. G12 (index status, search, start an agent) is the Agent page of the desktop app `desk`, not a Tern panel. G13's code is committed, and its exact calls work with the Blood `code-index`; the live route itself has not been tried, because that needs a rebuilt `hsm_console`. `br` and `bv` stay installed until the owner switches them with `bash tools/install.sh --old-names`. roboomp is not ported, because G10 kept `oc persist`.

## Order

G1 → G2 → G3 → G4 → G5 → G7 → G6 → G8, then G11, G13, G9, G10, G12. G9 is independent of the index and can start once disk space allows.

## Risks

| Risk                               | Response                                                           |
| ---------------------------------- | ------------------------------------------------------------------ |
| First embedding pass slows the Mac | Batches, resumable, a `--max-chunks` limit, never automatic        |
| Exact vector scan gets slow        | Measure in G8; add an approximate index only past a measured limit |
| Vector search does not help        | G8 decides; keyword plus exact search stands alone                 |
| vibemon will not build here        | G11 runs on the existing Seatbelt sandbox meanwhile                |
