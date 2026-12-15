import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { withMcpCallAudit } from "./mcp-call-audit.js";

test("governed MCP audit records only the exact run and tool identity", async () => {
  const root = mkdtempSync(join(tmpdir(), "company-os-mcp-audit-"));
  const runId = "00000000-0000-4000-8000-000000000002";
  const auditPath = join(root, `${runId}.mcp.jsonl`);

  await withMcpCallAudit("company_os_health", async () => "ok", {
    COMPANY_OS_BROKER_RUN_ID: runId,
    HSM_COMPANY_OS_MCP_AUDIT_PATH: auditPath,
    HSM_COMPANY_OS_MCP_AUDIT_REQUIRED: "1",
  });

  assert.deepEqual(JSON.parse(readFileSync(auditPath, "utf8").trim()), {
    schema: "hsm.company_os.mcp_call_audit.v1",
    run_id: runId,
    tool: "company_os_health",
  });
  assert.equal(statSync(auditPath).mode & 0o777, 0o600);
});
