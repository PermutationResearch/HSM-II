#!/usr/bin/env node
// Start the installed OMP TUI only after Company OS admits an exact terminal run.
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { realpathSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { homedir } from "node:os";
import { defaultCliAuth } from "../services/company-os-mcp-server/dist/cli-client.js";
import { persistActiveCompanyBinding } from "../services/company-os-mcp-server/dist/active-company-binding.js";
import { resolveTerminalChatClient } from "../services/company-os-mcp-server/dist/terminal-chat-client.js";

const root = realpathSync(join(dirname(fileURLToPath(import.meta.url)), ".."));
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const model = process.env.HSM_COMPANY_OS_TERN_MODEL || "openai-codex/gpt-5.6-sol";

function options(argv) {
  let selectedModel = model;
  let company = process.env.HSM_COMPANY_ID || null;
  let prompt = null;
  for (let i = 0; i < argv.length; i++) {
    const item = argv[i];
    if (item === "--model" && argv[i + 1]) selectedModel = argv[++i];
    else if (item === "--company" && argv[i + 1]) company = argv[++i];
    else if (item === "--prompt" && argv[i + 1]) prompt = argv[++i];
    else if (item === "--help" || item === "-h") {
      console.log("Usage: companyos chat [--company ID] [--model MODEL] [--prompt TEXT]\nStarts a host-governed OMP TUI. --prompt runs one noninteractive turn.");
      process.exit(0);
    } else throw new Error("Unknown chat option: " + item);
  }
  if (!selectedModel || selectedModel.length > 256 || /[\s\x00-\x1f]/.test(selectedModel)) {
    throw new Error("Invalid OMP model identity.");
  }
  if (company && !UUID.test(company)) throw new Error("Invalid company ID.");
  return { selectedModel, company, prompt };
}

function hostBinding(selectedModel, reference) {
  return {
    schema: "hsm.company_os.host_model_binding.v1",
    provider: "omp", model: selectedModel, source: "terminal_selected",
    attestation: { authority: "companyos_terminal", reference },
    fallback_policy: "deny", requested_model: selectedModel,
    effective_model: selectedModel,
  };
}

function checkedGrant(value, companyId, modelId, cwd) {
  const runId = value?.run?.id;
  const signed = value?.run_capability_grant;
  const claims = signed?.claims;
  if (!UUID.test(runId ?? "") || !UUID.test(claims?.grant_id ?? "")
      || !signed?.payload || !signed?.signature
      || claims.company_id !== companyId || claims.run_id !== runId
      || claims.provider !== "omp" || claims.model !== modelId
      || claims.delegable !== false || claims.workspace_roots?.length !== 1
      || claims.workspace_roots[0] !== cwd || !claims.scopes?.includes("company_os:tasks")) {
    throw new Error("The host did not return a matching signed terminal run grant.");
  }
  return { runId, signed, claims };
}

async function finish(grant, status) {
  const url = `http://127.0.0.1:3847/api/company/companies/${grant.claims.company_id}/agent-runs/${grant.runId}/capability-actions/finish`;
  const response = await fetch(url, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      "x-hsm-run-capability-grant": grant.signed.payload,
      "x-hsm-run-capability-signature": grant.signed.signature,
    },
    body: JSON.stringify({
      schema: "hsm.company_os.run_capability_finish.v1",
      grant_payload: grant.signed.payload,
      grant_signature: grant.signed.signature,
      outcome: status === 0 ? "success" : "error",
      summary: status === 0 ? "OMP terminal session completed" : "OMP terminal session exited with an error",
    }),
    signal: AbortSignal.timeout(15_000),
  });
  const value = await response.json().catch(() => ({}));
  if (!response.ok || value.run_id !== grant.runId || !UUID.test(value.receipt_event_id ?? "")) {
    throw new Error(`Host did not settle OMP run ${grant.runId} (HTTP ${response.status}).`);
  }
  return value;
}

async function run() {
  const { selectedModel, company, prompt } = options(process.argv.slice(2));
  const auth = defaultCliAuth(false);
  const { client, companyId, session } = await resolveTerminalChatClient(auth, process.env, {
    requireCliSession: true,
  });
  if (company && companyId !== company) throw new Error(`CLI is signed into ${companyId}, not ${company}.`);
  if (!session?.scopes.includes("company_os:tasks")) throw new Error("CLI session lacks company_os:tasks.");
  const cwd = realpathSync(process.cwd());
  const externalRunId = `companyos-terminal:${randomUUID()}`;
  const binding = hostBinding(selectedModel, externalRunId);
  const admitted = await client.post(`/api/company/companies/${companyId}/agent-runs`, {
    external_run_id: externalRunId, external_system: "companyos-terminal",
    summary: "Governed OMP terminal session",
    meta: {
      execution_mode: "worker", execution_backend: "company_os_provider_broker",
      runtime_surface: "companyos_terminal", provider: "omp", model: selectedModel,
      host_model_binding: binding, principal: session.principal,
      scope: session.scopes, requested_workspace_roots: [cwd],
      request_allow_subagents: false, request_desktop_control: false,
    },
  });
  const grant = checkedGrant(admitted, companyId, selectedModel, cwd);
  await persistActiveCompanyBinding(companyId, client.principalToken);
  console.error(`Company OS · ${companyId} · governed OMP run ${grant.runId}`);
  let exit;
  try {
    const child = spawn(join(root, "scripts", "company-os-provider-broker"), [
      "--provider", "omp", "--protocol", "tui",
    ], {
      cwd, stdio: "inherit",
      env: {
      ...process.env,
      COMPANY_OS_BROKER_PROVIDER: "omp",
      COMPANY_OS_BROKER_COMPANY_ID: companyId,
      COMPANY_OS_BROKER_PRINCIPAL: grant.claims.principal,
      COMPANY_OS_BROKER_SCOPES: grant.claims.scopes.join(","),
      COMPANY_OS_BROKER_RUN_ID: grant.runId,
      COMPANY_OS_BROKER_MODEL: selectedModel,
      COMPANY_OS_BROKER_RUN_GRANT: grant.signed.payload,
      COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE: grant.signed.signature,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA: binding.schema,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER: binding.provider,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL: binding.model,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE: binding.source,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY: binding.attestation.authority,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE: binding.attestation.reference,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY: binding.fallback_policy,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL: binding.effective_model,
      COMPANY_OS_TUI_PROMPT: prompt ?? "",
      COMPANY_OS_CLI_CREDENTIAL_FILE: join(homedir(), "Library", "Application Support", "Company OS", "cli-refresh.json"),
      },
    });
    exit = await new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("exit", (code, signal) => resolve({ code: code ?? 1, signal }));
    });
  } catch (error) {
    await finish(grant, 1).catch((settlementError) => {
      console.error(`Company OS could not settle failed run ${grant.runId}: ${settlementError.message}`);
    });
    throw error;
  }
  const receipt = await finish(grant, exit.code);
  console.error(`Company OS run receipt ${receipt.receipt_event_id}`);
  if (exit.code !== 0) process.exitCode = exit.code;
}

run().catch((error) => {
  console.error("companyos chat: " + error.message);
  process.exitCode = 1;
});
