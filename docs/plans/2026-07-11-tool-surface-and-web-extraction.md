# Unified Tool Surface And Web Extraction Implementation Plan

> **For Hermes:** Use subagent-driven-development skill to implement this plan task-by-task.

**Goal:** Make HSM-II tools schema-rich and structurally composable across registry, MCP, catalog, CLI, skills, and workflows, then upgrade Company OS web extraction to a Markdown-first, observable, agent-readable pipeline.

**Architecture:** Keep the Rust `Tool` trait and Company OS governance/runtime as the authoritative execution plane. Add backward-compatible descriptors and structured results, project those records into external surfaces, and preserve the existing approval, effect, credential, SSRF, receipt, and task-ledger boundaries. Web extraction remains a governed native tool; only its content cascade and observability improve.

**Tech Stack:** Rust 1.84, serde/serde_json, Axum, Clap, reqwest, Postgres Company OS, TypeScript MCP server, Node contract tests, VitePress docs.

---

### Task 1: Canonical tool descriptor and structured result

**Objective:** Add a backward-compatible descriptor containing input/output schemas and policy metadata, plus structured JSON in `ToolOutput`.

**Files:**
- Modify: `src/tools/mod.rs`
- Modify: `src/tools/registry.rs`
- Modify: `src/tools/mcp_bridge.rs`
- Test: inline unit tests in the same modules

**Steps:**
1. Write tests asserting default descriptors preserve existing tool names/input schemas, optional output schemas appear in registry projections, and MCP `structuredContent` survives as JSON.
2. Run focused tests and confirm RED because descriptor/structured data do not exist.
3. Add `ToolDescriptor`, safety/effect annotations, optional `output_schema`, examples/instructions/suggested actions, descriptor hashing, and `ToolOutput.data` while preserving `result`.
4. Validate structured output against the supported JSON-Schema subset before returning it from the registry; invalid structured output must become a failed tool result with evidence.
5. Run focused tests, `cargo check --lib`, and existing registry tests.

### Task 2: Structured dependent tool-program state

**Objective:** Make declared previous-output references in tool programs operational and schema-aware.

**Files:**
- Modify: `src/harness/tool_program.rs`
- Test: inline unit tests in `src/harness/tool_program.rs`

**Steps:**
1. Write failing tests for `${inputs.name}`, `${steps.step_id.data.path}`, missing references, structured conditions, and final output validation.
2. Run the focused test and confirm RED.
3. Change step results from string-only output to backward-compatible text plus JSON data.
4. Resolve step arguments from program state before execution and insert successful step results into state.
5. Validate final structured output when `output_schema` is declared.
6. Run focused and harness tests.

### Task 3: Markdown-first Company OS web extraction

**Objective:** Preserve native Markdown and useful HTML structure while exposing extraction path, filtering, token, cache, and truncation receipts.

**Files:**
- Modify: `src/tools/company_web_extract.rs`
- Modify if needed: `Cargo.toml`, `Cargo.lock`
- Test: inline unit tests in `src/tools/company_web_extract.rs`

**Steps:**
1. Write failing fixture tests for native Markdown, Markdown alternate detection, structured HTML headings/links/lists/code/tables, deterministic keyword filtering, and extraction metadata.
2. Run focused tests and confirm RED.
3. Implement cascade: native Markdown -> alternate Markdown -> safe HTML-to-GFM -> bounded direct fallback. Preserve no-redirect SSRF policy.
4. Add `keywords`, `mode`, `fresh`, and stable extraction metadata. Keep objective mode deterministic until it is explicitly backed by a governed model call.
5. Add bounded process cache keyed by canonical URL, extractor version, and relevant options.
6. Run focused tests and Rust checks.

### Task 4: Generated projections and operator CLI

**Objective:** Project canonical descriptors into inspectable CLI, MCP, catalog, and agent discovery artifacts.

**Files:**
- Create: `src/bin/hsm_tool.rs`
- Modify: `Cargo.toml`
- Modify: `src/company_os/tool_catalog.rs`
- Modify: `services/company-os-mcp-server/src/mcp-server.ts`
- Create/modify: focused Rust and Node tests

**Steps:**
1. Write failing tests for `discover`, `inspect`, `run`, `dry-run`, descriptor output, and catalog preservation of output schemas/annotations.
2. Confirm RED.
3. Implement `hsm-tool` over the existing registry and policy layer, with stable `{data,error,metadata}` JSON envelopes.
4. Generate or consume MCP definitions from canonical descriptors instead of hand-maintaining repeated schemas where the server can discover them.
5. Add compact and full descriptor-manifest output with deterministic hashes for skill/doc drift detection.
6. Run CLI, MCP, catalog, and SDK contract tests.

### Task 5: Universal output controls and suggested actions

**Objective:** Add transport-neutral field selection, bounded pagination, rendering, and non-executing next-safe-action metadata.

**Files:**
- Create: `src/tools/output_controls.rs`
- Modify: `src/tools/mod.rs`
- Modify: `src/tools/registry.rs`
- Modify: Company OS catalog/MCP projections as required
- Test: inline unit tests and existing tool-surface contract tests

**Steps:**
1. Write failing tests for JSON field selection, cursor/token budget behavior, format rendering, and approval-tagged suggested actions.
2. Confirm RED.
3. Implement controls after canonical structured execution so tools do not each duplicate them.
4. Ensure suggestions are descriptive only and existing HITL policy remains authoritative.
5. Run focused and integration tests.

### Task 6: Agent-readable docs content negotiation

**Objective:** Serve canonical docs routes as Markdown through HTTP negotiation and advertise their alternates.

**Files:**
- Modify: `docs-site/.vitepress/config.*` or theme middleware/plugin files found during implementation
- Modify: `docs-site/sync-docs.mjs`
- Modify: `docs-site/README.md`
- Test: create/modify docs-site contract tests

**Steps:**
1. Write a failing route/build contract for `Accept: text/markdown`, `Vary: Accept`, alternate-link metadata, `llms.txt`, and `llms-full.txt`.
2. Confirm RED.
3. Implement negotiation against `route-to-llm.json` and generate compact/full indexes.
4. Run docs build and route smoke.

### Task 7: Integration documentation, migration, and completion audit

**Objective:** Document the unified contract, migrate the highest-value Company OS tools, and prove the full recommendation end-to-end.

**Files:**
- Modify: `docs/HSMII_ACTION_LAYER.md`
- Modify: `docs/company-os/INTEGRATIONS_DISCOVERY.md`
- Modify: `docs/company-os/AUTHORED_WORK_PACKAGES.md`
- Modify: `tasks/todo.md`
- Modify/create: product-surface and drift contract tests

**Steps:**
1. Add failing contract assertions for the canonical descriptor, structured pipeline, Markdown extraction, CLI, generated manifests, and content negotiation.
2. Confirm RED, then update docs/contracts and migrate representative native, MCP, OpenAPI, and Company OS tools.
3. Run focused suites, `bash scripts/cargo-reliable.sh check --lib`, `npm --prefix web/company-console test`, docs build, relevant MCP tests, `git diff --check`, and `bash scripts/agent-red-squigglies.sh`.
4. Audit each recommendation against authoritative files and command output before marking the goal complete.
