import assert from "node:assert/strict";
import test from "node:test";
import { invokeCompanyOsAction, registeredCommandRequest, type CompanyOsActionAdapters } from "./action-system.js";
import { executeActionCli, parseActionCli } from "./action-cli.js";
import { CompanyOsMcpClient, createCompanyOsToolHandlers } from "./client.js";
import { createCompanyOsMcpServer } from "./tool-definitions.js";
import { readFile } from "node:fs/promises";

const adapters: CompanyOsActionAdapters = {
  refreshCockpit: async () => ({ ready: false }),
  dispatchCommand: async () => ({ accepted: true }),
};

test("the console browser adapter is byte-identical to the canonical action system", async () => {
  const canonical = await readFile(new URL("../src/action-system.ts", import.meta.url), "utf8");
  const browser = await readFile(new URL("../../../web/company-console/app/lib/generated/company-os-action-system.ts", import.meta.url), "utf8");
  assert.equal(browser, canonical, "run the MCP service build to regenerate the browser adapter");
});

test("refresh completion records observation without claiming runtime or chat readiness", async () => {
  const result = await invokeCompanyOsAction({ action: "cockpit.refresh" }, adapters).completion;
  assert.equal(result.status, "succeeded");
  assert.equal(result.evidence, "snapshot_observed");
  assert.deepEqual(result.data, { ready: false });
  assert.equal(result.chatReplyVerified, false);
});

test("an action handle completes only after its external operation settles", async () => {
  let release: (value: unknown) => void = () => {};
  const observed = new Promise<unknown>((resolve) => { release = resolve; });
  const handle = invokeCompanyOsAction({ action: "cockpit.refresh" }, { ...adapters, refreshCockpit: () => observed });
  let completed = false;
  const joined = handle.completion.then((result) => { completed = true; return result; });
  await Promise.resolve();
  assert.equal(completed, false, "accepting the action cannot complete its pending operation");
  release({ ready: true });
  assert.equal((await joined).operationId, handle.operationId);
});

test("remote adapters cannot start a local workspace", async () => {
  const result = await invokeCompanyOsAction({ action: "workspace.start" }, adapters).completion;
  assert.equal(result.status, "failed");
  assert.match(result.error ?? "", /trusted local operator/);
});

test("a launcher exit cannot replace a runtime readiness check", async () => {
  const result = await invokeCompanyOsAction({ action: "workspace.start" }, {
    ...adapters, startWorkspace: async () => ({ runtime_ready: false, workspace_url: "http://localhost:3050" }),
  }).completion;
  assert.equal(result.status, "failed");
});

test("CLI startup completes a one-shot launch and verifies the labelled status URL", async () => {
  const commands: string[][] = [];
  const result = await executeActionCli(["invoke", "workspace.start"], async (file, args, options) => {
    assert.equal(file, "bash");
    commands.push(args.slice(1));
    if (args[1] === "up") {
      assert.equal(options.env?.HSM_AGENTCHAT_STAY_RESIDENT, "0", "startup completion must not wait for a resident monitor");
      return { stdout: "company-os: http://127.0.0.1:3050/workspace/start\n" };
    }
    return { stdout: "company-os: http://127.0.0.1:3050/workspace/start\n" };
  }) as { status: string; data: unknown; chatReplyVerified: boolean };
  assert.deepEqual(commands, [["up", "--no-open"], ["status"]]);
  assert.equal(result.status, "succeeded");
  assert.deepEqual(result.data, { runtime_ready: true, workspace_url: "http://127.0.0.1:3050/workspace/start" });
  assert.equal(result.chatReplyVerified, false);
});

test("CLI startup fails when the status probe refuses readiness", async () => {
  const result = await executeActionCli(["invoke", "workspace.start"], async (_file, args) => {
    if (args[1] === "status") throw new Error("workspace is not ready");
    return { stdout: "launcher exited successfully" };
  }) as { status: string; evidence: string };
  assert.equal(result.status, "failed");
  assert.equal(result.evidence, "failure");
});

test("an accepted command without a terminal receipt is not successful", async () => {
  const result = await invokeCompanyOsAction({ action: "command.dispatch", command: { operation: "company_os.pack.validate" } }, adapters).completion;
  assert.equal(result.status, "failed");
  assert.deepEqual(result.data, { accepted: true });
});

