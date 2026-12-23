#!/usr/bin/env node

import assert from "node:assert/strict";
import { access, readFile, writeFile } from "node:fs/promises";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const OUTPUT = resolve(ROOT, "docs/company-os/proofs/hsm-adapter-lifecycle.v1.json");

const refs = {
  catalog: "src/company_os/adapter_protocol.rs",
  vendorHost: "src/company_os/vendor_cli_lane.rs",
  vendorRuntime: "src/company_os/coding_worker_runtime.rs",
  vendorDispatch: "src/company_os/http_worker.rs",
  settlement: "src/company_os/rlm_repl.rs",
  vendorShim: "services/vendor-cli-shim/src/index.ts",
  codex: "services/vendor-cli-shim/src/providers/codex.ts",
  claude: "services/vendor-cli-shim/src/providers/claude-code.ts",
  opencode: "services/vendor-cli-shim/src/providers/opencode.ts",
  mcpProtocol: "crates/hsm-agent-tools/src/mcp_protocol.rs",
  mcpTransport: "src/company_os/mcp_transport.rs",
  browser: "src/tools/browser_tools.rs",
};

async function source(relativePath) {
  await access(resolve(ROOT, relativePath));
  return readFile(resolve(ROOT, relativePath), "utf8");
}

const loaded = Object.fromEntries(
  await Promise.all(Object.entries(refs).map(async ([key, path]) => [key, await source(path)])),
);

function requireMatch(text, expression, message) {
  assert.match(text, expression, message);
}

const providerIds = [
  ["vendor_cli:codex", "codex", "codex", "codex"],
  ["vendor_cli:claude_code", "claude_code", "claudeCode", "claude"],
  ["vendor_cli:opencode", "opencode", "opencode", "opencode"],
];
for (const [manifestId, shimId, adapterName, sourceId] of providerIds) {
  requireMatch(loaded.catalog, new RegExp(`"${manifestId}"`), `catalog is missing ${manifestId}`);
  assert.ok(loaded.vendorHost.includes(sourceId), `host is missing ${sourceId}`);
  assert.ok(
    loaded.vendorShim.includes(`${shimId}: ${adapterName}Adapter`),
    `shim is missing ${shimId}`,
  );
  requireMatch(
    loaded[sourceId],
    /translate|buildArgv|prepare/,
    `${sourceId} has no executable adapter lifecycle`,
  );
}

