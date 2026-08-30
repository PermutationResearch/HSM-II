import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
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
  assert.match(source, /Five-loop proof owner/);
  assert.match(source, /reports_to: owner\.id/);
  assert.match(source, /worker\.reports_to !== owner\.id/);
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
  assert.match(source, /HSM_FIVE_LOOP_SCOPE_LABEL/);
  assert.match(source, /HSM_BR_BV_PROJECTION_SCOPE_LABEL/);
  assert.match(source, /ensureCleanProofTenant/);
  assert.match(source, /proof tenant must start with zero tasks, correlations, and runs/);
  assert.match(source, /HSM_HARNESS_CHECKPOINT_DIR/);
  assert.match(source, /validateFiveLoopArtifact/);
  assert.match(source, /evidence\.acceptance/);
  assert.match(source, /safeFailureMessage/);
  assert.match(source, /mcp_five_loop_preflight.v1/);
  assert.match(source, /--preflight/);
  assert.match(source, /company-os-beads-outbox-worker\.mjs/);
  assert.match(source, /shell-supervised Beads outbox restart/);
  assert.match(source, /external_instance_id !== stableExecutor\.external_instance_id/);
  assert.match(source, /restart_count > stableExecutor\.restart_count/);
  assert.match(source, /evidence\.sidecar_restart/);
  // The producer must read model authority from the tenant's own active-model
  // record, not infer it. Without this the validator's model_authority checks
  // are unreachable and every artifact fails, which would tempt someone to
  // weaken the validator instead of recording the fact.
  assert.match(source, /evidence\.model_authority/);
  assert.match(source, /models\/active/);
  // The response shape is parsed by a single exported, unit-tested mapper
  // rather than inline field access — reading active_model as an object is the
  // mistake that made a force-adopted lane report forced=false.
  assert.match(source, /modelAuthorityFromActiveResponse/);
});

test("five-loop preflight reports readiness without entering the proof", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-five-loop-preflight-"));
  const checkpointDir = resolve(fixture, "checkpoints");
  const bindingFile = resolve(fixture, "binding.env");
  mkdirSync(checkpointDir);
  writeFileSync(
    bindingFile,
    [
      "HSM_COMPANY_ID=00000000-0000-4000-8000-000000000001",
      "HSM_PRINCIPAL_TOKEN=principal-fixture",
      "HSM_BEADS_OUTBOX_EXECUTOR_TOKEN=executor-fixture",
      "HSM_BR_BV_PROJECTION_SCOPE_LABEL=mcp-five-loop-proof-scope-preflight",
      "",
    ].join("\n"),
    { mode: 0o600 },
  );
  writeFileSync(resolve(fixture, "beads-projection-sync.pid"), `${process.pid}\n`, { mode: 0o600 });
  writeFileSync(resolve(fixture, "beads-outbox-worker.pid"), `${process.pid}\n`, { mode: 0o600 });
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) =>
      !key.startsWith("HSM_") && key !== "DATABASE_URL",
    ),
  );
  Object.assign(env, {
    HSM_BR_BV_BINDING_FILE: bindingFile,
    HSM_COMPANY_OS_AUTH_HOME: fixture,
    HSM_FIVE_LOOP_ISOLATED_RUNTIME: "1",
    HSM_FIVE_LOOP_ALLOW_MUTATION: "1",
    HSM_FIVE_LOOP_ALLOW_PROCESS_KILL: "1",
    HSM_HARNESS_CHECKPOINT_DIR: checkpointDir,
    HSM_HARNESS_TOOL_CHECKPOINT_DIR: checkpointDir,
    HSM_COMPANY_API_BEARER_TOKEN: "transport-fixture",
    HSM_COMPANY_API_BASE: "http://127.0.0.1:3847",
  });
  try {
    const result = spawnSync(process.execPath, [harness, "--preflight"], {
      cwd: repoRoot,
      encoding: "utf8",
      env,
    });
    assert.equal(result.status, 0, result.stderr || result.stdout);
    const report = JSON.parse(result.stdout);
    assert.equal(report.schema, "company_os.mcp_five_loop_preflight.v1");
    assert.equal(report.ready, true);
    assert.ok(report.checks.every((check) => check.ok));
    assert.doesNotMatch(result.stdout, /transport-fixture|principal-fixture|executor-fixture/);
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});

