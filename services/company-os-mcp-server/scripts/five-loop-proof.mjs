#!/usr/bin/env node

import { randomUUID } from "node:crypto";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";

import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StdioClientTransport } from "@modelcontextprotocol/sdk/client/stdio.js";

const serviceRoot = resolve(import.meta.dirname, "..");
const repoRoot = resolve(serviceRoot, "../..");
const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

function parseBinding(path) {
  if (!existsSync(path)) return {};
  return Object.fromEntries(
    readFileSync(path, "utf8")
      .split(/\r?\n/)
      .map((line) => /^([A-Z][A-Z0-9_]*)=(.*)$/.exec(line.trim()))
      .filter(Boolean)
      .map((match) => [match[1], match[2].trim()]),
  );
}

function required(value, name) {
  if (!value) throw new Error(`${name} is required`);
  return value;
}

function boundValue(envValue, bindingValue, name) {
  if (envValue && bindingValue && envValue !== bindingValue) {
    throw new Error(`${name} disagrees with the canonical Beads binding`);
  }
  return required(envValue || bindingValue, name);
}

function command(commandName, args, env, timeout = 120_000) {
  const result = spawnSync(commandName, args, {
    cwd: repoRoot,
    env,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
    timeout,
  });
  if (result.status !== 0) {
    throw new Error(`${commandName} ${args.join(" ")} failed (${result.status}): ${(result.stderr || result.stdout || result.error || "").toString().trim()}`);
  }
  return result.stdout.trim();
}

function parseIssue(stdout) {
  const payload = JSON.parse(stdout);
  const issue = Array.isArray(payload) ? payload[0] : payload?.issue ?? payload;
  if (!issue?.id) throw new Error("governed Beads creation returned no issue id");
  return issue;
}

function delay(ms) {
  return new Promise((resolveDelay) => setTimeout(resolveDelay, ms));
}

async function waitFor(label, probe, { timeoutMs, intervalMs = 1_000 }) {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      const value = await probe();
      if (value) return value;
    } catch (error) {
      lastError = error;
    }
    await delay(intervalMs);
  }
  throw new Error(`timed out waiting for ${label}${lastError ? `: ${lastError.message}` : ""}`);
}

function readPid(path) {
  const value = existsSync(path) ? readFileSync(path, "utf8").trim() : "";
  const pid = Number(value);
  return Number.isSafeInteger(pid) && pid > 1 ? pid : null;
}

function pidAlive(pid) {
  try { process.kill(pid, 0); return true; } catch { return false; }
}

function toolPayload(result) {
  const text = result?.content?.find((entry) => entry.type === "text")?.text;
  const payload = text ? JSON.parse(text) : null;
  if (result?.isError) throw new Error(payload?.message || payload?.error || "MCP tool failed");
  return payload;
}

