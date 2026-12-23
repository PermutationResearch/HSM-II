# code-index

Local code search for agents and people. Finds code by meaning, by keyword and by exact text. Nothing leaves the machine and there is no service to run.

```bash
cargo install --path crates/company-os-code-index
code-index search "where are retries delayed"   # indexes what changed, then searches
code-index grep "fn main"                       # exact text; -e for a regular expression
code-index sync --embed                         # add vectors (needs Ollama)
code-index status
```

Keyword and exact search work immediately. Search by meaning needs vectors from Ollama's `qwen3-embedding:0.6b`. The first pass is slow (about 6 chunks a second on the Mac this was built on) and can be interrupted and resumed.

## Use from an agent

- MCP: run `code-index --root CHECKOUT mcp`. It offers `code_search`, `code_grep` and `code_index_status`, limited to that checkout.
- Company OS: the `workspace_colgrep` tool uses it when `HSM_WORKSPACE_SEARCH_BACKEND=code-index`. See `docs/company-os/colgrep-workspace-search.md`.
- Isolated runs: `scripts/agent-stack.sh` gives an agent its own checkout and index.

## How it works

| Step                                                        | Module                |
| ----------------------------------------------------------- | --------------------- |
| Hash files and folders; find what changed                   | `merkle.rs`           |
| Split files into functions and types with Tree-sitter       | `chunk.rs`            |
| Keep everything in one SQLite file                          | `store.rs`            |
| Turn chunks into vectors, once per distinct chunk           | `embed.rs`, `sync.rs` |
| Merge keyword and vector rankings                           | `search.rs`           |
| Narrow by three-letter sequences, then check the real files | `grep.rs`             |

- **What is stored:** paths, line ranges, hashes, vectors, and word and trigram indexes, in `~/.local/state/code-index/index.sqlite` (or `$CODE_INDEX_DB`), readable only by you. Source lines are not stored. The word index still reveals which words a file contains, so treat the file as private.
- **Results are read from disk.** A chunk that changed since indexing is left out rather than shown wrong.
- **Never indexed:** gitignored files, symlinks, binaries, files over 1 MiB, `.env` files, keys and credential files.
- **Vector search compares every vector.** There is no approximate index. `bench/code-index` measures speed and accuracy.

## Measured accuracy

24 questions with known answers, written before any result was seen, over the 5,452 chunks of `crates/` (2026-12-22, `bench/code-index/result-2026-12-22.json`):

| Mode             | Right file first | In the top 5 | In the top 10 | Mean reciprocal rank |
| ---------------- | ---------------- | ------------ | ------------- | -------------------- |
| keyword          | 9                | 13           | 15            | 0.463                |
| vector           | 9                | 17           | 18            | 0.503                |
| hybrid (default) | 9                | 16           | 19            | 0.510                |

Hybrid finds more than keyword search alone. Its lead over vector search is one question, too small to mean much on 24. Timings in that file come from a debug build on a busy machine, so do not quote them.
