# Research source contracts

`source-truth.mjs` exports JSON Schema objects for the resolved evidence record, immutable session write-back
and final answer envelope, plus the machine-readable authority map. Schemas are code, not generated observations.
The controller validates these contracts locally; it does not fetch the schema URI or ask a model to certify them.

- Evidence keeps its `ev_` content address and `untrusted_source: true`. Retention time is distinct from the
  provider's quote/as-of time in its payload. A receipt proves retained bytes and provenance, not market truth.
- A research turn's write-back commits with its final state and inbox consumption in `sessions.sqlite`.
  An output's evidence id resolves to its full content hash. Missing output references cannot certify a successful
  write-back. A turn with no output records a reason.
- The final `done` envelope names the committed write-back id. Historical turns without this contract are
  explicitly legacy; opening them does not invent or backfill a certification.
- ADR, TAD and case proposals remain proposed. The agent interface has no adoption operation.
- A graph, search index, canvas or agent-memory entry can point to a repo commit or SQLite receipt and its review
  state. It is a derived view, not a new authority.

For an engineering checkpoint, record actual committed output after local checks and the commit:

```text
node web/research/memory/writeback-cli.mjs record
  --session <engineering-session-id>
  --repo . --commit HEAD --base <full-session-start-commit>
  --adr web/research/adr/0001-source-of-truth-and-write-back.md
```

This is an argument template; supply the recorded session id and baseline. A no-output checkpoint uses
`--reason <explanation>`. External proposals use `--review-root <folder>` with `--adr-draft` or `--case-draft`.
The CLI resolves committed blobs or the selected review file, writes only a typed SQLite receipt, and never adopts
a decision, edits a case or runs critic acknowledgment. A nonzero result reports unresolved provenance.

Backups validate receipt hashes and SQLite evidence references. Repository/review outputs are checked when they
are registered and retain their pinned commit/path/hash; verifying a data backup alone does not revalidate external
repositories. The restore report counts those external references separately. Source archives remain a separate,
verified part of the backup process.
