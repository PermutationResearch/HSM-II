# HSM-II Native Spine Implementation Plan

> **For Hermes:** Use subagent-driven-development skill to implement this plan task-by-task.

**Goal:** Make Company OS the working native spine for workers, memory, skills, external adapters, and governed messaging while preserving historical `native_hermes` data.

**Architecture:** Consolidate existing mature runtime paths behind explicit HSM-owned contracts. Additive migrations make `company_skills` canonical and provide a durable gateway event ledger; pure Rust contract types keep native, external, vendor CLI, MCP, and browser adapters on one protocol; memory search returns citation-ready evidence without replacing the existing hybrid engine.

**Tech Stack:** Rust 2024, Axum, Serde, SQLx/PostgreSQL, existing Company OS governance and receipt helpers, Node contract tests.

---

### Task 1: Freeze Native Worker Identity

**Objective:** Make `hsm_native_worker` the canonical operator identity while retaining `native_hermes` as the persisted compatibility token.

**Files:**
- Modify: `src/company_os/rlm_repl.rs`
- Modify: `src/company_os/execution_controller.rs`
- Test: inline Rust tests in both modules

**Steps:**
1. Add failing tests for every accepted alias and the canonical/persisted identity pair.
2. Run focused tests and confirm the new identity-contract assertion fails.
3. Add shared constants/helpers without rewriting historical values.
4. Run focused tests and confirm they pass.

### Task 2: Define the HSM Adapter Protocol

**Objective:** Expose one validated manifest contract for native, external, Codex, Claude, Gemini/OpenCode-compatible vendor, MCP, and browser workers.

**Files:**
- Create: `src/company_os/adapter_protocol.rs`
- Modify: `src/company_os/mod.rs`
- Modify: `src/company_os/http_api.rs`
- Modify: `src/company_os/external_adapter.rs`
- Modify: `src/company_os/vendor_cli_lane.rs`
- Test: inline unit tests in `adapter_protocol.rs`

**Contract shape:**
```rust
pub struct AdapterManifest {
    pub adapter_id: String,
    pub execution_mode: AdapterExecutionMode,
    pub capabilities: AdapterCapabilities,
    pub required_permissions: Vec<AdapterPermission>,
    pub transcript: TranscriptContract,
    pub artifacts: ArtifactContract,
    pub receipts: ReceiptContract,
}
```

**Steps:**
1. Write manifest validation/catalog tests and watch them fail because the module is absent.
2. Implement serializable enums and manifests with fail-closed validation.
3. Add `GET /api/company/adapters` and `GET /api/company/adapters/:adapter_id`.
4. Project the external adapter's existing contract through the shared manifest.
5. Run focused tests.

### Task 3: Make `company_skills` Canonical

**Objective:** Persist and validate HSM skill metadata, permissions, tools, artifacts, eval fixtures, governance class, and promotion evidence while keeping `SKILL.md` as an import/export source.

**Files:**
- Create: `migrations/20260811020000__hsm_company_skill_contract.sql`
- Create: `src/company_os/company_skills.rs`
- Modify: `src/company_os/mod.rs`
- Modify: `src/company_os/http_api.rs`
- Modify: `src/company_os/http_companies.rs`
- Modify: `src/company_os/workspace_catalog.rs`
- Test: inline validation tests and migration contract test

**Steps:**
1. Write failing validation tests for governance classes, permission/tool declarations, eval fixtures, and promotion evidence.
2. Add backward-compatible columns with constrained defaults and a content hash/version contract.
3. Implement canonical input validation plus contract discovery/validation/upsert endpoints.
4. Mark Hermes and AgentSkills imports with explicit import format/provenance rather than canonical ownership.
5. Return canonical fields from existing company skill list/bank APIs.
6. Run unit and SQLx-focused tests.

### Task 4: Promote Memory Evidence to the Product Contract

**Objective:** Preserve the current shared/private/document/graph/supersession/hybrid engine while making search results directly citable.

**Files:**
- Modify: `src/company_os/company_memory.rs`
- Modify: `src/company_os/company_memory_hybrid.rs`
- Modify: `src/tools/company_os_tools.rs`
- Test: inline memory citation envelope tests

**Steps:**
1. Write a failing test for deterministic `[memory:<uuid>]` citation tokens and supporting chunk provenance.
2. Use the existing hydrated hybrid matches in search responses instead of discarding evidence after ranking.
3. Include memory ID, score channels, lineage, supporting chunk IDs/text/source labels, and citation token.
4. Update the memory-search tool contract to instruct consumers to cite returned tokens.
5. Run focused memory tests and retrieval contract checks.

### Task 5: Add the Company OS-Governed Gateway

**Objective:** Turn inbound platform messages into durable Company OS task/thread events and route outbound side effects through policy, an outbox, and receipts.

**Files:**
- Create: `migrations/20260811030000__company_os_governed_gateway.sql`
- Create: `src/company_os/gateway.rs`
- Modify: `src/company_os/mod.rs`
- Modify: `src/company_os/http_api.rs`
- Test: inline unit tests and SQLx gateway lifecycle tests

**Steps:**
1. Write failing tests for platform normalization, idempotency, inbound routing, and outbound state transitions.
2. Add append-only gateway events plus thread/task mapping and constrained outbound projection tables.
3. Implement authenticated inbound ingestion with canonical authority revalidation and task creation/reuse.
4. Implement governed outbound queue, claim, completion/failure, and receipt endpoints.
5. Add adapter-ready payload/transcript/artifact references without embedding provider credentials.
6. Run focused gateway tests.

### Task 6: Integrate, Document, and Verify

**Objective:** Prove the five pillars are reachable from the live Company OS router and accurately documented.

**Files:**
- Modify: `docs/company-os/HSM_NATIVE_SPINE.md`
- Modify: `docs/AGENT_SKILLS.md`
- Modify: `config/company-os-truth.json`
- Add/update: focused Node contract tests under `scripts/`

**Steps:**
1. Add static contract tests for live router wiring, schema fields, compatibility tokens, and gateway receipts.
2. Run `cargo fmt --check` only on new files and surgically changed regions where possible.
3. Run focused Rust tests, migration tests, Node contract tests, `agent-red-squigglies`, and `shared-tree-doctor --attribute`.
4. Run a final read-only spec review, then a code-quality review.
5. Record exact green, failed, and blocked evidence in the task trail.

## Acceptance Criteria

- New surfaces identify the native worker as `hsm_native_worker`; persisted `native_hermes` remains accepted and unchanged.
- Memory search emits stable citation-ready evidence backed by current hybrid retrieval, provenance, chunks, and lineage.
- `company_skills` stores and validates the full HSM contract; imported skill formats are provenance-labelled compatibility inputs.
- One adapter registry describes capabilities, permissions, execution mode, transcript, artifacts, and receipts for every supported worker family.
- Gateway ingress is idempotent and task/thread/event-backed; egress is policy-admitted, durable, claimable, and receipt-backed.
- Live router/static contract checks pass, and any unavailable SQLx/full-suite verification is reported without being presented as green.

