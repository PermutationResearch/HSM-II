# Company OS data lifecycle inventory

**Status:** unapproved inventory; no release authority  
**Reviewed:** 2026-09-15  
**Machine-readable source:**
[`config/company-os-data-lifecycle.v1.json`](../../config/company-os-data-lifecycle.v1.json)

This register makes the privacy surface explicit without turning plans into
deployed controls. It MUST NOT be used as shared-hosted GA release authority.
`planned`, `partial`, `unknown`, and `unapproved` are open states. A retention
period in a plan is not an approved customer policy and does not prove expiry.

## Store coverage

| Store | Class | Current lifecycle truth | Blocking decision or proof |
|---|---|---|---|
| `primary-postgresql` | Primary database | Role/access controls and partial cascades exist; residency, approved retention, and full erasure are open | Residency and retention approval; deletion SLA; exact-candidate erasure |
| `governance-and-run-ledgers` | Append-only ledger | Authoritative evidence is partly tenant-scoped and partly deliberately surviving | Policy for erasure witnesses, external retention, and reconciliation |
| `logs-metrics-and-traces` | Observability | Schemas exist; production sinks, redaction, retention, and erasure are unproven | Sink inventory; redaction test; tenant deletion propagation |
| `prompts-transcripts-and-summaries` | Prompt/transcript | Primary controls are partial; provider and summary copies remain open | Rights review; provider terms; downstream erasure proof |
| `embeddings-and-search-indexes` | Embedding/index | Retrieval boundaries are documented; lifecycle controls are not complete | Index inventory; reindex-on-erasure proof; provider contract |
| `artifacts-objects-and-screenshots` | Object/artifact | Pointer controls cover part of the surface; backing bytes are not proven erased | Object inventory; byte deletion; capture redaction and retention |
| `caches-queues-and-local-state` | Ephemeral state | Non-authoritative by design, but the complete store/key/expiry map is absent | Store inventory; tenant keying; eviction and deletion propagation |
| `eval-fixtures-cassettes-and-reports` | Evaluation fixture | Reproducibility surfaces exist; rights, scanning, retention, and erasure remain open | Provenance/rights inventory; secret/PII scan; evidence erasure |
| `database-backups-and-wal` | Backup | A retention schedule is proposed in the PITR plan, not approved or deployed evidence | Backup policy approval; restore-vs-erasure rule; dated expiry proof |
| `exports-and-external-anchors` | External export | Portable and integrity evidence paths are partial | Destination inventory; export contract; surviving-digest privacy rule |
| `model-tool-and-connector-providers` | External processor | Provider use exists; per-provider lifecycle terms and downstream deletion are not established | Processor inventory; retention/deletion terms; revocation evidence |

## Approval contract

Privacy, security, and product MUST jointly approve each supported deployment
profile. For every store, approval MUST bind:

- data classes and purpose;
- authoritative or derived status and tenant scope;
- physical region or residency rule;
- encryption at rest and key owner;
- named reader and writer principals;
- retention period and legal/policy basis;
- customer export behavior;
- legal-hold behavior and authority;
- deletion SLA, propagation graph, and exception handling; and
- evidence from the exact release candidate and deployed storage configuration.

An `implemented` retention control MUST name both its duration and approved
basis. An `implemented` deletion control MUST name its SLA and propagation
proof. The contract test rejects either claim when those fields are absent.

## Erasure proof required for GA

The proof MUST create uniquely traceable tenant data across every applicable
store, request deletion through the supported product path, wait through the
approved SLA, and verify absence from online reads, retrieval context, caches,
logs, traces, artifacts, indexes, fixtures, exports, and provider-controlled
copies. It MUST separately show how backups age out and whether non-reversible
integrity digests survive under an approved basis. Restore testing MUST prove
that erased data cannot silently re-enter serving state.

Until that proof and the owner approvals exist, PGR-013 remains open for GA.
