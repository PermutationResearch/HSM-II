# Company OS world execution policy — review checkpoint

Pi Durable remains the agent runtime, with OptChat supplying durable memory and context. Company OS owns accepted definitions, world state, authority and receipts. Zeron is the human interface and reaches Company OS through governed tools/broker. World events project into OptChat; Postgres remains authoritative.

The draft patch is based on recovered checkpoint `6f764570` in the clean `tiered-world-call-grants` checkout. Implementation source is in `/private/tmp/tiered-world-call-resume`; this patch preserves it outside disposable storage. The shared root production source was not changed. The reviewed changes are recorded on `codex/tiered-world-call-grants`; nothing was merged or deployed.

Policy: read-only and dry-run automatically; actual world-state writes require a bounded human-issued company-agent grant or an exact one-use approval. Grants bind full accepted-definition snapshot, key prefix, expiry, call/write budgets, issuer authority and agent identity. Definition changes invalidate previous snapshot grants. Prior values are recorded; human undo refuses later writes including ABA/deletion.

A human device principal alone does not exempt writes: Zeron bot chats may carry it. Such calls use the one-use approval fallback. A company-agent standing grant requires authenticated company-agent identity. Pi Durable's outer signed run grant remains a separate required check.

Zeron still needs native World/grant/undo controls and proper agent identity wiring. Existing Console World controls cover definitions and history. World kernel has no external I/O: email/payments need separately governed connectors.

Review corrections now included in the isolated draft:

- Signed, company-bound world calls pass the MCP generic confirmation layer and reach the server's effect-based policy. Unbound calls retain confirmation.
- Pi Durable surfaces exact inner pending/rejected approvals; regression proved red before restoration.
- Verified broker run/task context reaches inner approvals and binds exact approval identity.
- Undo enforces key-count and byte capacity, refuses conflicts, and records refusal receipts. Raw before/after history remains stored for undo but is redacted from public event and governance responses.
- SQL fixture creates an owned private disposable cluster and cannot redirect to an existing database.
- Removed two obsolete byte-identical migration copies from the draft, retaining the existing canonical workflow-promotion and human-authority copies. No existing database was changed.

Cache explanation: [OPTCHAT_CACHE.md](../docs/company-os/OPTCHAT_CACHE.md) distinguishes persisted SQLite memory from temporary provider prefix reuse, and records the latest gist's conformity gaps. Full gist cache conformity and Zeron's native Pi Durable lane are not established.

Verification in this session:

- MCP full suite: 256 passed; focused client suite: 54 passed. Broker exception regression proved red/green. Package build passed.
- Pi Durable typecheck passed. World suite: 25 passed; approval regression proved red/green after source restoration.
- Focused SQL adversarial fixture passed using actual decider functions and both world migrations; misleading PG environment variables could not redirect it. This is not full-schema HTTP verification.
- All 506 migration files applied transactionally to a fresh owned PostgreSQL database after removing the exact duplicates. Initial schema probes required the documented SQLx fixture name and per-migration transaction semantics; corrected final probe passed.
- Focused Pi memory/agent tests: 11 passed, 3 skipped, including real object eviction and restored history. No live provider cache measurements.
- Production Rust library compiled with 13 existing warnings. Seven public HTTP tests passed against all 506 migrations, covering exact one-use approvals, scope/budgets, expiry and conflict refusal, undo capacity, null restoration, and history redaction. Four targeted regressions were proved red by temporarily removing their safeguards: snapshot and revoked-device cases returned 200 instead of 403; key-count undo returned 200 instead of 409; absent-key undo retained JSON null. The other six cases passed. The fixed source was restored byte-for-byte and its hash verified; the first restored ten-case run passed nine and correctly rejected an admin in the new owner-reserved fallback fixture. After correcting that fixture to use an independent active human owner, the final run passed all ten tests (0 failed), including all four restored safeguards. The final production library build passed with the same 13 baseline warnings. The first proof build was stopped by the disk watchdog before tests; source was restored and hash-verified, and only obsolete isolated build outputs were removed for a retry.
- Isolated review-tree shared-tree doctor: 0 fatal, 0 warning. Drift guard: exit 0 with Console dependency/typecheck skip warning. Root documentation checks: doctor 0 fatal/0 warning; drift guard exit 0, TypeScript safety passed, with three warnings concerning unrelated dirty generated/onboarding files.
- Final staged hooks: merge conflicts, case conflicts, large files, Ruff, gitleaks and Rustfmt passed. An initial Rustfmt failure was fixed by removing one extra terminal blank line. YAML, TOML, JSON, ShellCheck and Console Oxlint skipped (no matching files).
- Updated patch applies cleanly to recovered checkpoint 6f764570.
- Verified run/task propagation was reviewed and compiled; a signed broker-to-HTTP runtime fixture was not run.
- Local commit requested after verification. No push, merge or deployment performed. Pre-push hooks and Zeron smoke not run.

The draft migration manifest cleanup was tested only on fresh databases. Existing databases need migration-ledger reconciliation before adopting the cleanup; upgrades were not tested or applied.
