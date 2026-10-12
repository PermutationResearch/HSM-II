import assert from "node:assert/strict";
import test from "node:test";

import {
  DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS,
  extractBearerToken,
  hasValidRemoteMcpBearer,
  resolveCompanyOsRemoteMcpConfig,
} from "./remote-mcp-config.js";

function validEnv(): Record<string, string> {
  return {
    HSM_COMPANY_API_BASE: "http://127.0.0.1:3847",
    HSM_COMPANY_ID: "company-1",
    HSM_COMPANY_PRINCIPAL_TOKEN: "principal-secret",
    HSM_COMPANY_PRINCIPAL_COMPANY_ID: "company-1",
    HSM_COMPANY_OS_REMOTE_MCP_TOKEN: "grok-secret",
  };
}

test("remote configuration fails closed without the Grok token and principal binding", () => {
  assert.throws(
    () => resolveCompanyOsRemoteMcpConfig({ HSM_COMPANY_ID: "company-1" }),
    /HSM_COMPANY_OS_REMOTE_MCP_TOKEN/,
  );

  const env = validEnv();
  delete env.HSM_COMPANY_PRINCIPAL_TOKEN;
  assert.throws(() => resolveCompanyOsRemoteMcpConfig(env), /HSM_COMPANY_PRINCIPAL_TOKEN/);
});

test("the default remote scope is explicitly read-only and bounded to one company", () => {
  const env = validEnv();
  env.HSM_COMPANY_MCP_APPROVAL_MODE = "permissive";
  const config = resolveCompanyOsRemoteMcpConfig(env);
  assert.deepEqual([...config.toolScope], DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS);
  assert.equal(config.allowMutations, false);
  assert.equal(config.approvalMode, "bound");
  assert.equal(config.companyId, "company-1");
  assert.equal(config.principalCompanyId, "company-1");
  assert.equal(config.port, 3850);
  assert.equal(config.path, "/mcp");
  assert.equal(config.maxBodyBytes, 1_048_576);
});

test("remote mutations require an explicit operator opt-in", () => {
  const env = validEnv();
  env.HSM_COMPANY_OS_REMOTE_MCP_TOOLS = "company_os_create_task";
  assert.throws(
    () => resolveCompanyOsRemoteMcpConfig(env),
    /HSM_COMPANY_OS_REMOTE_MCP_ALLOW_MUTATIONS=1/,
  );

  env.HSM_COMPANY_OS_REMOTE_MCP_ALLOW_MUTATIONS = "1";
  const config = resolveCompanyOsRemoteMcpConfig(env);
  assert.deepEqual([...config.toolScope], ["company_os_create_task"]);
  assert.equal(config.allowMutations, true);
});

test("a principal company mismatch is refused before the HTTP server starts", () => {
  const env = validEnv();
  env.HSM_COMPANY_PRINCIPAL_COMPANY_ID = "company-2";
  assert.throws(() => resolveCompanyOsRemoteMcpConfig(env), /binding to match/);
});

test("remote bearer parsing accepts only one bearer token and compares it safely", () => {
  assert.equal(extractBearerToken("Bearer grok-secret"), "grok-secret");
  assert.equal(extractBearerToken("bEaReR grok-secret"), "grok-secret");
  assert.equal(extractBearerToken("Bearer grok-secret extra"), undefined);
  assert.equal(extractBearerToken("Basic grok-secret"), undefined);
  assert.equal(hasValidRemoteMcpBearer("Bearer grok-secret", "grok-secret"), true);
  assert.equal(hasValidRemoteMcpBearer("Bearer wrong", "grok-secret"), false);
  assert.equal(hasValidRemoteMcpBearer(undefined, "grok-secret"), false);
});

test("OAuth mode requires a trusted HTTPS issuer, JWKS, and exact MCP resource", () => {
  const env = validEnv();
  delete env.HSM_COMPANY_OS_REMOTE_MCP_TOKEN;
  env.HSM_COMPANY_OS_REMOTE_MCP_OAUTH_ISSUER = "https://auth.example.test";
  env.HSM_COMPANY_OS_REMOTE_MCP_OAUTH_JWKS_URI = "https://auth.example.test/jwks.json";
  env.HSM_COMPANY_OS_REMOTE_MCP_RESOURCE = "https://mcp.example.test/mcp";
  env.HSM_COMPANY_OS_ZERON_OAUTH_REDIRECT_URI = "http://127.0.0.1:3851/oauth/callback";
  const resolved = resolveCompanyOsRemoteMcpConfig(env);
  assert.equal(resolved.inboundToken, undefined);
  assert.equal(resolved.oauth?.resource, "https://mcp.example.test/mcp");
  assert.equal(resolved.oauth?.zeronRedirectUri, env.HSM_COMPANY_OS_ZERON_OAUTH_REDIRECT_URI);

  env.HSM_COMPANY_OS_REMOTE_MCP_TOKEN = "legacy-bypass";
  assert.throws(() => resolveCompanyOsRemoteMcpConfig(env), /exactly one/);
  delete env.HSM_COMPANY_OS_REMOTE_MCP_TOKEN;
  env.HSM_COMPANY_OS_REMOTE_MCP_RESOURCE = "https://mcp.example.test/another";
  assert.throws(() => resolveCompanyOsRemoteMcpConfig(env), /path must match/);
  env.HSM_COMPANY_OS_REMOTE_MCP_RESOURCE = "http://mcp.example.test/mcp";
  assert.throws(() => resolveCompanyOsRemoteMcpConfig(env), /absolute HTTPS/);
  env.HSM_COMPANY_OS_REMOTE_MCP_RESOURCE = "https://mcp.example.test/mcp";
  env.HSM_COMPANY_OS_ZERON_OAUTH_REDIRECT_URI = "https://evil.example.test/callback";
  assert.throws(() => resolveCompanyOsRemoteMcpConfig(env), /loopback HTTP or same-host HTTPS/);
});
