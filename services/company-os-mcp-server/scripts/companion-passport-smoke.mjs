#!/usr/bin/env node

import assert from "node:assert/strict";
import { readFileSync, statSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StdioClientTransport } from "@modelcontextprotocol/sdk/client/stdio.js";
import { CompanyOsMcpApiError, CompanyOsMcpClient } from "../dist/client.js";

const packageRoot = resolve(import.meta.dirname, "..");
const authHome = resolve(process.env.HSMII_HOME ?? process.env.COMPANY_OS_INSTALL_DIR ?? "");
assert.ok(authHome, "HSMII_HOME or COMPANY_OS_INSTALL_DIR is required");

const transport = new StdioClientTransport({
  command: process.execPath,
  args: [fileURLToPath(new URL("../dist/mcp-server.js", import.meta.url))],
  cwd: packageRoot,
  env: {
    ...process.env,
    HSMII_HOME: authHome,
    HSM_COMPANY_API_BASE: process.env.HSM_COMPANY_API_BASE ?? "http://127.0.0.1:3847",
  },
  stderr: "pipe",
});
const client = new Client({ name: "company-os-companion-passport-smoke", version: "1.0.0" });

function payload(result, toolName) {
  const text = result.content?.find((item) => item.type === "text")?.text;
  if (result.isError) {
    const safe = typeof text === "string"
      ? text.replace(/(?:hsmp_|Bearer\s+)[A-Za-z0-9._-]+/gi, "[redacted]").slice(0, 2_000)
      : "no bounded error payload";
    throw new Error(`${toolName} returned an MCP error: ${safe}`);
  }
  assert.equal(typeof text, "string", `${toolName} did not return JSON text`);
  return JSON.parse(text);
}

async function call(name, args = {}) {
  return payload(await client.callTool({ name, arguments: args }), name);
}

function assertPrivateBinding(path, schema) {
  const resolved = resolve(path);
  assert.ok(resolved.startsWith(`${authHome}/`), `binding escaped the private auth home: ${resolved}`);
  assert.equal(statSync(resolved).mode & 0o777, 0o600, `${resolved} must be mode 0600`);
  const binding = JSON.parse(readFileSync(resolved, "utf8"));
  assert.equal(binding.schema, schema);
  assert.equal(typeof binding.principal_token, "string");
  assert.ok(binding.principal_token.length >= 16);
  return binding;
}

function installBearer() {
  const raw = readFileSync(resolve(authHome, ".env"), "utf8");
  const line = raw.split(/\r?\n/).find((candidate) => candidate.startsWith("COMPANY_OS_API_TOKEN="));
  assert.ok(line, "private install environment is missing COMPANY_OS_API_TOKEN");
  return line.slice("COMPANY_OS_API_TOKEN=".length);
}

