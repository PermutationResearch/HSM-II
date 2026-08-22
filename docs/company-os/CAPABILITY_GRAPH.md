# Generated capability graph

`node scripts/company-os-capability-graph.mjs . docs/company-os/capability-graph.v1.json`
scans canonical source seams and emits a deterministic interface → provider →
consumer graph. The generated document is a diagnostic projection: it reports
source provenance, authority/effect/transport metadata, duplicate providers,
and orphan providers, but it does not register code or grant authority.

The current graph covers the reusable runtime seams (`TurnExecutor`,
`Executor`, `ToolExecutionJournal`, `SpillStore`, `Projection`, and
`EventSink`). PostgreSQL ledgers, capability grants, receipts, rollout gates,
and runtime policy remain authoritative. A graph warning is therefore an
investigation signal, not permission to activate an adapter.

The generated artifact is [capability-graph.v1.json](./capability-graph.v1.json).
