import { runInDurableObject } from "cloudflare:test";
import { exports } from "cloudflare:workers";
import { fauxAssistantMessage, fauxToolCall, type JsonObject, type TranscriptContext } from "@earendil-works/pi-ai";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PiAgent } from "../src/agent.ts";
import { agentStub, BASE_GRANT, COMPANY_ID, FakeCompanyOs, GRANT, release, scriptModels, call } from "./helpers.ts";

let fake: FakeCompanyOs;
beforeEach(() => {
  fake = new FakeCompanyOs();
  fake.install();
});
afterEach(() => {
  vi.restoreAllMocks();
});

function toolResultText(context: TranscriptContext): string {
  const result = [...context.messages].reverse().find((message) => message.role === "toolResult");
  return result && result.role === "toolResult" ? result.content.map((part) => ("text" in part ? part.text : "")).join("") : "";
}

/** Names of the tools the last turn installed for the model. */
async function offeredTools(stub: ReturnType<typeof agentStub>["stub"]): Promise<string[]> {
  return runInDurableObject(stub, async (instance: PiAgent) =>
    (await instance.runtime(false)).registry.snapshot().tools().map(({ tool }) => tool.name));
}

/** One turn in which the model calls `tool` with `args`; returns what the model saw as the result. */
async function turnCalling(name: string, stub: ReturnType<typeof agentStub>["stub"], tool: string, args: JsonObject) {
  const seen: TranscriptContext[] = [];
  await scriptModels(stub, [
    (context) => {
      seen.push(context);
      return fauxAssistantMessage(fauxToolCall(tool, args), { stopReason: "toolUse" });
    },
    (context) => {
      seen.push(context);
      return fauxAssistantMessage("reported");
    },
  ]);
  (await call(stub, "chat", name, { text: `please run ${tool}` }));
  return { result: toolResultText(seen[1]!), seen };
}

const CALL_ARGS = { tool_key: "finance.list_invoices", args: { month: "2026-09" }, discovered_tool_keys: ["finance.list_invoices"], described_tool_key: "finance.list_invoices", dry_run: false };

