#!/usr/bin/env node
// Start the installed OMP TUI only after Company OS admits an exact terminal run.
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { realpathSync } from "node:fs";
import { rm } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { homedir } from "node:os";
import { defaultCliAuth } from "../services/company-os-mcp-server/dist/cli-client.js";
import { persistActiveCompanyBinding } from "../services/company-os-mcp-server/dist/active-company-binding.js";
import { resolveTerminalChatClient } from "../services/company-os-mcp-server/dist/terminal-chat-client.js";
import { writeRunGrantFile } from "../services/company-os-mcp-server/dist/run-grant-file.js";
import {
  checkedTerminalGrant,
  finishTerminalRun,
  grantForSettlement,
  keepTerminalGrantFresh,
  renewTerminalGrant,
} from "./company-os-chat-finish.mjs";

const root = realpathSync(join(dirname(fileURLToPath(import.meta.url)), ".."));
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const model = process.env.HSM_COMPANY_OS_TERN_MODEL || "openai-codex/gpt-5.6-sol";

function options(argv) {
  let selectedModel = model;
  let company = process.env.HSM_COMPANY_ID || null;
  let prompt = null;
  let start = null;
  for (let i = 0; i < argv.length; i++) {
    const item = argv[i];
    if (item === "--model" && argv[i + 1]) selectedModel = argv[++i];
    else if (item === "--company" && argv[i + 1]) company = argv[++i];
    else if (item === "--prompt" && argv[i + 1]) prompt = argv[++i];
    else if (item === "--start" && argv[i + 1]) start = argv[++i];
    else if (item === "--help" || item === "-h") {
      console.log("Usage: companyos chat [--company ID] [--model MODEL] [--prompt TEXT | --start TEXT]\nStarts a host-governed OMP TUI. --prompt runs one noninteractive turn; --start opens the TUI with TEXT as its first message.");
      process.exit(0);
    } else throw new Error("Unknown chat option: " + item);
  }
  if (!selectedModel || selectedModel.length > 256 || /[\s\x00-\x1f]/.test(selectedModel)) {
    throw new Error("Invalid OMP model identity.");
  }
  if (company && !UUID.test(company)) throw new Error("Invalid company ID.");
  if (prompt !== null && start !== null) throw new Error("Use --prompt or --start, not both.");
  return { selectedModel, company, prompt, start };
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

async function run() {
  const { selectedModel, company, prompt, start } = options(process.argv.slice(2));
  const auth = defaultCliAuth(false);
  const authHome = resolve(process.env.HSM_COMPANY_OS_AUTH_HOME
    ?? process.env.HSMII_HOME
    ?? join(homedir(), ".hsmii"));
  const terminalEnv = { ...process.env, HSM_COMPANY_OS_AUTH_HOME: authHome };
  const { client, companyId, session } = await resolveTerminalChatClient(auth, terminalEnv, {
    requireCliSession: true,
    requireLocal: true,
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
  const admission = { companyId, externalRunId, modelId: selectedModel, cwd };
  const grant = checkedTerminalGrant(admitted, admission);
  let runClient = client;
  const refreshRunClient = async () => {
    // CLI refresh rotates the refresh credential and revokes the previous
    // access token. The OMP MCP child uses the same credential store, so its
    // tool calls may have invalidated the token captured at admission.
    const refreshed = await resolveTerminalChatClient(auth, terminalEnv, {
      requireCliSession: true,
      requireLocal: true,
    });
    const sameScopes = refreshed.session?.scopes.length === session.scopes.length
      && session.scopes.every((scope) => refreshed.session.scopes.includes(scope));
    if (refreshed.companyId !== companyId
        || refreshed.session?.principal !== session.principal
        || !sameScopes
        || !refreshed.session?.scopes.includes("company_os:tasks")) {
      throw new Error("CLI session authority changed during the governed run; refusing to renew or settle it");
    }
    runClient = refreshed.client;
    return runClient;
  };
  // Children started with the admission grant read each renewal from this
  // private file (hsm.company_os.run_grant_file.v1).
  const grantFile = join(authHome, "company-os", "run-grants", `${grant.runId}.json`);
  const publish = (current) => writeRunGrantFile(grantFile, {
    company_id: companyId, run_id: current.runId,
    payload: current.signed.payload, signature: current.signed.signature,
  });
  const renewWithClient = async (currentClient, current) => {
    const next = await renewTerminalGrant(currentClient, admission, current);
    await publish(next);
    return next;
  };
  const renew = async (current) => renewWithClient(await refreshRunClient(), current);
  await persistActiveCompanyBinding(companyId, client.principalToken, terminalEnv);
  // Admission and settlement use this managed host. Keep the nested broker's
  // provider-evidence write on that same origin and bind it to this run's
  // company even if the shell carries another API alias or active selection.
  terminalEnv.HSM_COMPANY_API_BASE = client.apiBase;
  terminalEnv.HSM_COMPANY_OS_BINDING_FILE = join(
    authHome,
    "company-os-tenants",
    `${companyId}.env`,
  );
  console.error(`Company OS · ${companyId} · governed OMP run ${grant.runId}`);
  let exit;
  // Keep the run's newest grant live and published, so a session longer than
  // one grant can still act and settle, and the host does not reconcile it as
  // orphaned.
  const freshness = keepTerminalGrantFresh(renew, grant);
  const settle = async (status) => {
    await freshness.stop();
    const renewalError = freshness.lastError();
    if (renewalError) {
      console.error(`Company OS grant renewal failed during run ${grant.runId}: ${renewalError.message}`);
    }
    // Refresh once after the child exits: its MCP server may have rotated the
    // CLI access token after the last parent-side grant renewal. Use this
    // current CLI identity only to transport the request; the exact signed
    // run grant remains the authority for settlement.
    try {
      await refreshRunClient();
    } catch (error) {
      console.error(`Company OS could not refresh the CLI session before settling run ${grant.runId}: ${error.message}`);
    }
    const settlementGrant = await grantForSettlement(
      (current) => renewWithClient(runClient, current),
      freshness.latest(),
    ).catch((error) => {
      console.error(`Company OS could not renew the grant before settling run ${grant.runId}: ${error.message}`);
      return freshness.latest();
    });
    try {
      return await finishTerminalRun(runClient, settlementGrant, status);
    } finally {
      await rm(grantFile, { force: true });
    }
  };
  try {
    await publish(grant);
    const child = spawn(join(root, "scripts", "company-os-provider-broker"), [
      "--provider", "omp", "--protocol", "tui",
    ], {
      cwd, stdio: "inherit",
      env: {
      ...terminalEnv,
      COMPANY_OS_BROKER_PROVIDER: "omp",
      COMPANY_OS_BROKER_COMPANY_ID: companyId,
      COMPANY_OS_BROKER_PRINCIPAL: grant.claims.principal,
      COMPANY_OS_BROKER_SCOPES: grant.claims.scopes.join(","),
      COMPANY_OS_BROKER_RUN_ID: grant.runId,
      COMPANY_OS_BROKER_MODEL: selectedModel,
      COMPANY_OS_BROKER_RUN_GRANT: grant.signed.payload,
      COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE: grant.signed.signature,
      COMPANY_OS_BROKER_RUN_GRANT_FILE: grantFile,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA: binding.schema,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER: binding.provider,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL: binding.model,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE: binding.source,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY: binding.attestation.authority,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE: binding.attestation.reference,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY: binding.fallback_policy,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL: binding.effective_model,
      COMPANY_OS_TUI_PROMPT: prompt ?? "",
      COMPANY_OS_TUI_START: start ?? "",
      COMPANY_OS_CLI_CREDENTIAL_FILE: join(homedir(), "Library", "Application Support", "Company OS", "cli-refresh.json"),
      },
    });
    exit = await new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("exit", (code, signal) => resolve({ code: code ?? 1, signal }));
    });
  } catch (error) {
    await settle(1).catch((settlementError) => {
      console.error(`Company OS could not settle failed run ${grant.runId}: ${settlementError.message}`);
    });
    throw error;
  }
  const receipt = await settle(exit.code);
  console.error(`Company OS run receipt ${receipt.receipt_event_id}`);
  if (exit.code !== 0) process.exitCode = exit.code;
}

run().catch((error) => {
  console.error("companyos chat: " + error.message);
  process.exitCode = 1;
});
