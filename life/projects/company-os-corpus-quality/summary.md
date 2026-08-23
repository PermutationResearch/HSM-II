# Company OS corpus quality

Active project to turn private, redacted Codex and Claude work history into
bounded searchable evidence and reviewed Company OS improvements.

Current durable state:

- The private SQLite corpus index is retained durably and searchable through
  `company_os_private_corpus_search`. The privately retained normalized JSONL
  snapshot contains 4,270 conversations and 423,598 events; it is 11
  conversations newer than the current search index.
- The 81-record quality pack is review-only source evidence: 25 memory, 25
  skill, 6 eval, and 25 documentation proposals.
- Six synthetic failure-mode evals passed through Company OS/Ox Alpha.
- Two portable repo skills and five operator-documentation scopes were
  promoted on 2026-08-23. Both skills then passed realistic forward-use cases
  and were promoted into canonical tenant `company_skills` with system-origin
  governance receipts.
- Ten reviewed memory dispositions are stored in `items.yaml`. Nine are
  source-backed scoped invariants; the FrankenSQLite licensing item is an
  explicit deferral pending a fresh upstream check.

Authoritative review packet:
`docs/company-os/CORPUS_DERIVED_PROMOTION_REVIEW.md`.