describe("Company OS tool governance", () => {
  it("does nothing without a bound run grant", async () => {
    const { name, stub } = agentStub();
    const { result } = await turnCalling(name, stub, "company_os_discover_tools", { query: "invoices" });
    expect(result).toContain("Company OS is not connected");
    expect(fake.requests).toEqual([]);
  });

  it("authorizes a signed tool, runs only the allowed action with bound headers, then settles a receipt", async () => {
    const { name, stub } = agentStub();
    (await call(stub, "bindRun", name, GRANT));
    const { result } = await turnCalling(name, stub, "company_os_discover_tools", { query: "invoices" });

    expect(fake.requests.map((request) => request.path.split("/").slice(-2).join("/"))).toEqual([
      "capability-actions/authorize",
      "tools/discover",
      `${fake.requests[2]!.path.split("/").at(-2)}/settle`,
    ]);
    const [authorize, route, settle] = fake.requests as [typeof fake.requests[0], typeof fake.requests[0], typeof fake.requests[0]];
    expect(authorize.body).toMatchObject({
      schema: "hsm.company_os.run_capability_action.v1",
      kind: "mcp",
      tool_name: "company_os_discover_tools",
      targets: [`company:${COMPANY_ID}`],
      command: expect.stringMatching(/^sha256:[0-9a-f]{64}$/),
      risk_score: 0,
    });
    const actionId = (authorize.body as { action_id: string }).action_id;
    expect(route.headers).toMatchObject({
      "x-hsm-run-action-id": actionId,
      "x-hsm-run-tool-name": "company_os_discover_tools",
      authorization: "Bearer test-transport-token",
    });
    expect(route.body).toMatchObject({ query: "invoices" });
    expect(settle.path).toContain(`/capability-actions/${actionId}/settle`);
    expect(fake.settled).toEqual([{ actionId, outcome: "success", result_digest: expect.stringMatching(/^sha256:/) }]);
    expect(result).toContain(`receipt receipt-${actionId}`);
    expect(result).toContain('"route":"discover"');
  });

  it("pauses for a human when the host denies a call outside the signed ceiling with an approval request, then runs the approved retry", async () => {
    const { name, stub } = agentStub();
    (await call(stub, "bindRun", name, GRANT));
    // company_os_call_tool is outside every issued tool ceiling and above the 0.65 risk ceiling.
    const first = await turnCalling(name, stub, "company_os_call_tool", CALL_ARGS);
    expect(first.result).toMatch(/requires a human approval before company_os_call_tool can run \(approval_request_id [0-9a-f-]{36}\)/);
    expect(fake.requests.map((request) => request.path.endsWith("/authorize"))).toEqual([true]);
    expect(fake.settled).toEqual([]);
    const [approval] = fake.pendingApprovals();
    expect(approval).toBeDefined();

    fake.decide(approval!, "approve");
    fake.requests.length = 0;
    const second = await turnCalling(name, stub, "company_os_call_tool", CALL_ARGS);
    expect(fake.requests.map((request) => request.path.split("/").slice(-2).join("/"))).toEqual([
      "capability-actions/authorize",
      "finance.list_invoices/call",
      `${fake.requests[2]!.path.split("/").at(-2)}/settle`,
    ]);
    expect(fake.requests[0]!.body).toMatchObject({ tool_name: "company_os_call_tool", risk_score: 0.7 });
    expect(fake.requests[1]!.body).toMatchObject({ args: { month: "2026-09" }, dry_run: false, flow: { described_tool_key: "finance.list_invoices" } });
    expect(fake.settled).toMatchObject([{ outcome: "success" }]);
    expect(second.result).toContain('"route":"finance.list_invoices/call"');
  });

  it("offers only the Company OS tools the bound grant admits", async () => {
    const offered = async (grant: typeof GRANT) => {
      const { name, stub } = agentStub();
      fake.grant = grant;
      (await call(stub, "bindRun", name, grant));
      await turnCalling(name, stub, "zoom", { id: 0, n: 1 });
      return (await offeredTools(stub)).filter((tool) => tool.startsWith("company_os_") || tool.startsWith("world_"));
    };
    // The ordinary task grant has no tools transport scope: only describe can reach its route.
    expect(await offered(BASE_GRANT)).toEqual(["company_os_describe_tool"]);
    expect(await offered(GRANT)).toEqual([
      "company_os_discover_tools", "company_os_describe_tool", "company_os_call_tool",
      "world_inspect", "world_history", "world_propose", "world_call",
    ]);
  });

  it("refuses locally, with no approval request, a tool the bound grant cannot admit", async () => {
    const { name, stub } = agentStub();
    fake.grant = BASE_GRANT;
    (await call(stub, "bindRun", name, BASE_GRANT));
    await runInDurableObject(stub, async (instance) => {
      const outcome = await (instance as unknown as { companyCall: (tool: string, input: unknown, risk: number, request: (company: string) => unknown) => Promise<unknown> })
        .companyCall("company_os_call_tool", {}, 0.7, (company) => ({ method: "POST", path: `/api/company/companies/${company}/tools/x/call`, body: {} }));
      expect(outcome).toEqual({ status: "refused", reason: "this run's grant does not admit company_os_call_tool (it lacks the company_os:tools scope)" });
    });
    expect(fake.requests).toEqual([]);
    expect(fake.pendingApprovals()).toEqual([]);
  });

  it("does not run an action that needs a human approval, and says so", async () => {
    const { name, stub } = agentStub();
    (await call(stub, "bindRun", name, GRANT));
    fake.mcpDecision = "require_approval";
    const { result } = await turnCalling(name, stub, "company_os_call_tool", CALL_ARGS);
    expect(fake.requests.map((request) => request.path.endsWith("/authorize"))).toEqual([true]);
    expect(fake.settled).toEqual([]);
    expect(result).toMatch(/requires a human approval .*approval_request_id [0-9a-f-]{36}.*That call did not execute; earlier completed calls retain their receipts/);
  });

  it("does not run a denied action", async () => {
    const { name, stub } = agentStub();
    (await call(stub, "bindRun", name, GRANT));
    fake.mcpDecision = "deny";
    const { result } = await turnCalling(name, stub, "company_os_discover_tools", { query: "payroll" });
    expect(fake.requests).toHaveLength(1);
    expect(result).toBe("Company OS refused company_os_discover_tools: refused by company policy. That call did not execute; earlier completed calls retain their receipts.");
  });

  it("settles a failed route call as an error", async () => {
    const { name, stub } = agentStub();
    (await call(stub, "bindRun", name, GRANT));
    fake.toolStatus = 500;
    const { result } = await turnCalling(name, stub, "company_os_describe_tool", { tool_key: "finance.list_invoices" });
    expect(fake.settled).toMatchObject([{ outcome: "error" }]);
    expect(result).toContain("failed with HTTP 500");
  });

  it("never shows the run grant to the model or writes it to memory", async () => {
    const { name, stub } = agentStub();
    (await call(stub, "bindRun", name, GRANT));
    const { seen } = await turnCalling(name, stub, "company_os_discover_tools", { query: "invoices" });
    expect(JSON.stringify(seen)).not.toContain(GRANT.payload);
    expect(JSON.stringify((await call(stub, "log", name, 0, 100)))).not.toContain(GRANT.payload);
    expect(JSON.stringify((await call(stub, "status", name)))).not.toContain(GRANT.payload);
  });

  it("retains each authorized action's grant across renewal without exposing it in action history", async () => {
    const {name,stub}=agentStub(); await call(stub,"bindRun",name,GRANT);
    await runInDurableObject(stub,async instance => {
      const plane=instance.companyOs;
      const allowed=await plane.authorize({kind:"mcp",tool_name:"company_os_discover_tools",targets:[`company:${COMPANY_ID}`],command:"discover",risk_score:0});
      expect(allowed.decision).toBe("allow"); if(allowed.decision!=="allow") throw new Error("expected authorized action");
      plane.bind({...GRANT,payload:"renewed-private-grant"});
      expect((await plane.boundRequest(allowed,"company_os_discover_tools","GET",`/api/company/companies/${COMPANY_ID}/tools/discover`)).status).toBe(200);
      await plane.settle(allowed,"success",{done:true});
      expect(JSON.stringify(plane.actions())).not.toContain(GRANT.payload);
      expect(JSON.stringify(plane.actions())).not.toContain("renewed-private-grant");
    });
    const bound=fake.requests.find(r=>r.path.endsWith("tools/discover"))!;
    expect(bound.headers["x-hsm-run-capability-grant"]).toBe(GRANT.payload);
    expect(fake.settled).toHaveLength(1);
  });
  it("validates run bindings and refuses to move an agent to another company", async () => {
    const { name, stub } = agentStub();
    expect(release(await stub.bindRun(name, { ...GRANT, signature: "short" }))).toMatchObject({ ok: false, status: 400 });
    (await call(stub, "bindRun", name, GRANT));
    expect((await call(stub, "bindRun", name, { ...GRANT, payload: "renewed-grant" }))).toEqual({ configured: true, company_id: COMPANY_ID, run_id: GRANT.run_id });
    expect(release(await stub.bindRun(name, { ...GRANT, company_id: "33333333-3333-4333-8333-333333333333" }))).toMatchObject({ ok: false, status: 409 });
  });
});

