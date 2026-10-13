import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

import {
  backendPhaseFromMode,
  parseRunExecution,
  parseRunStatus,
} from "../app/lib/runtime-contract.ts";
import {
  classifyAgentChatOutcome,
  workerLoopStateForStatus,
} from "../app/lib/agent-chat-outcome.ts";

const ROOT = resolve(import.meta.dirname, "..");

test("waiting is preserved and never projected as a running execution phase", () => {
  assert.equal(parseRunStatus("waiting"), "waiting");
  assert.equal(backendPhaseFromMode("worker", "waiting").phase, "done");
  assert.equal(parseRunExecution({ execution_mode: "worker" }, "waiting").phase, "done");
  assert.deepEqual(
    parseRunExecution(
      { execution_backend: "rlm_repl", execution_phase: "running" },
      "waiting",
    ),
    { backend: "rlm_repl", phase: "done", mode: "worker" },
  );
  assert.deepEqual(
    parseRunExecution(
      { execution_backend: "native_hermes", execution_phase: "running" },
      "waiting",
    ),
    { backend: "hsm_native_worker", phase: "done", mode: "worker" },
  );
});

test("agent runs panel has an explicit waiting visual and operator decision", () => {
  const panel = readFileSync(
    resolve(ROOT, "app/components/console/AgentRunsPanel.tsx"),
    "utf8",
  );

  assert.match(panel, /"running"\s*\|\s*"waiting"\s*\|\s*"success"/);
  assert.match(panel, /status === "waiting"/);
  assert.match(panel, /Waiting for operator input/);
});

test("verified run projection maps durable waiting to blocked", () => {
  const projection = readFileSync(resolve(ROOT, "app/lib/verified-task-run.ts"), "utf8");
  assert.match(projection, /run\.status === "waiting"[^\n]*return "blocked"/);
});

test("agent chat treats waiting snapshot as a handoff and never patches it to error", () => {
  const server = readFileSync(resolve(ROOT, "app/lib/agent-chat-server.ts"), "utf8");
  const monitorStart = server.indexOf("async function monitorDirectWorker");
  const waitingBranch = server.indexOf('if (observation.status === "waiting")', monitorStart);
  const terminalBranch = server.indexOf(
    'if (observation.status === "success" || observation.status === "error")',
    monitorStart,
  );
  assert(waitingBranch >= 0, "missing waiting handoff branch");
  assert(waitingBranch < terminalBranch, "waiting must settle before success/error logic");
  assert.match(server.slice(waitingBranch, terminalBranch), /return waitingWorkerResult/);

  const resultStart = server.indexOf("function waitingWorkerResult");
  const resultEnd = server.indexOf("type WorkerCompletionRejection", resultStart);
  const resultBuilder = server.slice(resultStart, resultEnd);
  assert.match(resultBuilder, /status:\s*"waiting"/);
  assert.doesNotMatch(resultBuilder, /method:\s*"PATCH"/);
});