async function commissionHost(host, ordinal) {
  const nonce = `${Date.now()}-${process.pid}-${ordinal}`;
  const companyName = `Company OS ${host} acceptance ${nonce}`;
  const started = await call("company_passport_start", {
    session: {
      mode: "assisted",
      currentStage: "identity",
      identity: { companyName, industry: "generic_smb" },
      operatingNotes: "Company owner approves sensitive work and reviews every governed change set.",
      decisions: {},
      authorityConfirmed: false,
      changeSetConfirmed: false,
      sourceFreshness: [],
    },
  });
  assert.equal(started.status, "draft");

  const prepared = await call("company_passport_prepare", {
    session_id: started.id,
    session_version: started.version,
    company_name: companyName,
    vertical_template: "generic_smb",
    pack_contract_id: "generic_smb_core_v1",
    transcript: [
      `${companyName} is a general services company.`,
      "Urgent requests have a same day SLA; normal requests receive a response within 24h.",
      "The operating team targets ten completed requests per day and reviews throughput weekly.",
      "The company owner must approve refunds, budget changes, and other sensitive actions.",
      "Legal replies and unreviewed external commitments are blocked and escalated.",
    ].join("\n"),
  });
  assert.equal(typeof prepared.session_version, "number");
  assert.ok(prepared.draft);

  const answered = await call("company_passport_answer", {
    session_id: started.id,
    version: prepared.session_version,
    session: {
      mode: "assisted",
      currentStage: "verify",
      identity: { companyName, industry: "generic_smb" },
      operatingNotes: "Company owner approves sensitive work and reviewed this exact change set.",
      decisions: {},
      draft: prepared.draft,
      authorityConfirmed: true,
      changeSetConfirmed: true,
      sourceFreshness: [],
      industryPackId: "generic_smb_core_v1",
      industryPackVersion: 1,
    },
  });
  assert.equal(answered.session.authorityConfirmed, true);
  assert.equal(answered.session.changeSetConfirmed, true);

  const commissioned = await call("company_passport_commission", {
    host,
    session_id: started.id,
    session_version: answered.version,
    confirm: true,
  });
  const serialized = JSON.stringify(commissioned);
  assert.equal(commissioned.commissioned, true);
  assert.equal(commissioned.host, host);
  assert.doesNotMatch(serialized, /principal_token|hsmp_[A-Za-z0-9_-]+/);
  assertPrivateBinding(commissioned.owner_binding_path, "hsm.company_os.owner_binding.v1");
  const hostBinding = assertPrivateBinding(
    commissioned.host_binding_path,
    "hsm.company_os.host_binding.v1",
  );

  const passport = await call("company_passport_get", { session_id: started.id });
  assert.equal(passport.status, "commissioned");
  assert.equal(passport.companyId, commissioned.company_id);

  const tasks = await call("company_os_list_tasks", { company_id: commissioned.company_id, limit: 20 });
  assert.ok(tasks, `${host} scoped authority could not read its commissioned task ledger`);
  const taskRows = Array.isArray(tasks) ? tasks : Array.isArray(tasks.tasks) ? tasks.tasks : [];
  assert.ok(taskRows.length > 0, `${host} Passport did not create a task to prove execution refusal`);

  const hostClient = new CompanyOsMcpClient({
    apiBase: process.env.HSM_COMPANY_API_BASE ?? "http://127.0.0.1:3847",
    bearerToken: installBearer(),
    principalToken: hostBinding.principal_token,
    principalCompanyId: commissioned.company_id,
    defaultCompanyId: commissioned.company_id,
    actor: commissioned.host_principal,
  });
  try {
    await hostClient.post(
      `/api/company/tasks/${encodeURIComponent(taskRows[0].id)}/execute-worker`,
      { actor: commissioned.host_principal },
      {
        principalCompanyId: commissioned.company_id,
        headers: { "Idempotency-Key": `companion-refusal-${started.id}` },
      },
    );
    assert.fail("companion mode unexpectedly admitted native model execution");
  } catch (error) {
    assert.ok(error instanceof CompanyOsMcpApiError);
    assert.equal(error.status, 503);
    assert.equal(error.body?.error, "companion_host_managed_execution");
  }
  return {
    host,
    company_id: commissioned.company_id,
    principal: commissioned.host_principal,
    delegated_scope_count: commissioned.delegated_scopes.length,
  };
}

try {
  await client.connect(transport);
  const instructions = client.getInstructions() ?? "";
  assert.match(instructions, /If no commissioned company exists/);
  const tools = await client.listTools();
  for (const required of [
    "company_passport_start",
    "company_passport_prepare",
    "company_passport_answer",
    "company_passport_commission",
    "company_os_list_tasks",
  ]) {
    assert.ok(tools.tools.some((tool) => tool.name === required), `${required} is not advertised`);
  }

  const health = await call("company_os_health");
  assert.equal(health.postgres_ok, true);
  assert.equal(health.agent_runtime?.worker?.execute_worker, false);
  assert.deepEqual(health.agent_runtime?.worker?.llm_providers, []);

  const results = [];
  results.push(await commissionHost("codex", 1));
  results.push(await commissionHost("claude", 2));
  process.stdout.write(`${JSON.stringify({ ok: true, hosts: results }, null, 2)}\n`);
} finally {
  await client.close();
}
