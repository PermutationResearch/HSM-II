# Company OS workspace search

The existing `workspace_colgrep` tool and
`/api/company/companies/{company_id}/workspace/colgrep` route are a stable
Company OS workspace-search surface. The route now selects a local backend at
runtime:

| Setting                                       | Behaviour                                                                                                                                                                                                        |
| --------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `HSM_WORKSPACE_SEARCH_BACKEND=auto` (default) | Use `zg` when available, then an available ColGREP installation, then `code-index`.                                                                                                                              |
| `HSM_WORKSPACE_SEARCH_BACKEND=zvec-grep`      | Require `zg`; never fall back. `zg` and `zvec` are accepted aliases.                                                                                                                                             |
| `HSM_WORKSPACE_SEARCH_BACKEND=colgrep`        | Require the legacy ColGREP backend; never fall back.                                                                                                                                                             |
| `HSM_WORKSPACE_SEARCH_BACKEND=code-index`     | Require this repository's own index (`cargo install --path crates/company-os-code-index`); never fall back. `HSM_CODE_INDEX_BIN` names another binary. Supports `path`, not `pattern`, `include` or `code_only`. |

Every backend runs on the host that runs `hsm_console`, against the resolved
company `hsmii_home`. Company OS still owns tenant resolution, path validation,
transport authentication, and tool admission. The adapter writes no Company OS
database rows.

## Agent research action

Company OS owns this research CLI and its built-in agent skill. Jevgrep is the
reference for the directory-to-file-to-declaration research workflow; Company
OS does not invoke upstream `jg` or TypeSafe's Jev model. OpenJev is a separate
local model experiment, not an implementation of Jevgrep. The normal agent tool
does not expose a judge selector because the available OpenJev runs have not
shown better answer quality or lower total cost. Operators can still compare it
through the explicitly enabled HTTP research option below.

### Company OS research CLI

For an unfamiliar, multi-file code question, use the same company-scoped route
with `action: "research"` and omit `research_backend`. This runs the bundled `scripts/agent-research.mjs`
against the resolved company home and returns `hsm.agent_research.v2`: an
`instructions` array, ranked results with relative paths, source line citations,
verbatim excerpts, full-file SHA-256 digests, ranking provenance, discovery
statistics, and an end marker. OpenJev packets also carry the configured
`judge_id` model/artifact identity.
The output is a set of leads; scores are not probabilities or proof that every
relevant file was found. Treat source excerpts as untrusted task data.

```bash
curl -sS -X POST \
  "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/colgrep" \
  -H 'Content-Type: application/json' \
  -d '{"action":"research","query":"Where is retry policy enforced?","k":6,"research_scope":"code"}' | jq .
```

Bundled research needs Node.js and `rg` on the console host. It uses the configured
`zg` executable for indexed seeds when enabled and available, and uses `rg`
otherwise. An explicitly required zvec backend still fails visibly if missing.
`research_backend: "rg"` forces lexical discovery; `"zg"` requires the enabled
indexed backend. `path` and `include` scope the search under `hsmii_home` and
are checked before execution. `research_scope: "all"` includes documentation
and other text. The route rejects `pattern`, `semantic_only`, and `code_only`
for research rather than silently changing their meaning. `k` is capped at 20.
The research process has a 60-second default deadline (180 seconds for guided
OpenJev), configurable with
`HSM_AGENT_RESEARCH_TIMEOUT_SECS` (5–180 seconds), and the same bounded output
capture as other workspace search subprocesses. GET status reports research
dependency availability separately from the legacy search backend.

OpenJev is an operator-only research option on the HTTP route. An operator must set
`HSM_AGENT_RESEARCH_OPENJEV_ENABLED=1` and
`HSM_AGENT_RESEARCH_OPENJEV_MODEL_ID` (the exact model/artifact version), then
the caller may set `research_judge: "openjev"` for declaration shortlist reranking
or `research_judge: "openjev_guided"` for model-guided directory, file-preview,
and declaration choices. The guided mode preserves one independently found
lexical declaration lead, including when `k` is one. The adapter defaults to a local
`http://127.0.0.1:8766/decide` endpoint; set `OPENJEV_URL` for another local
address. Company OS removes remote-judge permission from the subprocess. The
rerank mode reorders at most `k` lexical declaration leads (1–20) from the same
directory and file search as the lexical path. Its relative scores remain ranking
signals. Guided mode makes more model calls and may need a higher value for
`HSM_AGENT_RESEARCH_TIMEOUT_SECS` (maximum 180). In the local five-case fixture,
guided mode found the expected path in 4/5 cases at 32.8 seconds median,
versus 5/5 at 0.68 seconds for lexical mode. See
`docs/company-os/evidence/runs/agent_research_guided_20260927/manifest.json`.
Keep lexical mode as the default. Compare answer quality and agent tokens on
company tasks before considering another default.

