# Research architecture decisions

This directory is the repository home for Research Chat ADRs. Each decision declares its status, scope,
context, decision, consequences and verification. Agent-authored decisions start as **proposed**.
The owner adopts a proposal in a reviewed repository commit. Adoption is distinct from implementing an
authorized change or recording the proposal's hash.

- [0001: Sources of truth and session write-back](0001-source-of-truth-and-write-back.md) — proposed.

Cross-system architecture uses the host workspace's `docs/workspace/tads/` convention. Review-folder
copies and session summaries are navigation aids; they do not supersede these records or SQLite evidence.
