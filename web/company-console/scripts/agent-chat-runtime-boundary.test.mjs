import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const ROOT = new URL("../", import.meta.url);

async function source(path) {
  return readFile(new URL(path, ROOT), "utf8");
}

test("company-scoped AgentChat uses the authenticated Company OS runtime client", async () => {
  const [replyRoute, streamServer, temporal, chatServer, provider] = await Promise.all([
    source("app/api/agent-chat-reply/route.ts"),
    source("app/lib/agent-chat-stream-server.ts"),
    source("app/lib/agent-chat-temporal.ts"),
    source("app/lib/agent-chat-server.ts"),
    source("app/lib/agent-chat-provider.mjs"),
  ]);

  assert.match(replyRoute, /readCompanyRuntimeChatBackend\(companyId\)/);
  assert.match(replyRoute, /const fetch = companyOsServerFetch/);
  assert.match(streamServer, /readCompanyRuntimeChatBackend\(companyId\)/);
  assert.match(streamServer, /const fetch = companyOsServerFetch/);
  assert.match(temporal, /const fetch = companyOsServerFetch/);
  assert.match(chatServer, /provider: "company_os"/);
  assert.match(chatServer, /\/runtime\/v1/);
  assert.match(provider, /backend\?\.provider === "company_os"/);
});

test("Rust Company OS chat endpoint owns the RuntimeSession lifecycle", async () => {
  const [httpApi, openAiAdapter] = await Promise.all([
    source("../../src/company_os/http_api.rs"),
    source("../../src/api/openai_v1.rs"),
  ]);

  assert.match(httpApi, /runtime\/v1\/chat\/completions/);
  assert.match(httpApi, /RuntimeSurface::Console/);
  assert.match(openAiAdapter, /RuntimeSession::new\(surface/);
  assert.match(openAiAdapter, /AgentEventKind::AssistantDelta/);
  assert.match(openAiAdapter, /AgentEventKind::RunCompleted/);
  assert.match(openAiAdapter, /RuntimeTerminal::Failed/);
});