for (const phase of [
  "validate_manifest",
  "AdapterSession",
  "session.finish()",
  "ingest_vendor_mcp_evidence",
]) {
  requireMatch(
    `${loaded.vendorHost}\n${loaded.vendorRuntime}`,
    new RegExp(phase.replace(/[.()]/g, "\\$&")),
    `vendor host is missing ${phase}`,
  );
}
// The worker hands the vendor result to the shared transaction. Check both
// links and the guarded database update, not just a function name.
const dispatch = loaded.vendorDispatch.match(
  /if worker_backend_bg == "vendor_cli" \{[\s\S]*?\n {16}\}/,
)?.[0];
assert.ok(dispatch, "vendor dispatch branch is missing");
const calls = dispatch.replace(/\s+/g, " ");
requireMatch(
  calls,
  /run_execute_worker_vendor_cli_in_branch_workspace\(.*run_execute_worker_vendor_cli\(.*rlm_repl::finalize_rlm_worker_run\(/,
  "vendor execution must reach shared finalization",
);
assert.ok(
  calls.includes(
    'rlm_repl::finalize_rlm_worker_run( st_bg.clone(), pool_bg.clone(), task_id, task_company_id, run_id, dispatch_identity.dispatch_generation, &actor, "vendor_cli", outcome, ) .await',
  ),
  "vendor result must be finalized for the same attempt",
);
const finalize = loaded.settlement.match(/pub async fn finalize_rlm_worker_run\([\s\S]*?\n\}/)?.[0];
assert.ok(
  finalize
    ?.replace(/\s+/g, " ")
    .includes(
      "let settlement = settle_rlm_worker_run( &pool, task_id, company_id, run_id, dispatch_generation, actor, backend, &outcome, ) .await",
    ),
  "vendor outcome must enter canonical settlement",
);
const settle = loaded.settlement.match(/async fn settle_rlm_worker_run\([\s\S]*?\n\}/)?.[0];
assert.ok(settle, "worker settlement is missing");
requireMatch(
  settle,
  /sqlx::query_scalar\(RLM_TERMINAL_UPDATE_SQL\)[\s\S]*?if updated != Some\(run_id\) \{\s*return Err\(sqlx::Error::RowNotFound\);[\s\S]*?tx\.commit\(\)\.await/,
  "vendor run closure must check and commit the updated run",
);
requireMatch(
  loaded.settlement,
  /const RLM_TERMINAL_UPDATE_SQL: &str = r#"UPDATE agent_runs[^"]*finished_at=CASE WHEN[^"]*worker_lease_generation=\$4::uuid[^"]*worker_lease_expires_at > NOW\(\)/,
  "vendor closure must use the active lease",
);
// Vendor MCP evidence is journaled by the executor and collected by the host;
// the model-reachable shim must not hand the MCP server an evidence file.
assert.doesNotMatch(
  loaded.vendorShim,
  /HSM_VENDOR_MCP_/,
  "shim must not configure model-side MCP evidence",
);

for (const operation of ["initialize", "tools/list", "tools/call"]) {
  requireMatch(
    loaded.mcpProtocol,
    new RegExp(operation.replace("/", "\\/")),
    `MCP protocol is missing ${operation}`,
  );
}
requireMatch(loaded.mcpTransport, /StdioMcpConnection/, "MCP stdio transport is missing");
requireMatch(loaded.mcpTransport, /HttpMcpConnection/, "MCP HTTP transport is missing");
requireMatch(
  loaded.catalog,
  /"mcp"[\s\S]*?\&\["transcript", "tool_output"\]/,
  "MCP manifest advertises an unimplemented artifact surface",
);
assert.doesNotMatch(
  loaded.catalog,
  /"mcp"[\s\S]*?(resources|prompts)/,
  "MCP manifest must not advertise resources or prompts before implementation",
);

requireMatch(
  loaded.browser,
  /session_id is required/,
  "browser must require explicit session identity",
);
requireMatch(
  loaded.browser,
  /Failed to close browser session/,
  "browser close must fail on a non-success response",
);
for (const tool of [
  "browser_navigate",
  "browser_click",
  "browser_type",
  "browser_screenshot",
  "browser_get_text",
  "browser_wait",
  "browser_close",
]) {
  requireMatch(loaded.browser, new RegExp(`"${tool}"`), `browser lifecycle is missing ${tool}`);
}

const adapters = [
  ...providerIds.map(([manifestId, shimId, adapterName, sourceId]) => ({
    adapter_id: manifestId,
    status: "source_checks_passed",
    checked_patterns: [
      `catalog contains quoted ${manifestId}`,
      `vendor host contains ${sourceId}`,
      `shim contains ${shimId}: ${adapterName}Adapter`,
      `${sourceId} source matches translate|buildArgv|prepare`,
      "combined vendor host/runtime contains validate_manifest, AdapterSession, session.finish(), ingest_vendor_mcp_evidence",
      "both vendor dispatch paths pass the attempt and outcome to shared settlement, which checks and commits a lease-bound terminal update",
      "shim does not contain HSM_VENDOR_MCP_",
    ],
  })),
  {
    adapter_id: "mcp",
    status: "source_checks_passed",
    checked_patterns: [
      "MCP protocol source contains initialize, tools/list, tools/call",
      "MCP transport source contains StdioMcpConnection and HttpMcpConnection",
      'catalog matches quoted mcp followed by &["transcript", "tool_output"]',
      "catalog does not match quoted mcp followed by resources or prompts",
    ],
  },
  {
    adapter_id: "browser",
    status: "source_checks_passed",
    checked_patterns: [
      "browser source contains session_id is required and Failed to close browser session",
      "browser source contains quoted browser_navigate, browser_click, browser_type, browser_screenshot, browser_get_text, browser_wait, browser_close",
    ],
  },
];

const report = {
  schema: "hsm.adapter_lifecycle_source_check.v1",
  proof_level: "source_only",
  behavioral_tests_executed: 0,
  claim_boundary:
    "Only file presence and the listed source-text patterns were checked. No code was compiled and no adapter, lifecycle, isolation, settlement, network, or recovery behavior was exercised. Source matches do not establish runtime correctness or wiring.",
  source_refs: [...new Set(Object.values(refs))],
  adapters,
};

if (process.argv.includes("--check")) {
  assert.deepEqual(
    JSON.parse(await readFile(OUTPUT, "utf8")),
    report,
    `${OUTPUT} is stale; regenerate it`,
  );
} else {
  await writeFile(OUTPUT, `${JSON.stringify(report, null, 2)}\n`);
}
console.log(
  JSON.stringify({
    adapters: adapters.length,
    proof_level: report.proof_level,
    behavioral_tests_executed: 0,
  }),
);