test("agent chat error projections use compare-and-set guards so waiting wins races", () => {
  const server = readFileSync(resolve(ROOT, "app/lib/agent-chat-server.ts"), "utf8");
  assert.doesNotMatch(
    server,
    /patchTaskRunTelemetryError|\/run-telemetry`,\s*\{[^]*run_status:\s*"error"/,
    "Console must not overwrite the worker-owned task-wide snapshot",
  );

  const patchStart = server.indexOf("async function patchRejectedWorkerRun");
  const patchEnd = server.indexOf("async function rejectNoEvidenceTimeout", patchStart);
  const rejectionPatch = server.slice(patchStart, patchEnd);
  assert.match(rejectionPatch, /status:\s*"error"/);
  assert.match(rejectionPatch, /expected_status:\s*"running"/);

  for (const helper of [
    "rejectNoEvidenceTimeout",
    "handleTerminalWorker",
    "finishTerminalTelemetryTimeout",
  ]) {
    const helperStart = server.indexOf(`function ${helper}`);
    const nextHelper = server.indexOf("\nasync function ", helperStart + 1);
    const helperSource = server.slice(helperStart, nextHelper < 0 ? undefined : nextHelper);
    assert.match(
      helperSource,
      /patchRejectedWorkerRun/,
      `${helper} must use the compare-and-set rejection patch`,
    );
  }
});

test("waiting dispatch results remain pending and map to an elicitation loop", () => {
  assert.equal(
    classifyAgentChatOutcome({
      ok: true,
      status: "waiting",
      executionVerified: false,
      finalized: true,
    }),
    "worker_handoff_pending",
  );
  assert.equal(workerLoopStateForStatus("running"), "running");
  assert.equal(workerLoopStateForStatus("waiting"), "waiting_elicitation");
  assert.equal(workerLoopStateForStatus("success"), "completed");
  assert.equal(workerLoopStateForStatus("error"), "completed");
});

test("all AgentChat worker consumers preserve waiting loop state", () => {
  const server = readFileSync(resolve(ROOT, "app/lib/agent-chat-server.ts"), "utf8");
  const turnImplementation = readFileSync(
    resolve(ROOT, "app/lib/agent-chat-stream-server.ts"),
    "utf8",
  );
  assert.match(server, /status:\s*"running"\s*\|\s*"waiting"\s*\|\s*"success"\s*\|\s*"error"/);
  assert.match(
    turnImplementation,
    /workerLoopStateForStatus\(result\.status\)/,
    "the shared AgentChat implementation must map waiting explicitly",
  );

  for (const relativePath of [
    "app/api/skill-run/route.ts",
    "app/api/agent-runs/resume/route.ts",
  ]) {
    const source = readFileSync(resolve(ROOT, relativePath), "utf8");
    assert.match(
      source,
      /workerLoopStateForStatus\(result\.status\)/,
      `${relativePath} must map waiting explicitly`,
    );
    assert.doesNotMatch(
      source,
      /result\.status === "running" \? "running" : "completed"/,
      `${relativePath} must not collapse waiting into completed`,
    );
  }

  for (const relativePath of [
    "app/api/agent-chat-reply/route.ts",
    "app/api/agent-chat-reply/stream/route.ts",
  ]) {
    const source = readFileSync(resolve(ROOT, relativePath), "utf8");
    assert.match(
      source,
      /runAgentChatTurn/,
      `${relativePath} must delegate waiting semantics to the shared turn engine`,
    );
  }
});

test("operator elicitation responses use Company OS while Rust owns executor control", () => {
  const route = readFileSync(
    resolve(ROOT, "app/api/agent-runs/interaction/route.ts"),
    "utf8",
  );
  const controller = readFileSync(
    resolve(ROOT, "../../src/company_os/execution_controller.rs"),
    "utf8",
  );
  assert.match(route, /action === "reject" \? "decline" : "accept"/);
  assert.doesNotMatch(route, /\? "reject"\s*:\s*action === "respond" \? "respond"/);
  assert.match(route, /companyOsServerFetch/);
  assert.doesNotMatch(route, /HSM_EXECUTOR_URL|HSM_EXECUTOR_CONTROL_TOKEN|Authorization:\s*`Bearer/);
  assert.match(controller, /HSM_EXECUTOR_CONTROL_TOKEN/);
  assert.match(controller, /bearer_auth\(control_token\)/);
  assert.match(controller, /elicitation is not pending for this company run/);
});

test("an elicitation answer leaves the run metadata to Company OS", () => {
  const route = readFileSync(
    resolve(ROOT, "app/api/agent-runs/interaction/route.ts"),
    "utf8",
  );
  const controller = readFileSync(
    resolve(ROOT, "../../src/company_os/execution_controller.rs"),
    "utf8",
  );
  const admission = readFileSync(resolve(ROOT, "../../src/company_os/http_ops.rs"), "utf8");
  const start = route.indexOf("async function relayElicitationResponse(");
  const end = route.indexOf("async function decideInteraction(", start);
  assert.ok(start >= 0 && end > start, "elicitations have their own relay");
  assert.match(
    route.slice(end),
    /if \(kind === "elicitation"\) \{\s*return relayElicitationResponse\(/,
    "an elicitation returns through its relay before the approval flow",
  );
  const elicitation = route.slice(start, end);
  // The host admits only a human owner or admin, so the signed-in session's
  // principal must ride on the upstream call.
  assert.match(route, /resolveCompanyPrincipalSession\(req\)/);
  assert.match(route, /withCompanyOsPrincipal\(\s*session\?\.token,/);
  assert.match(elicitation, /\/interactions\/\$\{encodeURIComponent\(resumeToken\)\}\/respond/);
  assert.doesNotMatch(elicitation, /PATCH|pending_interactions|loop_state:/);
  assert.doesNotMatch(
    route.slice(end),
    /\/interactions\//,
    "the PATCH-backed approval flow must not call the elicitation route",
  );
  // The host settles the run in its own transaction and receipts it.
  assert.match(controller, /"run_elicitation_dispatch_claimed"/);
  assert.match(controller, /"run_elicitation_response_delivered"/);
  assert.match(admission, /"api\/company\/companies\/\*\/agent-runs\/\*\/interactions\/\*\/respond",/);
});
