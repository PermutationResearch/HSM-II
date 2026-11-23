import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { buildChatCompletionRequest } from "../app/lib/agent-chat-provider.mjs";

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
  const consoleService = compose.slice(
    consoleStart,
    consoleEnd === -1 ? compose.length : consoleEnd,
  );
  assert.doesNotMatch(consoleService, providerNames);

  const apiStart = compose.indexOf("\n  api:");
  assert.notEqual(apiStart, -1);
  const apiEnd = compose.indexOf("\n  console:", apiStart);
  const apiService = compose.slice(apiStart, apiEnd);
  assert.match(apiService, /OPENROUTER_API_KEY/);
});

test("canonical Company turns use the authenticated runtime backend", async () => {
  const provider = await source("app/lib/agent-chat-provider.mjs");
  assert.doesNotMatch(
    provider,
    /process\.env|resolveAgentChatBackendFromEnv|readOpenRouterApiKeyFromEnv/,
  );

  const configured = {
    OPENROUTER_API_KEY: "provider-secret-fixture",
    HSM_OPENROUTER_API_KEY: "provider-secret-fixture",
    OPENROUTER_API_BASE: "https://provider.invalid/v1",
    HSM_COMPANY_API_BEARER_TOKEN: "transport-fixture",
  };
  const previous = new Map(Object.keys(configured).map((key) => [key, process.env[key]]));
  const originalFetch = globalThis.fetch;
  const requests = [];
  Object.assign(process.env, configured);
  globalThis.fetch = async (input, init) => {
    requests.push({ url: String(input), init });
    return Response.json({ ok: true });
  };
  try {
    const { readCompanyRuntimeChatBackend } = await import("../app/lib/agent-chat-server.ts");
    const { companyOsServerFetch, withCompanyOsPrincipal } =
      await import("../app/lib/company-os-server-auth.ts");
    const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const backend = readCompanyRuntimeChatBackend(companyId);
    assert.equal(backend.provider, "company_os");
    assert.ok(backend.baseUrl.endsWith(`/api/company/companies/${companyId}/runtime/v1`));
    assert.equal(
      backend.apiKey,
      "company-os-runtime",
      "provider credentials stay on the Company OS API",
    );
    const request = buildChatCompletionRequest({
      backend,
      messages: [{ role: "user", content: "status" }],
      maxTokens: 32,
      temperature: 0,
      stream: false,
    });
    const response = await withCompanyOsPrincipal(
      "principal-fixture",
      () =>
        companyOsServerFetch(request.url, {
          method: "POST",
          headers: request.headers,
          body: request.body,
        }),
      companyId,
    );
    assert.deepEqual(await response.json(), { ok: true });
    assert.equal(requests.length, 1);
    assert.equal(requests[0].url, `${backend.baseUrl}/chat/completions`);
    const headers = new Headers(requests[0].init.headers);
    assert.equal(headers.get("authorization"), "Bearer transport-fixture");
    assert.equal(headers.get("x-hsm-principal-token"), "principal-fixture");
    assert.doesNotMatch(
      JSON.stringify({ url: requests[0].url, headers: [...headers], body: requests[0].init.body }),
      /provider-secret-fixture|provider\.invalid/,
    );
  } finally {
    globalThis.fetch = originalFetch;
    for (const [key, value] of previous) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
});