test("preflight separates operator authorizations from environment provisioning", () => {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) =>
      !key.startsWith("HSM_") && key !== "DATABASE_URL",
    ),
  );
  const result = spawnSync(process.execPath, [harness, "--preflight"], {
    cwd: repoRoot,
    encoding: "utf8",
    env,
  });
  const report = JSON.parse(result.stdout);

  // The three destructive gates are decisions only a human may make. If any of
  // them is ever reclassified as environment provisioning, an automated lane
  // could read it as self-serviceable and grant itself the right to kill
  // processes and mutate a tenant.
  assert.deepEqual(
    report.blocking_operator_authorizations,
    ["isolated_runtime", "mutation_authorization", "process_kill_authorization"],
  );
  for (const name of report.blocking_operator_authorizations) {
    const check = report.checks.find((candidate) => candidate.name === name);
    assert.equal(check.gate, "operator_authorization");
    assert.match(check.remediation, /^Operator sets HSM_FIVE_LOOP_/);
  }

  // Every failing check has to say what would fix it; an unexplained `ok:false`
  // is what let this preflight report the same six names for weeks.
  for (const check of report.checks) {
    if (check.ok) continue;
    assert.ok(check.remediation && check.remediation.length > 0, `${check.name} has no remediation`);
  }
  assert.deepEqual(
    [...report.blocking_operator_authorizations, ...report.blocking_environment].sort(),
    report.checks.filter((check) => !check.ok).map((check) => check.name).sort(),
  );
});

test("preflight remediation text never leaks a bound value", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-five-loop-remediation-"));
  try {
    const bindingFile = resolve(fixture, "binding.env");
    writeFileSync(
      bindingFile,
      [
        "HSM_COMPANY_ID=6f1d4f26-0d2c-4a44-9a2a-0f2f6b3f4d11",
        "HSM_PRINCIPAL_TOKEN=principal-fixture",
        "HSM_BEADS_OUTBOX_EXECUTOR_TOKEN=executor-fixture",
      ].join("\n"),
      { mode: 0o600 },
    );
    const result = spawnSync(process.execPath, [harness, "--preflight"], {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...Object.fromEntries(
          Object.entries(process.env).filter(([key]) => !key.startsWith("HSM_")),
        ),
        HSM_BR_BV_BINDING_FILE: bindingFile,
      },
    });
    assert.doesNotMatch(result.stdout, /principal-fixture|executor-fixture/);
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});

test("preflight fails closed when the mutation evidence store is unset", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-five-loop-toolcp-"));
  try {
    // Setting only HSM_HARNESS_CHECKPOINT_DIR is the exact mistake that let six
    // proof runs reach ready=true on a lane where every mutating worker tool —
    // bash included — was refused with "required mutation evidence store
    // HSM_HARNESS_TOOL_CHECKPOINT_DIR is unset or blank".
    const withoutToolDir = spawnSync(process.execPath, [harness, "--preflight"], {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...Object.fromEntries(
          Object.entries(process.env).filter(([key]) => !key.startsWith("HSM_")),
        ),
        HSM_HARNESS_CHECKPOINT_DIR: fixture,
      },
    });
    const report = JSON.parse(withoutToolDir.stdout);
    const check = report.checks.find((entry) => entry.name === "tool_checkpoint_directory");
    assert.ok(check, "preflight must report a tool_checkpoint_directory check");
    assert.equal(check.ok, false);
    assert.equal(check.gate, "environment");
    assert.match(check.remediation, /HSM_HARNESS_TOOL_CHECKPOINT_DIR/);
    assert.match(check.remediation, /DIFFERENT variable/);
    assert.ok(report.blocking_environment.includes("tool_checkpoint_directory"));

    // And it passes once the directory actually exists.
    const withToolDir = spawnSync(process.execPath, [harness, "--preflight"], {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...Object.fromEntries(
          Object.entries(process.env).filter(([key]) => !key.startsWith("HSM_")),
        ),
        HSM_HARNESS_CHECKPOINT_DIR: fixture,
        HSM_HARNESS_TOOL_CHECKPOINT_DIR: fixture,
      },
    });
    const passing = JSON.parse(withToolDir.stdout);
    assert.equal(
      passing.checks.find((entry) => entry.name === "tool_checkpoint_directory").ok,
      true,
    );
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});

test("five-loop scope labels remain valid Beads labels", () => {
  assert.match(source, /\^mcp-five-loop-proof-scope-\[a-z0-9-\]\{8,24\}\$/);
  assert.ok("mcp-five-loop-proof-scope-12345678".length <= 50);
});

test("five-loop preflight fails closed without readiness bindings", () => {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) =>
      !key.startsWith("HSM_") && key !== "DATABASE_URL",
    ),
  );
  const result = spawnSync(process.execPath, [harness, "--preflight"], {
    cwd: repoRoot,
    encoding: "utf8",
    env,
  });
  assert.equal(result.status, 1);
  const report = JSON.parse(result.stdout);
  assert.equal(report.schema, "company_os.mcp_five_loop_preflight.v1");
  assert.equal(report.ready, false);
  assert.ok(report.checks.some((check) => check.name === "isolated_runtime" && !check.ok));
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