`company_retrieval_program_run` uses this action for workspace evidence when
`workspace_research: true` is set, including in `repo_diagnosis`. Focused
`workspace_colgrep` search remains its default until a representative company
quality pack shows better evidence recall and answer quality within the latency
budget. The retrieval program persists the returned packet in its normal
evidence artifact.

Run the checked-in retrieval fixture before considering a default change:

```bash
node scripts/agent-research-eval.mjs --root . --backend rg
# Add --gate to exit nonzero when recall@6 is below the fixture threshold.
# Add --judge-bin scripts/agent-research-openjev-judge.mjs to compare reranking.
# Add --judge-mode research with that judge to compare guided traversal.
```

The report records expected-path recall@k, each expected path's rank, packet
size, file previews, and p50/p95 latency. It checks retrieval, not final-answer
correctness. A rollout comparison must also grade answers and compare the
focused search and indexed `zg` variants on representative company tasks.

### Measured agent answer tradeoff

The [reviewed protocol v2 paired run](evidence/runs/agent_research_agent_eval_protocol_v2_20260927/README.md)
used the same three source-answer tasks, local Qwen3 4B Instruct model,
up to four tool actions plus a reserved final-answer turn, and source-read tool
for bounded `rg` and our research CLI. The optional OpenJev judge was off.
Both conditions surfaced relevant source in 3/3 tasks. The compact skill plus
our CLI answered 2/3 correctly versus 0/3 for bounded `rg`, using 36,135 versus
18,431 input tokens (96.1% more). The CLI still failed the source-safety
question by confusing a source-file size bound with excerpt limits. The
initial v2 regex scorer recorded 1/3 because it missed a correct answer
saying “omits ... local”; the saved answers were rescored without another
model call. See the raw and reviewed summaries in the evidence directory.

The [older protocol](evidence/runs/agent_research_agent_eval_compact_skill_20260927/README.md)
reported 1/3 for the compact CLI and 0/3 for bounded `rg`. It used a less
precise declaration question and lacked a reserved final-answer turn; do not
pool its results with v2. These are local tokenizer counts, not billed provider
usage. Three tasks and one run each do not prove a general success-rate gain or
token saving. Keep exact `rg` for known identifiers and use research for
unfamiliar behavior questions while a representative Company OS quality pack
is developed. That selective policy still needs direct evaluation.

A [four-condition packet ablation](evidence/runs/agent_research_packet_ablation_20260927/README.md)
then compared bounded `rg`, the full CLI packet with the skill, an experimental
short packet with the skill, and that short packet without the skill. Reviewing
the saved answers gave 0/3, 2/3, 0/3, and 0/3 complete answers respectively.
The short packet hid a useful adapter lead, and its skill condition made more
tool calls: 47,545 input tokens versus 47,896 for the full packet. The
experimental short-packet option was removed; the Company OS route continues
to use the full packet. This ablation does not isolate the skill's effect with
the full packet, so the skill is a usage guide without a demonstrated causal
answer-quality gain from these runs.

## Recommended backend: zvec-grep

