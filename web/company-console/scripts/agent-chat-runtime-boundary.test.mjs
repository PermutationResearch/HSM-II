import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const ROOT = new URL("../", import.meta.url);

async function source(path) {
  return readFile(new URL(path, ROOT), "utf8");
}

test("company-scoped AgentChat uses one authenticated Company OS turn engine", async () => {
  const [replyRoute, streamRoute, turnEngine, streamServer, temporal, chatServer, provider, integrations] = await Promise.all([
    source("app/api/agent-chat-reply/route.ts"),
    source("app/api/agent-chat-reply/stream/route.ts"),
    source("app/lib/agent-chat-turn-engine.ts"),
    source("app/lib/agent-chat-stream-server.ts"),
    source("app/lib/agent-chat-temporal.ts"),
    source("app/lib/agent-chat-server.ts"),
    source("app/lib/agent-chat-provider.mjs"),
    source("app/lib/agent-chat-integrations.ts"),
  ]);

  assert.match(replyRoute, /runAgentChatTurn/);
  assert.match(streamRoute, /runAgentChatTurn/);
  assert.match(turnEngine, /executeAgentChatTurnImplementation/);
  assert.match(replyRoute, /companyId, taskId, and persona required/);
  assert.match(streamRoute, /companyId, taskId, and persona required/);
  assert.match(streamServer, /readCompanyRuntimeChatBackend\(companyId, hostModelBinding\)/);
  assert.match(streamServer, /const fetch = companyOsServerFetch/);
  assert.match(temporal, /const fetch = companyOsServerFetch/);
  assert.match(chatServer, /provider: "company_os"/);
  assert.match(chatServer, /\/runtime\/v1/);
  assert.match(provider, /backend\?\.provider === "company_os"/);
  assert.doesNotMatch(replyRoute, /readAgentChatBackend/);
  assert.doesNotMatch(replyRoute, /readCompanyRuntimeChatBackend/);
  assert.doesNotMatch(streamRoute, /readAgentChatBackend/);
  assert.doesNotMatch(streamRoute, /readCompanyRuntimeChatBackend/);
  assert.doesNotMatch(streamServer, /readAgentChatBackend\s*\(/);
  assert.doesNotMatch(streamServer, /process\.cwd\s*\(/);
  for (const [name, sourceText] of [
    ["reply route", replyRoute],
    ["stream route", streamRoute],
    ["stream server", streamServer],
    ["chat server", chatServer],
    ["worker integration policy", integrations],
  ]) {
    assert.doesNotMatch(
      sourceText,
      /finalizeAgentChatContinualStack|agent-chat-continual-stack/,
      `${name} must not reach the legacy Console continual runtime`,
    );
  }
});

test("Rust Company OS chat endpoint owns the RuntimeSession lifecycle", async () => {
  const [_httpApi, httpCompanies, apiHttpContracts, openAiAdapter, httpOps] = await Promise.all([
    source("../../src/company_os/http_api.rs"),
    source("../../src/company_os/http_companies.rs"),
    source("../../crates/company-os-api/src/http.rs"),
    source("../../src/api/openai_v1.rs"),
    source("../../src/company_os/http_ops.rs"),
  ]);

  assert.match(httpCompanies, /company_os_api::http::COMPANY_RUNTIME_CHAT_PATH/);
  assert.match(apiHttpContracts, /COMPANY_RUNTIME_CHAT_PATH/);
  assert.match(apiHttpContracts, /runtime\/v1\/chat\/completions/);
  assert.match(httpCompanies, /RuntimeSurface::Console/);
  assert.match(openAiAdapter, /RuntimeSession::new\(surface/);
  assert.match(openAiAdapter, /AgentEventKind::AssistantDelta/);
  assert.match(openAiAdapter, /AgentEventKind::RunCompleted/);
  assert.match(openAiAdapter, /RuntimeTerminal::Failed/);
  assert.match(
    httpOps,
    /MutationScopeRule::contains\("\/runtime\/v1\/chat\/completions", SCOPE_TOOLS\)/,
    "concrete tenant chat paths must not fall through to global mutation authority",
  );
});

test("Console and ops model utilities enter RuntimeSession", async () => {
  const [consoleSource, nativeAdapter, inboxDraft] = await Promise.all([
    source("../../src/console/mod.rs"),
    source("../../src/company_os/native_runtime_adapter.rs"),
    source("../../src/bin/hsm_inbox_draft.rs"),
  ]);

  assert.equal(
    consoleSource.match(/run_managed_model_turn\(/g)?.length,
    3,
    "each live Console utility must enter the managed runtime adapter",
  );
  assert.match(nativeAdapter, /pub async fn run_managed_model_turn/);
  assert.match(nativeAdapter, /RuntimeSession::new\(surface, session_id, executor\)/);
  assert.match(inboxDraft, /run_managed_model_turn\(/);
  assert.match(inboxDraft, /RuntimeSurface::HeadlessCli/);
});

test("Console execution fallbacks cannot bypass Company OS", async () => {
  const [canonicalDispatch, profileServer, chatServer, skillRoute, controller, claudeHarnessServer] = await Promise.all([
    source("app/lib/canonical-worker-dispatch.ts"),
    source("app/lib/execution-profiles-server.ts"),
    source("app/lib/agent-chat-server.ts"),
    source("app/api/skill-run/route.ts"),
    source("../../src/company_os/execution_controller.rs"),
    source("../../services/claude-harness/src/server.ts"),
  ]);

  await assert.rejects(
    source("app/lib/agent-chat-company-harness.ts"),
    { code: "ENOENT" },
    "the extracted Company harness client is retired",
  );
  assert.doesNotMatch(canonicalDispatch, /agent-chat-company-harness|harnessCompleted|runExtractedCompanyHarnessTurn/);
  assert.doesNotMatch(chatServer, /handleCanonicalHarness|finalizeCanonicalHarnessSuccess/);
  assert.doesNotMatch(claudeHarnessServer, /runCompanyTask|company_runner/);
  assert.match(claudeHarnessServer, /resolveHarnessDriver\(runReq\.driver, process\.env\)/);
  assert.doesNotMatch(canonicalDispatch, /canonicalRunPreferred/, "no harness-preference switch remains");
  assert.doesNotMatch(profileServer, /harnessHealthy|canonicalRunPreferred/, "profile dispatch has no harness inputs");
  assert.match(canonicalDispatch, /companyOsServerFetch\(`\$\{UPSTREAM\}\/api\/company\/health`/);
  assert.doesNotMatch(canonicalDispatch, /HSM_EXECUTOR_URL/);
  assert.doesNotMatch(chatServer, /executeSkillLlmFlow|tryOpenCodeEscalation|runOperatorAxGateTurn/);
  assert.doesNotMatch(chatServer, /\$\{OR_BASE\}\/chat\/completions/);
  assert.match(skillRoute, /externalRunId: body\.external_run_id/);
  assert.match(skillRoute, /persistAgentNote: body\.persist_note !== false/);
  assert.match(skillRoute, /waitForTelemetryMs/);
  assert.match(skillRoute, /dispatchSkillToWorker/);
  assert.match(controller, /"claude_harness" \| "ax_harness" => Err\(\(/);
  assert.match(controller, /StatusCode::GONE/);
  assert.match(controller, /legacy harness execution is isolated from Company task settlement/);
});

test("Council, interactions, and runtime status stay behind Company OS", async () => {
  const [council, interaction, runtime, executionController, apiHttp] = await Promise.all([
    source("app/api/council/deliberate/route.ts"),
    source("app/api/agent-runs/interaction/route.ts"),
    source("app/lib/agent-chat-runtime.ts"),
    source("../../src/company_os/execution_controller.rs"),
    source("../../crates/company-os-api/src/http.rs"),
  ]);

  assert.match(council, /companyOsServerFetch/);
  assert.match(council, /readCompanyRuntimeChatBackend/);
  assert.doesNotMatch(council, /readOpenRouterApiKey|OPENROUTER|OR_BASE/);
  assert.doesNotMatch(interaction, /HSM_EXECUTOR_URL|HSM_EXECUTOR_CONTROL_TOKEN|\/elicit\/respond\//);
  assert.match(interaction, /agent-runs\/\$\{encodeURIComponent\(runId\)\}\/interactions/);
  assert.match(apiHttp, /EXECUTOR_ELICITATION_RESPONSE_PATH/);
  assert.match(executionController, /EXECUTOR_ELICITATION_RESPONSE_PATH/);
  assert.match(executionController, /elicitation is not pending for this company run/);
  assert.doesNotMatch(runtime, /node:child_process|spawnSync|company-os-persona-sidecar-dependencies/);
});
