import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  buildHarborCommand,
  summarizeHarborJob,
} from "./apex-external-runner.mjs";

test("APEX runner uses the Company OS adapter with one concurrent Harbor trial", () => {
  const plan = buildHarborCommand({
    apexRoot: "/opt/apex",
    taskPath: "/opt/apex-tasks/task-1",
    model: "gpt-5.6-luna",
    jobName: "company-os-apex-task-1",
    agentEnv: {
      OPENAI_BASE_URL: "http://proxy/v1",
      CODEX_AUTH_JSON_PATH: "/private/auth.json",
    },
  });

  assert.equal(plan.command, "harbor");
  assert.deepEqual(plan.args, [
    "run",
    "-p", "/opt/apex-tasks/task-1",
    "--yes",
    "--agent-import-path", "scripts.company_os_harbor_codex:CompanyOSHostCodex",
    "-m", "gpt-5.6-luna",
    "--job-name", "company-os-apex-task-1",
    "--n-concurrent", "1",
    "--agent-env", "OPENAI_BASE_URL=http://proxy/v1",
    "--agent-env", "CODEX_AUTH_JSON_PATH=/private/auth.json",
  ]);
  assert.match(plan.env.PYTHONPATH, /\/opt\/apex$/u);
});

test("APEX runner can build the unmodified reference command for comparison", () => {
  const plan = buildHarborCommand({
    apexRoot: "/opt/apex",
    taskPath: "/opt/apex-tasks/task-1",
    model: "anthropic/claude-opus-5",
    jobName: "apex-reference-task-1",
    agentImportPath: "apex_loop_truncated_tools_agent:ApexLoopTruncatedToolsAgent",
  });

  assert.equal(plan.args[5], "apex_loop_truncated_tools_agent:ApexLoopTruncatedToolsAgent");
  assert.equal(plan.args.includes("--agent-env"), false);
});

test("APEX runner records an explicit Harbor memory override when requested", () => {
  const plan = buildHarborCommand({
    apexRoot: "/opt/apex",
    taskPath: "/opt/apex-tasks/task-1",
    model: "gpt-5.6-luna",
    jobName: "company-os-apex-task-1",
    overrideMemoryMb: 12288,
  });

  assert.deepEqual(plan.args.slice(-2), ["--override-memory-mb", "12288"]);
});

test("APEX runner refuses to report success without raw and model-facing trajectories", () => {
  const root = mkdtempSync(join(tmpdir(), "apex-runner-test-"));
  const agentDir = join(root, "trials", "trial-0", "agent");
  mkdirSync(agentDir, { recursive: true });
  writeFileSync(join(root, "result.json"), JSON.stringify({ verifier_result: { rewards: { reward: 1 } } }));

  const outcome = summarizeHarborJob(root, 0);

  assert.equal(outcome.status, "error");
  assert.match(outcome.reason, /trajectory/i);
});

test("APEX runner reports a grader failure without losing its two trajectories", () => {
  const root = mkdtempSync(join(tmpdir(), "apex-runner-test-"));
  const agentDir = join(root, "trials", "trial-0", "agent");
  mkdirSync(agentDir, { recursive: true });
  writeFileSync(join(agentDir, "trajectory.native.json"), "{\"schema_version\":\"codex-exec-json.v1\",\"events\":[]}");
  writeFileSync(join(agentDir, "trajectory.json"), "{\"steps\":[]}");
  writeFileSync(join(root, "result.json"), JSON.stringify({ verifier_result: { rewards: { reward: 0 } } }));

  const outcome = summarizeHarborJob(root, 0);

  assert.equal(outcome.status, "error");
  assert.equal(outcome.score, 0);
  assert.equal(outcome.artifacts.native_trajectories.length, 1);
  assert.equal(outcome.artifacts.atif_trajectories.length, 1);
});

test("APEX runner ignores Harbor's aggregate result and gates the trial trajectory", () => {
  const root = mkdtempSync(join(tmpdir(), "apex-runner-test-"));
  const trial = join(root, "trials", "trial-0");
  const agentDir = join(trial, "agent");
  mkdirSync(agentDir, { recursive: true });
  writeFileSync(join(root, "result.json"), JSON.stringify({ n_total_trials: 1, stats: {} }));
  writeFileSync(join(trial, "result.json"), JSON.stringify({ verifier_result: { rewards: { reward: 1 } } }));
  writeFileSync(join(agentDir, "trajectory.native.json"), JSON.stringify({ events: [] }));
  writeFileSync(join(agentDir, "trajectory.json"), JSON.stringify({
    schema_version: "ATIF-v1.7",
    extra: { mcp_preflight: { status: "passed", output: "world ready" } },
    steps: [
      { step_id: 1, source: "user", message: "Use world" },
      { step_id: 2, source: "agent", tool_calls: [{ function_name: "tool_search" }] },
      { step_id: 3, source: "agent", tool_calls: [{ function_name: "mcp__world__filesystem_search" }] },
    ],
  }));

  const outcome = summarizeHarborJob(root, 0);

  assert.equal(outcome.status, "success");
  assert.equal(outcome.score, 1);
  assert.equal(outcome.gates.passed, true);
});

test("APEX runner rejects connector and web-search escapes even with reward 1", () => {
  const root = mkdtempSync(join(tmpdir(), "apex-runner-test-"));
  const agentDir = join(root, "trials", "trial-0", "agent");
  mkdirSync(agentDir, { recursive: true });
  writeFileSync(join(root, "result.json"), JSON.stringify({ verifier_result: { rewards: { reward: 1 } } }));
  writeFileSync(join(agentDir, "trajectory.native.json"), JSON.stringify({ events: [] }));
  writeFileSync(join(agentDir, "trajectory.json"), JSON.stringify({
    schema_version: "ATIF-v1.7",
    extra: { mcp_preflight: { status: "passed", output: "world ready" } },
    steps: [
      { step_id: 1, source: "user", message: "Use world" },
      { step_id: 2, source: "agent", tool_calls: [{ function_name: "tool_search" }] },
      { step_id: 3, source: "agent", tool_calls: [
        { function_name: "mcp__world__filesystem_search" },
        { function_name: "mcp__codex_apps__list_messages" },
        { function_name: "web_search" },
      ] },
    ],
  }));

  const outcome = summarizeHarborJob(root, 0);

  assert.equal(outcome.status, "error");
  assert.equal(outcome.score, 1);
  assert.match(outcome.reason, /forbidden tools/i);
});