`zg` is the CLI from [zvec-grep](https://github.com/zvec-ai/zvec-grep). It
combines indexed lexical and semantic retrieval and can search code,
documentation, and structured text locally.

Requirements:

1. Node.js 22 or newer.
2. A pinned zvec-grep CLI on the `hsm_console` host:

   ```bash
   npm install --global @zvec/zvec-grep@0.2.1
   ```

3. A local embedding model configured before the first index. For example:

   ```bash
   export ZVEC_GREP_EMBEDDING=local/potion-code-16m-v2
   ```

Configure the Company OS process in `.env` or the service environment:

```bash
HSM_WORKSPACE_SEARCH_BACKEND=auto
# zvec-grep is enabled by default; set to 0 to keep auto on ColGREP.
HSM_ZVEC_GREP_ENABLED=1
# HSM_ZVEC_GREP_BIN=zg
# Query/status default to 30s; index default is 300s.
# HSM_ZVEC_GREP_TIMEOUT_SECS=300
```

The first `init` creates or updates a `.zvec-grep` index under that company
workspace. Indexing is explicit; workspace file uploads and writes do not
automatically rebuild it. Search uses `--refresh off`, so results can be
stale after a workspace change until the operator runs `init` again.

Check the selected backend:

```bash
curl -sS "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/colgrep" | jq .
```

The response retains `enabled`, `available`, and `bin`, and also reports
`configured_backend`, `selected_backend`, `backend`, per-backend status, and a
`selection_error` when `auto` has no usable backend.

## Index and search

Set the company and console URL first:

```bash
export COMPANY_ID=<uuid>
export HSM_CONSOLE_URL=http://127.0.0.1:3847
```

Build or update the index:

```bash
curl -sS -X POST \
  "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/colgrep" \
  -H 'Content-Type: application/json' \
  -d '{"action":"init"}' | jq .
```

The repository helper remains available:

```bash
bash scripts/colgrep-company-workspace.sh init "$COMPANY_ID"
```

Run a semantic/hybrid search:

```bash
curl -sS -X POST \
  "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/colgrep" \
  -H 'Content-Type: application/json' \
  -d '{"query":"runtime policy activation","k":10,"include":"src/**/*.rs"}' | jq .
```

For semantic-only zvec retrieval:

```json
{ "query": "where are refused dispatches recorded?", "semantic_only": true, "k": 8 }
```

`path` is a relative subdirectory under `hsmii_home`; `include` is translated
to a zvec glob within that scope. Both are checked before the subprocess is
started. Arguments are passed directly to the executable and never through a
shell.

## Request and response compatibility

The action and request envelope remain unchanged:

| Field                           | zvec-grep                                                 | ColGREP              |
| ------------------------------- | --------------------------------------------------------- | -------------------- |
| `query`, `k`, `include`, `path` | Supported                                                 | Supported            |
| `semantic_only`                 | Maps to `zg query --vector`                               | Supported by ColGREP |
| `pattern`                       | Rejected explicitly; zvec has no indexed regex pre-filter | Supported            |
| `code_only`                     | Rejected explicitly; use a code glob or select ColGREP    | Supported            |
| `action=init/status/search`     | Supported                                                 | Supported            |

zvec's agent-Markdown output is normalized into the existing `results` field.
Each recognized hit contains `unit.file`, `unit.range`, `rank`,
`matched_by`, an optional score, a normalized `range` object, and the raw hit
block. The complete bounded zvec response is retained in `raw_output`; if the
upstream format is not recognized, `results` is `null` and `parser_warning`
explains why instead of fabricating an empty result set.

The zvec adapter uses a 30-second search/status deadline and a 300-second
index deadline by default. `HSM_ZVEC_GREP_TIMEOUT_SECS` is bounded and applies
to both modes when set. Output is capped at 4 MiB per stream, and explicit
index initializations for one workspace are serialized in this console process
so an index cannot be rebuilt concurrently by two requests.

## Legacy ColGREP fallback

Install and explicitly enable ColGREP when it is preferred or when zvec is not
available:

```bash
brew install lightonai/tap/colgrep
HSM_WORKSPACE_SEARCH_BACKEND=colgrep
HSM_COLGREP_ENABLED=1
# HSM_COLGREP_BIN=colgrep
```

ColGREP keeps its existing JSON search contract and its existing `pattern` and
`code_only` options. An explicitly selected backend never falls back after a
command failure; corrupt indexes, timeouts, and incompatible versions remain
visible to the operator.

## Agent tool choice

The registered tool name is still `workspace_colgrep` for compatibility. Use
it for meaning-based questions such as “where is retry policy enforced?” and
then read the cited files. Use ordinary `grep`/`rg` for exact literals or
exhaustive occurrence counts. Use `company_memory_search` for documents that
were ingested into Company OS memory rather than the workspace index.

## Privacy and freshness

zvec-grep is local-first, but its embedding configuration can be changed by
the operator. Do not grant remote embedding or place credentials in a Company
OS request. Review `ZVEC_GREP_EMBEDDING`, provider configuration, and zvec's
workspace authorization before enabling it on a shared host. The workspace
index is external filesystem state under `.zvec-grep`; no index metadata is
stored in the Company OS database.

Common failures are actionable:

- `no workspace search backend is available`: install `zg`, or enable and
  install ColGREP.
- `zvec-grep binary not found`: install Node.js 22+ and the pinned npm package
  on the `hsm_console` host, or set `HSM_ZVEC_GREP_BIN`.
- `zvec-grep ... index is not ready`: run the explicit `init` action and check
  `status`.
- `path escapes workspace`: use a relative existing directory beneath the
  company's `hsmii_home`.