describe("HTTP surface", () => {
  const token = "test-operator-token-0123456789abcdef";
  const worker = (exports as unknown as { default: Fetcher }).default;
  /** Status and parsed body; every body is consumed so no stream outlives its request. */
  const http = async (path: string, init: RequestInit = {}) => {
    const response = await worker.fetch(new Request(`https://pi.test${path}`, init));
    const text = await response.text();
    return { status: response.status, body: text ? JSON.parse(text) : null };
  };

  it("requires the operator token", async () => {
    expect((await http("/agents/alpha/status")).status).toBe(401);
    expect((await http("/agents/alpha/status", { headers: { authorization: "Bearer wrong" } })).status).toBe(401);
    const ok = await http("/agents/alpha/status", { headers: { authorization: `Bearer ${token}` } });
    expect(ok.status).toBe(200);
    expect(ok.body).toMatchObject({ agent: "alpha", memory: { messages: 0 } });
  });

  it("validates names and inputs", async () => {
    const auth = { authorization: `Bearer ${token}` };
    expect((await http("/agents/Not_Valid/status", { headers: auth })).status).toBe(400);
    expect((await http("/agents/alpha/zoom?id=x&n=1", { headers: auth })).status).toBe(400);
    expect((await http("/agents/alpha/self-updates/rollback", { method: "POST", headers: auth, body: JSON.stringify({ to_version: 7, reason: "x" }) })).status).toBe(404);
    expect((await http("/agents/alpha/nope", { headers: auth })).status).toBe(404);
  });
});