test("a successful host receipt retains its durable execution identity", async () => {
  const receipt = { execution_id: "host-execution", status: "succeeded" };
  const result = await invokeCompanyOsAction({ action: "command.dispatch", command: { operation: "company_os.pack.validate" } }, {
    ...adapters, dispatchCommand: async () => ({ schema: "hsm.company_os.command_dispatch.v1", status: "succeeded", executionId: "host-execution", receipt }),
  }).completion;
  assert.equal(result.status, "succeeded");
  assert.equal(result.evidence, "command_receipted");
  assert.equal(result.chatReplyVerified, false);
  assert.deepEqual((result.data as { receipt: unknown }).receipt, receipt);
});

test("a command response cannot borrow another execution's receipt", async () => {
  const result = await invokeCompanyOsAction({ action: "command.dispatch", command: { operation: "company_os.pack.validate" } }, {
    ...adapters, dispatchCommand: async () => ({ schema: "hsm.company_os.command_dispatch.v1", status: "succeeded", executionId: "one", receipt: { execution_id: "two", status: "succeeded" } }),
  }).completion;
  assert.equal(result.status, "failed");
});

test("transport failures settle the owned action handle", async () => {
  const result = await invokeCompanyOsAction({ action: "cockpit.refresh" }, {
    ...adapters, refreshCockpit: async () => { throw new Error("service disconnected"); },
  }).completion;
  assert.equal(result.status, "failed");
  assert.equal(result.error, "service disconnected");
});

test("CLI dispatch preserves exact forwarded arguments and governed context", () => {
  const result = parseActionCli(["invoke", "command.dispatch", "--operation", "company_os.pack.validate", "--company-id", "company", "--idempotency-key", "key", "--confirm", "--json", "--", "--json", "a b"]);
  assert.ok("input" in result && result.input.action === "command.dispatch");
  const request = registeredCommandRequest(result.input.command, "cli");
  assert.deepEqual(request, { operation: "company_os.pack.validate", args: ["--json", "a b"], idempotency_key: "key", surface: "cli" });
});

test("CLI action parsing refuses arbitrary launcher flags and unknown operations", () => {
  assert.throws(() => parseActionCli(["invoke", "workspace.start", "--force-restart"]), /no arguments/);
  assert.throws(() => parseActionCli(["invoke", "shell.exec"]), /Unknown Company OS action/);
});

test("MCP actions retain tenant admission and refuse remote lifecycle effects", async () => {
  let requests = 0;
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test", defaultCompanyId: "one", principalCompanyId: "one", principalToken: "test-principal", approvalMode: "strict",
    fetchImpl: async () => { requests++; return new Response("{}"); },
  });
  const tools = createCompanyOsToolHandlers(client);
  await assert.rejects(tools.company_os_action({ action: "workspace.start" }), /trusted local operator/);
  await assert.rejects(tools.company_os_action({ action: "cockpit.refresh", company_id: "two" }), /company/i);
  await assert.rejects(tools.company_os_action({ action: "command.dispatch", command: { operation: "company_os.pack.validate" } }), /confirmation/i);
  assert.equal(requests, 0, "refused actions must have no remote effect");
});

test("MCP cockpit action observes host status without asserting local provider access", async () => {
  const urls: string[] = [];
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test", defaultCompanyId: "one", principalCompanyId: "one",
    fetchImpl: async (url) => { urls.push(String(url)); return new Response("{}"); },
  });
  const result = await createCompanyOsToolHandlers(client).company_os_action({ action: "cockpit.refresh" });
  assert.equal(result.status, "succeeded");
  assert.deepEqual(urls.sort(), ["http://company.test/api/company/companies/one/operator/status", "http://company.test/api/company/health"]);
  assert.equal((result.data as { local_provider_credentials: string }).local_provider_credentials, "not_observed");
});

test("the generic action tool stays contextual and outside read-only scopes", () => {
  const runtime = createCompanyOsMcpServer({ loadAuthFiles: false, toolScope: new Set(["company_os_health"]) });
  assert.equal(runtime.toolDefinitions.get("company_os_action")?.authority, "contextual");
  assert.equal(runtime.registeredTools.has("company_os_action"), false);
});
