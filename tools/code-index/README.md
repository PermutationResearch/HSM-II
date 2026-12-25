# code-index

Local code search for agents and people. Finds code by meaning, by keyword and by exact text. Nothing leaves the machine and there is no service to run.

Written in [Blood](https://github.com/anomalyco/blood) 0.0.19. It replaces the Rust version in `crates/company-os-code-index` and reads and writes the same index file.

```bash
bash tools/code-index/build-native.sh             # once: Tree-sitter and its nine grammars, as C
cd tools/code-index && blood build -o code-index
code-index search "where are retries delayed"     # indexes what changed, then searches
code-index grep "fn main"                         # exact text; -e for a regular expression
code-index sync --embed                           # add vectors (needs Ollama)
code-index status
```

Keyword and exact search work immediately. Search by meaning needs vectors from Ollama's `qwen3-embedding:0.6b`. The first pass is slow (about 6 chunks a second on the Mac this was built on) and can be interrupted and resumed.

While vectors are being computed, a search waits for the pieces before it and takes about 0.8 seconds in all. If a loaded model has not answered after 2 seconds, a default search ranks by words only and says so. `--mode vector` waits for its answer.

It builds on macOS, where it uses the SQLite that comes with the system.

## Use from an agent

- MCP: run `code-index --root CHECKOUT mcp`. It offers `code_search`, `code_grep` and `code_index_status`, limited to that checkout.
- Company OS: the `workspace_colgrep` tool uses it when `HSM_WORKSPACE_SEARCH_BACKEND=code-index`.
- Isolated runs: `tools/agent-stack` gives an agent its own checkout and index.

## How it works

| Step                                                        | File                          |
| ----------------------------------------------------------- | ----------------------------- |
| Hash files and folders; find what changed                   | `merkle.blood`                |
| Split files into functions and types with Tree-sitter       | `chunk.blood`, `syntax.blood` |
| Keep everything in one SQLite file                          | `store.blood`, `sql.blood`    |
| Turn chunks into vectors, once per distinct chunk           | `embed.blood`, `sync.blood`   |
| Merge keyword and vector rankings                           | `search.blood`                |
| Narrow by three-letter sequences, then check the real files | `grep.blood`                  |
| Commands, and the server for agents                         | `main.blood`, `mcp.blood`     |

- **What is stored:** paths, line ranges, hashes, vectors, and word and trigram indexes, in `~/.local/state/code-index/index.sqlite` (or `$CODE_INDEX_DB`), readable only by you. Source lines are not stored. The word index still reveals which words a file contains, so treat the file as private.
- **Results are read from disk.** A chunk that changed since indexing is left out rather than shown wrong.
- **Never indexed:** gitignored files, symlinks, binaries, files over 1 MiB, `.env` files, keys and credential files.
- **Vector search compares every vector.** There is no approximate index. `bench/code-index` measures speed and accuracy.
- **Reading takes no lock.** The index is locked for writing only when a file changed, so any number of agents can search at once.
- **Copies count once.** A piece of code is shown in its shortest place. As in Git, a checkout inside the checkout is not part of it.
- **Not Stencil's parallel walker.** Listing the folders of a large checkout takes 38 ms, so it could save 30 at most, for ignore rules shared between threads.
- **Not Stencil's own SQLite.** `bsqlite` cannot read a word index that keeps no text, and took 30 ms against 11 ms to count the pieces of a large checkout.
- **C code:** Tree-sitter, its grammars and SQLite are C. `native/bridge.c` is the only C written here. `build-native.sh` takes the grammars from the crates pinned in the root `Cargo.lock` and checks their checksums.

## Tests

```bash
blood test                  # the parts, with a stand-in for the embedding model
node --test cli.test.mjs    # the built program, from outside; CODE_INDEX_BIN picks another one
bash reference/check.sh     # FTLC rebuilds a C checker; hashes and grep lines must match
```

The reference checker is a separate C program. FTLC compiles it with the same Tree-sitter crates and SQLite. `reference/check.sh` fails when a file hash, a chunk hash, or a literal grep line differs from `code-index`. The published FTLC binary is x86-64 Linux. On the Mac, run that script in an E2B sandbox, or build FTLC from source.

## Compared with the Rust version

Measured 2026-12-23 on one Mac, both as optimized builds.

|                                                          | Result                                                   |
| -------------------------------------------------------- | -------------------------------------------------------- |
| Whole repository: 38,418 files, 457,629 chunks           | same files, lines and hashes                             |
| 5,356 vectors, 68 of them computed fresh by each         | same bytes                                               |
| 198 searches over `crates/`                              | same hits, order and scores                              |
| 147 exact and regular expression greps over `crates/`    | same lines                                               |
| First index of `research/` (27,251 files), two runs each | Blood 93 s and 94 s, Rust 131 s and 197 s                |
| Most memory during that index                            | Blood 157 MB, Rust 83 MB                                 |
| Six processes creating one new index at once             | Blood never failed in 60 rounds; Rust failed in 12 of 25 |

On a checkout of 11,229 files (three old copies of it, 27,190 files, were indexed before), medians of five to nine:

|                                            | Before                  | Now    |
| ------------------------------------------ | ----------------------- | ------ |
| `search`, both signals                     | 4,788 ms (Rust version) | 150 ms |
| `status`                                   | 573 ms (Rust version)   | 80 ms  |
| `grep` while other programs used the index | 160 s (Rust version)    | 0.12 s |

`bench/code-index/history.mjs` asks 240 times for a file that a past commit changed, from the commit's subject (`history-2026-12-23.json`). The default search puts one first 146 times, and 200 times in the first five; before the ranking was tuned on half of these questions it was 135 and 189.

Two ranking ideas were replayed on 452 such questions on 2026-12-23 and not kept. Matching word endings ("retries" finds "retry") helped keyword search a little (+0.020 mean reciprocal rank, 95% interval -0.001 to +0.041) but added nothing to the default search, and made the 24 plain questions below worse. Letting a file's other hits count for 20% gave the default search +0.008 (0.000 to +0.015), and +0.003 (-0.028 to +0.033) on 48 fresh questions about `crates/`.

Accuracy on 24 questions with known answers over the 5,489 chunks of `crates/` (`bench/code-index/result-2026-12-23.json`). The Rust version scored the same; since then the default search went to 11, 16, 19 and 0.538:

| Mode             | Right file first | In the top 5 | In the top 10 | Mean reciprocal rank | Median time |
| ---------------- | ---------------- | ------------ | ------------- | -------------------- | ----------- |
| keyword          | 8                | 13           | 15            | 0.430                | 25 ms       |
| vector           | 9                | 17           | 18            | 0.503                | 61 ms       |
| hybrid (default) | 10               | 16           | 19            | 0.526                | 70 ms       |

Hybrid finds more than keyword search alone. Its lead over vector search is one question, too small to mean much on 24.

Measured on this repository on 2026-12-23: both stored the same 457,629 rows,
and 147 `grep` cases gave the same answers. Those took 1,584 s in total with
the Rust program and 159 s with this one. A first index took 146 s and 74 MB in
Rust, 187 s and 157 MB here; a repeat sync 1.9 s and 1.8 s.
