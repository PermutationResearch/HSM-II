# HSM-II / Company OS vs Semantica

**As of:** 2026-08-09  
**Semantica revision inspected:**
[`7dce9f1b69d83d0a077d3a785532af0d69b00018`](https://github.com/semantica-agi/semantica/commit/7dce9f1b69d83d0a077d3a785532af0d69b00018)

## Executive answer

These systems are adjacent, not substitutes.

- **HSM-II / Company OS is an agent operating system and company control plane.** It owns work:
  companies, tasks, goals, agents, runs, leases/checkouts, workflows, human gates, spend, policy,
  evidence, evaluation, promotion, recovery, and the operator console.
- **Semantica is a graph-native knowledge, context, and decision-accountability layer.** It turns
  sources into knowledge/context graphs, extracts entities and relations, supplies graph/vector
  retrieval, records decisions, tracks W3C provenance, runs deterministic graph reasoning, manages
  ontologies, and exports to semantic/graph ecosystems.

The shortest accurate positioning is:

```text
Semantica: Sources -> semantic graph -> reasoning/provenance -> context and audit
HSM-II:    Intent  -> governed work graph -> agent execution -> evidence and improvement
```

They meet at **memory, decisions, provenance, policy, and graph-shaped context**. Semantica is much
deeper on formal knowledge representation. HSM-II is much deeper on actually operating agents and
governing changes to a company.

## Capability comparison

| Dimension | HSM-II / Company OS | Semantica | Bottom line |
|---|---|---|---|
| Primary job | Operate a company of human and AI workers | Build and query an accountable semantic context layer | Different layer of the stack |
| Canonical model | PostgreSQL operational graph keyed by `company_id` | In-memory/file-backed `ContextGraph`, plus swappable RDF/LPG/vector stores | HSM models work authority; Semantica models knowledge |
| Work execution | Tasks, checkout/lease, agent runs, dispatch, worker lanes, handoffs, recovery | Reproducible data pipelines; the shipped worker loop is currently a poll/sleep shell | HSM is the execution system |
| Multi-agent | Durable roster, task ownership, agent-run lifecycle, scoped context, dispatch and governance | Shared in-process graph, save/load handoff, or conversation namespaces; external agent framework expected | Semantica coordinates context, not workers |
| Memory/context | Canonical company memory, hybrid retrieval, scopes, summaries, provenance, promotion, memory edges | `AgentContext`, vector + graph retrieval, entity extraction, GraphRAG, decision precedent search | Strong overlap; Semantica is semantically richer |
| Knowledge graph | Typed memory edges and JSON-LD export are derived from canonical rows | First-class context/KG APIs, traversal, analytics, RDF and labeled-property-graph backends | Semantica is far ahead here |
| Ontology/standards | Small HSM JSON-LD vocabulary; no native OWL/SHACL/SKOS/SPARQL reasoning plane | OWL, SHACL, SKOS, SPARQL, RDF/JSON-LD, ontology generation/versioning/editor | Clear Semantica advantage |
| Reasoning | LLM/harness composition, deterministic operational gates, selectors, evaluators | Rete, Datalog, SPARQL, deductive/abductive and temporal graph reasoning with explanations | Different reasoning: operational vs symbolic |
| Provenance | Run/evidence/governance ledgers, principal binding, terminal receipts, promotion receipts | W3C PROV-O entity/activity/agent lineage, source ranges, checksums/hash chain, export | Complementary provenance models |
| Policy/governance | Authenticated principals, tenancy, authorization, `requires_human`, budgets, holds, promotion gates | Decision-rule evaluation, policy versions/exceptions, SHACL constraints | HSM governs authority; Semantica governs semantic validity/decision consistency |
| Temporal model | Operational rows plus narrow event sourcing for task state; temporal/versioned memory | Valid-time graph nodes/edges, bi-temporal facts, snapshots and graph change management | Semantica is richer for facts; HSM is stricter for work transitions |
| Connectors | Operational connectors, tool/action adapters, company ingestion paths | Broad document/data/stream ingestion plus Snowflake, Databricks, graph/vector stores | Semantica has broader knowledge-ingestion coverage |
| Operator product | Company Console for work, agents, runtime, quality, governance, spend and workflows | Knowledge Explorer for graph, ontology, decisions, provenance and analytics | Complementary consoles |
| Security/multitenancy | Company-scoped APIs, principal tokens, tenant transactions/RLS, database-role separation | Explorer explicitly has no authentication; no first-class tenant authority model found | Do not expose Semantica directly as Company OS authority |
| Self-improvement | Trace/failure capture, candidate generation, replay/effect gates, governed apply/rollback, quality ratchet | Evaluation package is documented as future; no comparable runtime promotion loop found | HSM advantage |

## What Semantica concretely has that HSM-II does not

### 1. A genuine semantic-web and graph interoperability layer

Semantica implements RDF and labeled-property-graph paths, SPARQL, JSON-LD/RDF/OWL exports, and
adapters for Neo4j, FalkorDB, Apache AGE, Neptune, Oxigraph and other stores. HSM-II has a useful
JSON-LD interchange vocabulary and typed `memory_edges`, but its own architecture explicitly keeps
that graph as a **derived view** of PostgreSQL operational truth. It is not currently a general
knowledge-graph platform.

### 2. Ontology lifecycle and validation

Semantica has OWL generation, SHACL validation, SKOS vocabulary management, ontology versions and
Explorer surfaces. HSM-II has schemas, policy contracts, capability references and a small JSON-LD
vocabulary, but not a comparable formal ontology toolchain.

### 3. Deterministic symbolic graph reasoning

Semantica ships Rete, Datalog and SPARQL reasoners, graph traversal/analytics, and explanation/
reasoning-provenance objects. HSM-II's deterministic logic is concentrated in operational gates,
task admission, selectors, database constraints and evals. It does not derive new company facts via
a general symbolic reasoner.

### 4. End-to-end semantic ingestion

Semantica's pipeline covers parsing, normalization, chunking, entity/relation/event/triplet
extraction, entity resolution, conflict detection and provenance-preserving deduplication. HSM-II
has artifact/chunk/vector ingestion and connectors, but the semantic-extraction and reconciliation
surface is not as broad or coherent.

### 5. Standards-shaped data provenance

HSM-II has stronger operational receipts in many places, but Semantica offers a reusable W3C
PROV-O model for entities, activities and agents, source locations/quotes, lineage traversal and
RDF export. That interoperability is absent from most HSM evidence ledgers.

## What HSM-II concretely has that Semantica does not

### 1. A durable autonomous-work control plane

Company OS has task state, dependencies, checkout and leases, worker dispatch, agent runs, recovery,
handoffs, terminal settlement, workflow definitions, and a single operator-visible work ledger.
Semantica's pipeline orchestrator processes data sources, not a company backlog. Its `worker.py`
currently just polls and sleeps, and its `/build` HTTP route returns an accepted response without
calling `build_knowledge_base()`.

### 2. Authority, tenancy and economic governance

HSM-II binds actions to authenticated principals, company scope, database tenant context,
authorization/delegation, budgets, spend, human-required gates and immutable receipts. Semantica's
policy engine validates decision attributes and records policy versions/exceptions, but that is not
an authorization or action-admission boundary. Its Explorer warns that it has no authentication.

### 3. Governed learning and runtime promotion

Company OS captures failures and traces, generates prompt/tool/skill candidates, gates them,
requires explicit authority where needed, measures effects and rolls back. It also maintains an
absolute quality ratchet. Semantica improves knowledge and graph state, but does not appear to own
an equivalent evidence-to-runtime-policy promotion loop.

### 4. Operational product surfaces

The Company Console is designed around operating work: task/goal/agent status, live runs, approvals,
quality, spend, workflows and recovery. Semantica's Explorer is designed around inspecting and
editing graphs, ontologies, provenance and decisions.

## Important maturity caveats

Semantica is not vaporware. The repository is active, MIT-licensed, has public v0.6.0 releases, and
contained 347 Python implementation files and 246 Python test files at the inspected revision.
The exact commit had successful published build, security, CodeQL, documentation and packaging
checks. A local Python byte-compilation pass also succeeded.

However, maturity varies by surface:

- the GitHub `CI` workflow builds the Python package and tests/builds the Explorer frontend, but it
  does **not** execute the repository's Python `pytest` suite;
- the REST `/build` route is a stub;
- the `semantica-worker` entry point does not consume a queue or execute tasks yet;
- the CLI labels some command groups as foundation placeholders;
- several backends/providers contain explicit placeholder or not-implemented paths;
- the default `ContextGraph` is process-local, while durable provenance defaults to in-memory unless
  a SQLite path is supplied;
- `state_at()` filters nodes/edges by validity windows; it should not be confused with a globally
  transactionally replayable event log;
- Explorer is intentionally unauthenticated unless protected externally.

So the fair assessment is **substantial graph/semantic SDK with uneven platform hardening**, not a
drop-in enterprise Company OS.

## Recommended architectural response

Do **not** replace Company OS with Semantica and do not let it become a second authority ledger.
Evaluate it as a derived intelligence service behind the existing memory arbitration contract:

```text
Postgres Company OS (authority)
    -> outbox / versioned projection
    -> Semantica graph + ontology + provenance service (derived)
    -> advisory facts, conflicts, precedents, reasoning paths
    -> governed proposal / memory promotion / task creation
    -> Postgres Company OS (accepted authority)
```

The highest-value experiments are:

1. **Semantic memory projection:** project `company_memory_entries`, `memory_edges`, tasks, goals,
   runs and evidence into a Semantica context graph; measure whether multi-hop retrieval beats the
   current hybrid memory path on a fixed eval pack.
2. **PROV-O export:** map HSM principals/runs/tools/artifacts/receipts to PROV entities, activities
   and agents for portable audit bundles, while retaining native receipts as authority.
3. **Ontology and SHACL gate:** define a small Company OS ontology for task, goal, DRI, capability,
   policy, evidence and decision; use SHACL as an advisory validation gate before promotion/import.
4. **Conflict/entity ingestion:** use Semantica's extraction, entity resolution, contradiction and
   deduplication pipeline for connector documents before facts enter the promotion queue.
5. **Symbolic advisory reasoner:** evaluate Datalog/Rete rules for policy impact, missing evidence,
   dependency propagation or decision precedent. Emit proposals with a reasoning trace; never grant
   the reasoner direct mutation authority.

I would **not** adopt Semantica's worker, server shell, multi-agent coordination examples, or
unauthenticated Explorer as runtime foundations. HSM-II already has the more appropriate execution,
tenancy, governance and operator substrate.

## Integration risks

- **Split brain:** Semantica decisions or graph mutations must not silently become company truth.
- **Semantic provenance vs authority provenance:** PROV-O lineage proves where data came from; it
  does not prove that an authenticated principal was authorized to mutate an operational field.
- **Python dependency weight:** Semantica's default dependencies include PyTorch, Transformers,
  spaCy, sentence-transformers, FAISS and scientific/visualization libraries. Isolate it as an
  optional service or batch adapter rather than loading it into the Rust control plane.
- **Tenant/security boundary:** add company-scoped namespaces, authenticated service calls,
  per-company storage and outbound policy before using real company data.
- **Replay and deletion:** define idempotent projection versions, tombstones and rebuild behavior;
  saving an in-memory graph file is not equivalent to Company OS transactional recovery.
- **Backend parity:** Semantica supports many graph/vector backends, but explicit placeholder and
  not-implemented paths mean each chosen adapter needs a contract test before promotion.

## Verdict

Semantica is best understood as a potential **semantic intelligence subsystem for HSM-II**, not a
competitor to the whole Company OS. It is ahead of HSM-II in ontologies, semantic-web standards,
graph-native reasoning and formal data provenance. HSM-II is ahead in the harder operational plane:
durable multi-agent work, authority, tenancy, budgets, approvals, receipts, runtime recovery,
evaluation and governed self-improvement.

The strategic opportunity is to combine them without merging authorities: **Semantica helps the
company know and explain; HSM-II decides what may run and records what actually happened.**

## Sources

### Semantica primary sources

- [Repository README and positioning](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/README.md)
- [Architecture and full data pipeline](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/ARCHITECTURE.md)
- [Package manifest and dependency/back-end matrix](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/pyproject.toml)
- [`ContextGraph` implementation](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/semantica/context/context_graph.py)
- [Provenance manager](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/semantica/provenance/manager.py)
- [Provenance storage backends](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/semantica/provenance/storage.py)
- [Policy engine](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/semantica/context/policy_engine.py)
- [REST server, including stub `/build`](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/semantica/server.py)
- [Worker entry point](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/semantica/worker.py)
- [Multi-agent guide](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/docs/guides/multi-agent.md)
- [Explorer application and authentication warning](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/semantica/explorer/app.py)
- [CI workflow](https://github.com/semantica-agi/semantica/blob/7dce9f1b69d83d0a077d3a785532af0d69b00018/.github/workflows/ci.yml)
- [Public releases](https://github.com/semantica-agi/semantica/releases)
- [Checks for the inspected commit](https://github.com/semantica-agi/semantica/commit/7dce9f1b69d83d0a077d3a785532af0d69b00018/checks)

### HSM-II primary sources

- [`docs/company-os/world-model-and-intelligence.md`](../docs/company-os/world-model-and-intelligence.md)
- [`docs/company-os/intelligence-layer-dri-alignment.md`](../docs/company-os/intelligence-layer-dri-alignment.md)
- [`docs/company-os/CANONICAL_PRODUCT_PATH.md`](../docs/company-os/CANONICAL_PRODUCT_PATH.md)
- [`docs/company-os/TASK_OS_SYSTEM_MAP.md`](../docs/company-os/TASK_OS_SYSTEM_MAP.md)
- [`docs/company-os/knowledge-representation.md`](../docs/company-os/knowledge-representation.md)
- [`docs/company-os/memory-arbitration-contract.md`](../docs/company-os/memory-arbitration-contract.md)
- [`docs/company-os/SELF_IMPROVEMENT_CLOSED_LOOP.md`](../docs/company-os/SELF_IMPROVEMENT_CLOSED_LOOP.md)
- [`docs/company-os/DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md`](../docs/company-os/DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md)
- [`src/company_os/http_tasks.rs`](../src/company_os/http_tasks.rs)
- [`src/company_os/work_package_governance.rs`](../src/company_os/work_package_governance.rs)
- [`src/company_os/agent_runs.rs`](../src/company_os/agent_runs.rs)
- [`migrations/20260411100000__memory_graph_versioning_provenance.sql`](../migrations/20260411100000__memory_graph_versioning_provenance.sql)

## Verification notes

- External source archive and metadata fetched on 2026-08-09.
- Semantica source byte-compilation passed with Python 3 using an isolated pycache directory.
- Published checks for the pinned commit were inspected through the GitHub API; 12 check runs were
  present and successful, while the legacy combined commit-status endpoint reported `pending` with
  zero status contexts. The individual check runs are the relevant evidence.
- The Semantica Python test suite was **not** run locally because its optional/default dependency
  stack was not installed. The inspected CI workflow does not run it either.
- No HSM-II runtime tests were run because this task was a read-only comparison; only this report
  and the required task-trail entry were edited.
- The DeepAPI cited-research call required by the selected research playbook failed with
  `missing_api_key` and incurred no reported debit; the report therefore relies on primary sources.