async function run() {
  if (process.env.HSM_FIVE_LOOP_ISOLATED_RUNTIME !== "1") {
    throw new Error("set HSM_FIVE_LOOP_ISOLATED_RUNTIME=1 only after binding the proof to an isolated database/company runtime");
  }
  if (process.env.HSM_FIVE_LOOP_ALLOW_MUTATION !== "1") {
    throw new Error("set HSM_FIVE_LOOP_ALLOW_MUTATION=1 to create isolated proof Beads/tasks");
  }
  if (process.env.HSM_FIVE_LOOP_ALLOW_PROCESS_KILL !== "1") {
    throw new Error("set HSM_FIVE_LOOP_ALLOW_PROCESS_KILL=1 to authorize the controlled hsm_console crash");
  }
  const binding = parseBinding(resolve(repoRoot, process.env.HSM_BR_BV_BINDING_FILE || ".env.br-bv.local"));
  const authHome = process.env.HSM_COMPANY_OS_AUTH_HOME || process.env.HSMII_HOME || resolve(homedir(), ".hsmii");
  const bearerPath = process.env.HSM_COMPANY_API_BEARER_FILE || resolve(authHome, "company-os-api.bearer");
  const companyId = boundValue(process.env.HSM_COMPANY_ID, binding.HSM_COMPANY_ID, "HSM_COMPANY_ID");
  if (!UUID_RE.test(companyId)) throw new Error("HSM_COMPANY_ID must be a UUID");
  const principalToken = boundValue(process.env.HSM_PRINCIPAL_TOKEN, binding.HSM_PRINCIPAL_TOKEN, "HSM_PRINCIPAL_TOKEN");
  const executorToken = boundValue(
    process.env.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN,
    binding.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN,
    "HSM_BEADS_OUTBOX_EXECUTOR_TOKEN",
  );
  if (!process.env.HSM_COMPANY_API_BEARER_TOKEN && (!existsSync(bearerPath) || !readFileSync(bearerPath, "utf8").trim())) {
    throw new Error(`canonical Company OS bearer is required: set HSM_COMPANY_API_BEARER_FILE or create ${bearerPath}`);
  }
  const bearerToken = required(
    process.env.HSM_COMPANY_API_BEARER_TOKEN || readFileSync(bearerPath, "utf8").trim(),
    "HSM_COMPANY_API_BEARER_TOKEN",
  );
  const apiBase = (process.env.HSM_COMPANY_API_BASE || process.env.HSM_CONSOLE_URL || "http://127.0.0.1:3847").replace(/\/+$/, "");
  const apiUrl = new URL(apiBase);
  if (!["127.0.0.1", "localhost", "::1"].includes(apiUrl.hostname)) {
    throw new Error("five-loop crash proof is restricted to a loopback Company OS API");
  }
  const timeoutMs = Number(process.env.HSM_FIVE_LOOP_TIMEOUT_MS || 15 * 60_000);
  const soakMs = Number(process.env.HSM_FIVE_LOOP_SOAK_MS || 120_000);
  const pidFile = process.env.HSM_CONSOLE_PID_FILE || resolve(authHome, "hsm-console.pid");
  const suffix = `${Date.now()}-${randomUUID().slice(0, 8)}`;
  const env = {
    ...process.env,
    HSM_COMPANY_ID: companyId,
    HSM_COMPANY_PRINCIPAL_COMPANY_ID: companyId,
    HSM_COMPANY_PRINCIPAL_TOKEN: principalToken,
    HSM_PRINCIPAL_TOKEN: principalToken,
    HSM_BEADS_OUTBOX_EXECUTOR_TOKEN: executorToken,
    HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID: companyId,
    HSM_COMPANY_API_BASE: apiBase,
    HSM_COMPANY_API_BEARER_TOKEN: bearerToken,
    HSM_COMPANY_MCP_APPROVAL_MODE: "strict",
    HSM_COMPANY_TASK_ACTOR: "five-loop-proof",
  };
  const apiRequest = async (method, path, body, idempotencyKey, requestPrincipalToken = principalToken) => {
    const headers = {
      Accept: "application/json",
      Authorization: `Bearer ${bearerToken}`,
      "Content-Type": "application/json",
      "x-hsm-principal-token": requestPrincipalToken,
      "x-hsm-principal-company-id": companyId,
      ...(idempotencyKey ? { "Idempotency-Key": idempotencyKey } : {}),
    };
    const response = await fetch(new URL(path, `${apiBase}/`), {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      redirect: "error",
      signal: AbortSignal.timeout(120_000),
    });
    const text = await response.text();
    const payload = text ? JSON.parse(text) : null;
    if (!response.ok) {
      throw new Error(`${method} ${path} failed (${response.status}): ${payload?.error || text}`);
    }
    return payload;
  };
  const evidence = {
    schema: "company_os.mcp_five_loop_proof.v1",
    proof_id: suffix,
    company_id: companyId,
    isolated_runtime: true,
    started_at: new Date().toISOString(),
    fixture_setup: [],
    automatic_claim_and_completion: null,
    crash_and_resume: null,
    approved_recovery: null,
    unattended_soak: null,
    beads_synchronization: null,
  };

  const transport = new StdioClientTransport({
    command: process.execPath,
    args: [resolve(serviceRoot, "dist/mcp-server.js")],
    env,
    stderr: "pipe",
  });
  const client = new Client({ name: "company-os-five-loop-proof", version: "1.0.0" });
  await client.connect(transport);
  const call = async (name, args = {}) => toolPayload(await client.callTool({ name, arguments: args }));
  const listTasks = async () => {
    const tasks = [];
    for (let offset = 0; ; offset += 500) {
      const page = await call("company_os_list_tasks", { company_id: companyId, limit: 500, offset });
      const rows = Array.isArray(page?.tasks) ? page.tasks : [];
      tasks.push(...rows);
      if (rows.length < 500) return tasks;
    }
  };
  const taskForBead = async (beadId) => (await listTasks()).find((task) => task.title?.startsWith(`${beadId}:`));
  const projectionProofForBead = async (beadId, taskId) => {
    let cursor;
    do {
      const page = await call("company_os_list_beads_projection_proofs", {
        company_id: companyId,
        limit: 500,
        ...(cursor ? { cursor } : {}),
      });
      const proof = page?.proofs?.find((candidate) =>
        candidate.bead_id === beadId && candidate.task_id === taskId
      );
      if (proof) return proof;
      cursor = page?.next_cursor || undefined;
    } while (cursor);
    return null;
  };
  const runsForTask = async (taskId) => {
    const page = await call("company_os_list_agent_runs", { company_id: companyId, task_id: taskId, limit: 200 });
    return Array.isArray(page?.runs) ? page.runs : [];
  };
  const sync = () => {
    try {
      const stdout = command(process.execPath, [resolve(repoRoot, "scripts/sync-br-bv-company-os.mjs")], env, 180_000);
      evidence.fixture_setup.push({ kind: "projection_sync", at: new Date().toISOString(), summary: JSON.parse(stdout) });
    } catch (error) {
      if (!String(error.message).includes("another Beads projection sync owns")) throw error;
      evidence.fixture_setup.push({
        kind: "projection_sync",
        at: new Date().toISOString(),
        disposition: "waiting_for_supervised_single_writer",
      });
    }
  };
  const createBead = (title, description) => {
    const stdout = command(process.execPath, [
      resolve(repoRoot, "scripts/br-governed.mjs"),
      "create", title,
      "--type", "task",
      "--description", description,
      "--labels", "company-os-auto,mcp-five-loop-proof",
      "--priority", "0",
      "--actor", "five-loop-proof",
      "--json",
    ], env);
    const issue = parseIssue(stdout);
    evidence.fixture_setup.push({ kind: "governed_bead_created", bead_id: issue.id, at: new Date().toISOString() });
    return issue;
  };
  const ensureProofWorkerAuthority = async () => {
    const agentsEnvelope = await apiRequest(
      "GET",
      `/api/company/companies/${companyId}/agents?limit=500&offset=0`,
    );
    let worker = agentsEnvelope?.agents?.find((agent) => agent.name === "codex" && agent.status === "active");
    if (!worker) {
      const created = await apiRequest("POST", `/api/company/companies/${companyId}/agents`, {
        name: "codex",
        role: "worker",
        title: "Five-loop proof worker",
        adapter_type: "codex",
        adapter_config: { source: "isolated-five-loop-proof" },
      });
      worker = created?.agent;
    }
    if (!worker?.id) throw new Error("failed to establish the active codex proof worker");

    const issued = await apiRequest(
      "POST",
      `/api/company/companies/${companyId}/work-packages/principal-tokens`,
      { principal: "codex", expires_in_hours: 1, actor: "owner" },
    );
    const workerToken = required(issued?.token, "show-once codex principal token");

    const delegations = await apiRequest(
      "GET",
      `/api/company/companies/${companyId}/work-packages/delegations?limit=500`,
    );
    const requiredScopes = ["company_os:tasks", "company_os:validation"];
    const workerDelegations = [];
    for (const actionScope of requiredScopes) {
      let delegation = delegations?.delegations?.find((candidate) =>
        candidate.grantee === "codex"
        && candidate.action_scope === actionScope
        && candidate.status === "active"
      );
      if (!delegation) {
        const granted = await apiRequest(
          "POST",
          `/api/company/companies/${companyId}/work-packages/delegations`,
          {
            grantor: "owner",
            grantee: "codex",
            action_scope: actionScope,
            expires_in_hours: 1,
            actor: "owner",
          },
        );
        delegation = granted?.delegation;
      }
      if (!delegation?.id) throw new Error(`failed to establish codex ${actionScope} delegation`);
      workerDelegations.push(delegation);
    }

    const policy = await apiRequest(
      "POST",
      `/api/company/companies/${companyId}/admission-control/policy/confirm`,
      {
        agent_ref: "codex",
        autonomy_enabled: true,
        kill_switch: false,
        max_concurrent_runs: 2,
        daily_budget_cents: 10_000,
        agent_monthly_budget_cents: 10_000,
        actor: "owner",
      },
    );
    evidence.fixture_setup.push({
      kind: "verified_worker_authority",
      at: new Date().toISOString(),
      agent_id: worker.id,
      principal_token_id: issued.token_id,
      delegation_ids: workerDelegations.map((delegation) => delegation.id),
      policy_receipt_id: policy?.receiptId ?? policy?.receipt_id ?? null,
      // The show-once credential is intentionally never persisted in evidence.
      principal_token_persisted: false,
    });
    return workerToken;
  };
  const prepareAndAwaitClaim = async (bead, task, workerToken) => {
    await waitFor("current Beads eligibility evidence", async () => {
      const proof = await projectionProofForBead(bead.id, task.id);
      return proof?.evidence_state === "current" ? proof : null;
    }, { timeoutMs: 240_000, intervalMs: 1_000 });
    const prepared = await apiRequest(
      "POST",
      `/api/company/companies/${companyId}/flywheel/claim-offers`,
      {
        task_id: task.id,
        bead_id: bead.id,
        idempotency_key: `five-loop-claim-${suffix}-${bead.id}`,
      },
      undefined,
      workerToken,
    );
    const operationId = required(prepared?.operation?.id, "prepared governed claim operation id");
    const applied = await waitFor("applied governed Beads claim", async () => {
      const detail = await call("company_os_get_beads_outbox_operation", {
        company_id: companyId,
        operation_id: operationId,
      });
      return detail?.operation?.status === "applied" ? detail.operation : null;
    }, { timeoutMs: 180_000, intervalMs: 1_000 });
    evidence.fixture_setup.push({
      kind: "governed_worker_claim_handoff",
      at: new Date().toISOString(),
      bead_id: bead.id,
      task_id: task.id,
      operation_id: operationId,
      status: applied.status,
    });
    return applied;
  };

  try {
    const initialHealth = await call("company_os_health");
    if (initialHealth?.postgres_ok !== true) throw new Error("Company OS PostgreSQL is not healthy");
    const companyEnvelope = await call("company_os_get_company", { company_id: companyId });
    const authenticatedCompany = companyEnvelope?.company ?? companyEnvelope;
    if (authenticatedCompany?.id !== companyId) {
      throw new Error("authenticated MCP company preflight returned the wrong tenant");
    }
    const initialExecutor = initialHealth?.worker_supervision?.workers?.["beads-outbox-executor"]?.health;
    await delay(Math.max(2_500, Number(process.env.HSM_BEADS_OUTBOX_WORKER_INTERVAL_MS || 2_000) + 250));
    const stableHealth = await call("company_os_health");
    const stableExecutor = stableHealth?.worker_supervision?.workers?.["beads-outbox-executor"]?.health;
    if (
      initialHealth?.worker_supervision?.healthy !== true
      || stableHealth?.worker_supervision?.healthy !== true
      || !initialExecutor?.external_instance_id
      || initialExecutor.external_instance_id !== stableExecutor?.external_instance_id
      || initialExecutor.restart_count !== stableExecutor?.restart_count
    ) {
      throw new Error("Company OS supervisor preflight detected duplicate or unstable Beads executors");
    }
    evidence.fixture_setup.push({
      kind: "authenticated_runtime_preflight",
      at: new Date().toISOString(),
      company_id: authenticatedCompany.id,
      executor_instance_id: stableExecutor.external_instance_id,
      executor_restart_count: stableExecutor.restart_count,
    });
    const workerToken = await ensureProofWorkerAuthority();

    const crashBead = createBead(
      `MCP five-loop crash-resume proof ${suffix}`,
      "Isolated Company OS autonomy proof. Mandatory first action: run the shell command `sleep 90`. After it returns, report that the bounded proof wait completed successfully. Do not edit repository files.",
    );
    sync();
    const crashTask = await waitFor("projected crash-proof task", () => taskForBead(crashBead.id), { timeoutMs: 240_000 });
    const crashClaim = await prepareAndAwaitClaim(crashBead, crashTask, workerToken);
    const initialRun = await waitFor("automatic native claim", async () => {
      const runs = await runsForTask(crashTask.id);
      return runs.find((candidate) => candidate.status === "running" && candidate.external_system === "hsm" && candidate.lease?.worker_lease_generation);
    }, { timeoutMs: 180_000, intervalMs: 500 });
    const initialRunDetail = (await call("company_os_get_agent_run", { company_id: companyId, run_id: initialRun.id })).run;
    const initialPid = required(readPid(pidFile), `live console pid file ${pidFile}`);
    const ps = command("ps", ["-p", String(initialPid), "-o", "command="], env);
    if (!ps.includes("hsm_console")) throw new Error(`refused to kill pid ${initialPid}: command is not hsm_console`);
    process.kill(initialPid, "SIGKILL");
    const restartedPid = await waitFor("shell-supervised hsm_console restart", async () => {
      const pid = readPid(pidFile);
      if (!pid || pid === initialPid || !pidAlive(pid)) return null;
      try { await call("company_os_health"); return pid; } catch { return null; }
    }, { timeoutMs: 120_000, intervalMs: 500 });
    const recoveredRun = await waitFor("expired native lease reclaim", async () => {
      const detail = await call("company_os_get_agent_run", { company_id: companyId, run_id: initialRun.id });
      const run = detail.run;
      return run?.lease?.recovery_count >= 1
        && run.lease.worker_lease_generation !== initialRunDetail.lease.worker_lease_generation
        ? run
        : null;
    }, { timeoutMs, intervalMs: 2_000 });
    evidence.crash_and_resume = {
      task_id: crashTask.id,
      run_id: initialRun.id,
      claim_operation_id: crashClaim.id,
      native_session_id_before: initialRunDetail.lease.native_session_id,
      native_session_id_after: recoveredRun.lease.native_session_id,
      lease_generation_before: initialRunDetail.lease.worker_lease_generation,
      lease_generation_after: recoveredRun.lease.worker_lease_generation,
      recovery_count: recoveredRun.lease.recovery_count,
      console_pid_before: initialPid,
      console_pid_after: restartedPid,
      same_run: recoveredRun.id === initialRun.id,
      same_session: recoveredRun.lease.native_session_id === initialRunDetail.lease.native_session_id,
    };
    if (!evidence.crash_and_resume.same_run || !evidence.crash_and_resume.same_session) {
      throw new Error("crash recovery changed the run or native session identity");
    }

    const completedTask = await waitFor("automatic task completion", async () => {
      const task = await taskForBead(crashBead.id);
      return ["done", "closed"].includes(task?.state) ? task : null;
    }, { timeoutMs, intervalMs: 2_000 });
    const appliedOutbox = await waitFor("automatic governed Beads close settlement", async () => {
      const page = await call("company_os_list_beads_outbox", { company_id: companyId, status: "applied", limit: 100 });
      return page.operations?.find((operation) => operation.bead_id === crashBead.id && operation.operation === "close") ?? null;
    }, { timeoutMs, intervalMs: 2_000 });
    const outboxDetail = await call("company_os_get_beads_outbox_operation", { company_id: companyId, operation_id: appliedOutbox.id });
    const completionEvents = await call("company_os_list_task_events", { company_id: companyId, task_id: crashTask.id, limit: 2_000 });
    evidence.automatic_claim_and_completion = {
      bead_id: crashBead.id,
      task_id: completedTask.id,
      final_state: completedTask.state,
      run_id: initialRun.id,
      outbox_operation: outboxDetail,
      task_events: completionEvents,
    };

    const failureBead = createBead(
      `MCP five-loop approved-recovery proof ${suffix}`,
      "Isolated failure/recovery proof. Run the shell command `false` as the required task action. A non-zero result means this task failed: do not mask it as success and do not edit repository files.",
    );
    sync();
    const failureTask = await waitFor("projected failure-proof task", () => taskForBead(failureBead.id), { timeoutMs: 240_000 });
    await prepareAndAwaitClaim(failureBead, failureTask, workerToken);
    await waitFor("native failure run", async () => {
      const runs = await runsForTask(failureTask.id);
      return runs.find((candidate) => candidate.status === "error") ?? null;
    }, { timeoutMs, intervalMs: 2_000 });
    const proposal = await waitFor("automatic replanner proposal", async () => {
      const tasks = await listTasks();
      return tasks.find((task) => task.parent_task_id === failureTask.id && task.capability_refs?.some((ref) => ref.kind === "replanner" && ref.ref === "replan_proposal"));
    }, { timeoutMs, intervalMs: 5_000 });
    await apiRequest("POST", `/api/company/tasks/${proposal.id}/decision`, {
      decision_mode: "auto",
      actor: "five-loop-proof",
      reason: "retry",
    }, `five-loop-recovery-${suffix}`);
    const recovery = await waitFor("automatic approved recovery execution", async () => {
      const page = await call("company_os_list_recovery_executions", {
        company_id: companyId,
        proposal_task_id: proposal.id,
        status: "applied",
        limit: 20,
      });
      return page.executions?.[0] ?? page.recovery_executions?.[0] ?? null;
    }, { timeoutMs: 300_000, intervalMs: 2_000 });
    const recoveryEvents = await call("company_os_list_task_events", { company_id: companyId, task_id: proposal.id, limit: 2_000 });
    evidence.approved_recovery = {
      failed_task_id: failureTask.id,
      proposal_task_id: proposal.id,
      execution: recovery,
      proposal_events: recoveryEvents,
    };

    sync();
    const projectionPages = await waitFor("complete zero-drift projection scan", async () => {
      const pages = [];
      let cursor;
      do {
        const page = await call("company_os_list_beads_projection_proofs", { company_id: companyId, limit: 100, ...(cursor ? { cursor } : {}) });
        pages.push(page);
        cursor = page.next_cursor || undefined;
      } while (cursor);
      const proofBeadsPresent = [crashBead.id, failureBead.id].every((id) => pages.some((page) => page.proofs?.some((proof) => proof.bead_id === id)));
      return proofBeadsPresent && pages.every((page) => page.zero_drift === true) ? pages : null;
    }, { timeoutMs: 300_000, intervalMs: 5_000 });
    const finalProjection = projectionPages.at(-1);
    if (!projectionPages.every((page) => page.zero_drift === true && page.complete === (page.next_cursor == null))) {
      throw new Error("MCP projection scan did not prove stable zero drift on every snapshot-bound page");
    }
    evidence.beads_synchronization = {
      snapshot_as_of: projectionPages[0].snapshot_as_of,
      total_links: projectionPages[0].total_links,
      pages: projectionPages.length,
      integrity: projectionPages[0].integrity,
      zero_drift: finalProjection.zero_drift,
      proof_beads_present: [crashBead.id, failureBead.id].every((id) => projectionPages.some((page) => page.proofs?.some((proof) => proof.bead_id === id))),
    };
    if (!evidence.beads_synchronization.proof_beads_present) throw new Error("proof Beads were missing from the complete MCP scan");

    const soakStarted = Date.now();
    const samples = [];
    while (Date.now() - soakStarted < soakMs) {
      const health = await call("company_os_health");
      if (health?.worker_supervision?.healthy !== true) throw new Error("worker supervision degraded during unattended soak");
      const pid = readPid(pidFile);
      if (!pid || !pidAlive(pid)) throw new Error("hsm_console was not live during unattended soak");
      samples.push({ at: new Date().toISOString(), pid, worker_supervision: health.worker_supervision });
      await delay(Math.min(5_000, Math.max(250, soakMs - (Date.now() - soakStarted))));
    }
    evidence.unattended_soak = { duration_ms: Date.now() - soakStarted, samples };
    evidence.completed_at = new Date().toISOString();
    evidence.passed = true;
  } finally {
    await client.close();
    const artifactDir = resolve(repoRoot, "artifacts/company-os-five-loop");
    mkdirSync(artifactDir, { recursive: true, mode: 0o700 });
    const artifact = resolve(artifactDir, `${suffix}.json`);
    writeFileSync(artifact, `${JSON.stringify(evidence, null, 2)}\n`, { mode: 0o600 });
    process.stdout.write(`${JSON.stringify({ artifact, passed: evidence.passed === true, proof_id: suffix })}\n`);
  }
}

run().catch((error) => {
  process.stderr.write(`company-os-five-loop-proof: ${error instanceof Error ? error.stack || error.message : String(error)}\n`);
  process.exitCode = 1;
});
