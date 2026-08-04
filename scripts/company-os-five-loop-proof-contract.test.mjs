import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { spawnSync } from "node:child_process";
import test from "node:test";

const repoRoot = resolve(import.meta.dirname, "..");
const harness = resolve(repoRoot, "services/company-os-mcp-server/scripts/five-loop-proof.mjs");
const source = readFileSync(harness, "utf8");

test("five-loop proof is MCP-driven, isolated, crash-capable, and evidence-complete", () => {
  assert.match(source, /StdioClientTransport/);
  assert.match(source, /client\.callTool/);
  for (const tool of [
    "company_os_health",
    "company_os_get_company",
    "company_os_list_tasks",
    "company_os_list_agent_runs",
    "company_os_get_agent_run",
    "company_os_list_task_events",
    "company_os_list_recovery_executions",
    "company_os_list_beads_outbox",
    "company_os_get_beads_outbox_operation",
    "company_os_list_beads_projection_proofs",
  ]) {
    assert.match(source, new RegExp(`\\b${tool}\\b`));
  }
  assert.match(source, /scripts\/br-governed\.mjs/);
  assert.match(source, /HSM_FIVE_LOOP_ISOLATED_RUNTIME=1/);
  assert.match(source, /x-hsm-principal-token/);
  assert.match(source, /\/api\/company\/tasks\/\$\{proposal\.id\}\/decision/);
  assert.match(source, /mcp-five-loop-proof/);
  assert.match(source, /process\.kill\(initialPid, "SIGKILL"\)/);
  assert.match(source, /same_run/);
  assert.match(source, /same_session/);
  assert.match(source, /worker_lease_generation !==/);
  assert.match(source, /page\.zero_drift === true/);
  assert.match(source, /worker_supervision\?\.healthy !== true/);
  assert.match(source, /authenticated_runtime_preflight/);
  assert.match(source, /verified_worker_authority/);
  assert.match(source, /work-packages\/principal-tokens/);
  assert.match(source, /work-packages\/delegations/);
  assert.match(source, /company_os:tasks/);
  assert.match(source, /company_os:validation/);
  assert.match(source, /admission-control\/policy\/confirm/);
  assert.match(source, /flywheel\/claim-offers/);
  assert.match(source, /current Beads eligibility evidence/);
  assert.match(source, /governed_worker_claim_handoff/);
  assert.match(source, /principal_token_persisted: false/);
  assert.match(source, /external_instance_id !== stableExecutor/);
  assert.match(source, /disagrees with the canonical Beads binding/);
});

test("five-loop proof refuses execution unless isolation, mutations, and process kills are explicitly authorized", () => {
  const result = spawnSync(process.execPath, [harness], {
    cwd: repoRoot,
    encoding: "utf8",
    env: Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("HSM_FIVE_LOOP_"))),
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /HSM_FIVE_LOOP_ISOLATED_RUNTIME=1/);
  assert.doesNotMatch(result.stdout, /"passed":true/);
});
