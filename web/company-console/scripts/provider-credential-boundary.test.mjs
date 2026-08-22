import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const ROOT = new URL("../", import.meta.url);
const source = (path) => readFile(new URL(path, ROOT), "utf8");

const providerNames = /OPENROUTER_API_KEY|HSM_OPENROUTER_API_KEY|OPENROUTER_API_BASE/;

test("Next startup does not load provider credentials", async () => {
  const [nextConfig, launcher] = await Promise.all([
    source("next.config.mjs"),
    source("scripts/run-next-with-path.sh"),
  ]);
  assert.doesNotMatch(nextConfig, providerNames);
  assert.doesNotMatch(launcher, providerNames);
});

test("Compose keeps provider configuration on API, not console", async () => {
  const compose = await source("../../docker-compose.company-os.yml");
  const consoleStart = compose.indexOf("\n  console:");
  assert.notEqual(consoleStart, -1);
  const consoleEnd = compose.indexOf("\nvolumes:", consoleStart);
  const consoleService = compose.slice(consoleStart, consoleEnd === -1 ? compose.length : consoleEnd);
  assert.doesNotMatch(consoleService, providerNames);

  const apiStart = compose.indexOf("\n  api:");
  assert.notEqual(apiStart, -1);
  const apiEnd = compose.indexOf("\n  console:", apiStart);
  const apiService = compose.slice(apiStart, apiEnd);
  assert.match(apiService, /OPENROUTER_API_KEY/);
});

test("canonical Company turns use the authenticated runtime backend", async () => {
  const [chatServer, replyRoute, streamServer, provider] = await Promise.all([
    source("app/lib/agent-chat-server.ts"),
    source("app/api/agent-chat-reply/route.ts"),
    source("app/lib/agent-chat-stream-server.ts"),
    source("app/lib/agent-chat-provider.mjs"),
  ]);
  assert.match(chatServer, /provider: "company_os"/);
  assert.match(chatServer, /companyOsServerFetch/);
  assert.match(replyRoute, /readCompanyRuntimeChatBackend\(companyId\)/);
  assert.match(streamServer, /readCompanyRuntimeChatBackend\(companyId\)/);
  assert.doesNotMatch(provider, /process\.env|resolveAgentChatBackendFromEnv|readOpenRouterApiKeyFromEnv/);
});
