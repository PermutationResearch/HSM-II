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
  const waitingBranch = server.indexOf('if (taskRunStatus === "waiting")');
  const legacyTerminalBranch = server.indexOf(
    'if (taskRunStatus === "success" || taskRunStatus === "error")',
  );
  assert(waitingBranch >= 0, "missing waiting handoff branch");
  assert(waitingBranch < legacyTerminalBranch, "waiting must settle before success/error logic");
  const branch = server.slice(waitingBranch, legacyTerminalBranch);
  assert.match(branch, /status:\s*"waiting"/);
  assert.doesNotMatch(branch, /method:\s*"PATCH"/);
});

test("agent chat error projections use compare-and-set guards so waiting wins races", () => {
  const server = readFileSync(resolve(ROOT, "app/lib/agent-chat-server.ts"), "utf8");
  assert.doesNotMatch(
    server,
    /patchTaskRunTelemetryError|\/run-telemetry`,\s*\{[^]*run_status:\s*"error"/,
    "Console must not overwrite the worker-owned task-wide snapshot",
  );

  const workerPollStart = server.indexOf("const endAt = Date.now()");
  const workerPollEnd = server.indexOf("return {\n    ok: true,\n    runId", workerPollStart);
  const workerPoll = server.slice(workerPollStart, workerPollEnd);
  const errorPatches = workerPoll.split(/status:\s*"error"/).slice(1);
  assert(errorPatches.length >= 4, "expected worker error projection branches");
  for (const [index, suffix] of errorPatches.entries()) {
    assert.match(
      suffix.slice(0, 700),
      /expected_status:\s*"running"/,
      `worker error patch ${index + 1} must be compare-and-set guarded`,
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
  assert.match(server, /status:\s*"running"\s*\|\s*"waiting"\s*\|\s*"success"\s*\|\s*"error"/);

  for (const relativePath of [
    "app/lib/agent-chat-stream-server.ts",
    "app/api/agent-chat-reply/route.ts",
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
