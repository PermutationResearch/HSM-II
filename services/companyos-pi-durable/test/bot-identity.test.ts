import { env, exports } from "cloudflare:workers";
import { evictDurableObject, runInDurableObject } from "cloudflare:test";
import { BACKGROUND_CONTEXT } from "@earendil-works/chord/context";
import { fauxAssistantMessage } from "@earendil-works/pi-ai";
import { afterEach, describe, expect, it, vi } from "vitest";
import { agentToken, botKey, parseWake, type BotWake } from "../src/bot-identity.ts";
import type { PiAgent } from "../src/agent.ts";
import { COMPANY_ID, GRANT, release, scriptModels, eventually } from "./helpers.ts";

const task = "44444444-4444-4444-8444-444444444444";
function wake(n: number): BotWake { return { company_id: COMPANY_ID, company_agent_id: `33333333-3333-4333-8333-${String(n).padStart(12,"0")}`, run_id: crypto.randomUUID(), task_id: task, prompt: "remember heliotrope", run_binding: { ...GRANT, run_id: "" } }; }
function input(n: number): BotWake { const w = wake(n); w.run_binding = { ...GRANT, run_id: w.run_id }; return w; }
function stub(w: BotWake) { return env.PI_AGENT.get(env.PI_AGENT.idFromName(botKey(w))); }
function authority(w: BotWake, options: { revoked?: boolean; otherAgent?: boolean; otherTask?: boolean; otherModel?: boolean; payload?: string; executionDenied?: boolean; historicalModel?: boolean } = {}) {
  return vi.spyOn(globalThis, "fetch").mockImplementation(async (url, init) => {
    const req = new Request(url, init);
    expect(req.headers.get("x-hsm-principal-token")).toBe(agentToken(env, w));
    if (options.revoked) return Response.json({ error: "revoked" }, {status:403});
    if (req.url.endsWith("principal-session")) return Response.json({ ok:true, company_id: w.company_id, principal_kind:"company_agent", principal_id: options.otherAgent ? crypto.randomUUID() : w.company_agent_id });
    if (options.executionDenied && new URL(req.url).searchParams.get("purpose") !== "result") return Response.json({error:"execution cancelled or suspended"},{status:403});
    expect(req.headers.get("x-hsm-run-capability-grant")).toBe(options.payload ?? GRANT.payload);
    return Response.json({verified:true, provider:"faux", model:options.otherModel || options.historicalModel ? "another-model" : "faux-agent", company_id:w.company_id, company_agent_id:w.company_agent_id, run_id: /agent-runs\/([^/]+)/.exec(req.url)![1], task_id: options.otherTask ? crypto.randomUUID() : w.task_id});
  });
}
afterEach(() => vi.restoreAllMocks());
describe("company bot execution", () => {
  it("uses company and agent UUIDs rather than names or run IDs for durable memory", async () => {
    const w = input(1); authority(w);
    const agent = stub(w); await scriptModels(agent, [fauxAssistantMessage("remembered"), fauxAssistantMessage("heliotrope")]);
    expect(release(await agent.wake(w))).toMatchObject({ok:true,value:{status:"answered",requestId:w.run_id,answer:"remembered"}});
    await evictDurableObject(agent);
    expect(release(await agent.runStatus(w, w.run_id))).toMatchObject({ok:true,value:{answer:"remembered"}});
    const renamed = { ...w, run_id:crypto.randomUUID(), prompt:"what did you remember?", display_name:"renamed" }; renamed.run_binding = {...GRANT,run_id:renamed.run_id};
    expect(botKey(renamed)).toBe(botKey(w));
    await scriptModels(agent, [fauxAssistantMessage("heliotrope")]);
    expect(release(await agent.wake(renamed))).toMatchObject({ok:true,value:{answer:"heliotrope"}});
    await runInDurableObject(agent, async (instance:PiAgent) => { expect(instance.memory.message(0)?.text).toContain("heliotrope"); });
  });
  it("does not offer self-update to a bot, whose approved version no route could activate", async () => {
    const w = input(9); authority(w);
    const agent = stub(w);
    await scriptModels(agent, [fauxAssistantMessage("done")]);
    expect(release(await agent.wake(w))).toMatchObject({ok:true,value:{status:"answered"}});
    const tools = await runInDurableObject(agent, async (instance: PiAgent) =>
      (await instance.runtime(false)).registry.snapshot().tools().map(({ tool }) => tool.name));
    expect(tools).toEqual(expect.arrayContaining(["zoom", "date"]));
    expect(tools.filter((tool) => tool.startsWith("self_update_"))).toEqual([]);
  });
  it("refuses a principal for another bot before executing the model", async () => {
    const w = input(2); authority(w,{otherAgent:true}); const agent = stub(w); const model = vi.fn(() => fauxAssistantMessage("bad")); await scriptModels(agent,[model]);
    expect(release(await agent.wake(w))).toMatchObject({ok:false,status:403}); expect(model).not.toHaveBeenCalled();
  });
  it("refuses a grant for another task before executing the model", async () => {
    const w = input(3); authority(w,{otherTask:true}); const agent = stub(w); const model = vi.fn(() => fauxAssistantMessage("bad")); await scriptModels(agent,[model]);
    expect(release(await agent.wake(w))).toMatchObject({ok:false,status:403}); expect(model).not.toHaveBeenCalled();
  });
  it("rechecks token revocation even for an idempotent completed wake", async () => {
    const w = input(4); authority(w); const agent=stub(w); await scriptModels(agent,[fauxAssistantMessage("done")]); expect(release(await agent.wake(w))).toMatchObject({ok:true});
    vi.restoreAllMocks(); authority(w,{revoked:true}); expect(release(await agent.wake(w))).toMatchObject({ok:false,status:403});
  });
  it("deduplicates retries and rejects changed input without another model turn", async () => {
    const w=input(5); authority(w); const agent=stub(w); const model=vi.fn(() => fauxAssistantMessage("done")); await scriptModels(agent,[model]);
    expect(release(await agent.wake(w))).toMatchObject({ok:true}); expect(release(await agent.wake(w))).toMatchObject({ok:true,value:{answer:"done"}});
    expect(release(await agent.wake({...w,prompt:"different"}))).toMatchObject({ok:false,status:409}); expect(model).toHaveBeenCalledTimes(1);
  });
  it("pins agent identity independently of the company", async () => {
    const w=input(6); authority(w); const agent=stub(w); await scriptModels(agent,[fauxAssistantMessage("done")]); expect(release(await agent.wake(w))).toMatchObject({ok:true});
    expect(release(await agent.wake({...w,company_agent_id:input(7).company_agent_id}))).toMatchObject({ok:false,status:409});
  });
  it("keeps an active grant fixed while another run arrives", async () => {
    const w=input(8); authority(w); const agent=stub(w);
    let finish!: () => void;
    const held = new Promise<void>((resolve) => { finish=resolve; });
    await scriptModels(agent,[async () => { await held; return fauxAssistantMessage("finished first"); }]);
    const pending = release(await agent.wake(w));
    expect(pending).toMatchObject({ok:true,value:{status:"running"}});
    const next={...w,run_id:crypto.randomUUID()}; next.run_binding={...GRANT,run_id:next.run_id};
    try {
      expect(release(await agent.wake(next))).toMatchObject({ok:false,status:409});
      await runInDurableObject(agent, async (instance:PiAgent) => { expect(instance.companyOs.describe().run_id).toBe(w.run_id); });
    } finally {
      finish();
      await runInDurableObject(agent, async (instance:PiAgent) => { await (await instance.runtime()).harness.waitForIdle(BACKGROUND_CONTEXT); });
    }
    expect(await eventually(async () => release(await agent.runStatus(w,w.run_id)), value => value.ok && value.value.status === "answered")).toMatchObject({ok:true,value:{answer:"finished first"}});
  });
  it("refuses an admitted model that differs from this Worker", async () => {
    const w=input(7); authority(w,{otherModel:true}); const agent=stub(w); const model=vi.fn(() => fauxAssistantMessage("wrong model")); await scriptModels(agent,[model]);
    expect(release(await agent.wake(w))).toMatchObject({ok:false,status:403}); expect(model).not.toHaveBeenCalled();
  });
  it("routes authenticated wakes and status through the stable bot address without exposing credentials", async () => {
    const w=input(7); authority(w); const agent=stub(w);
    await scriptModels(agent,[(context) => {
      const text=JSON.stringify(context);
      expect(text).not.toContain(GRANT.payload);
      expect(text).not.toContain(agentToken(env,w));
      return fauxAssistantMessage("HTTP bot answer");
    }]);
    const worker=(exports as unknown as {default:Fetcher}).default;
    const headers={authorization:"Bearer test-operator-token-0123456789abcdef", "content-type":"application/json"};
    const response=await worker.fetch(new Request("https://pi.test/wake",{method:"POST",headers,body:JSON.stringify({...w,schema:"hsm.company_os.external_adapter.wake.v1",instructions_bundle:{run_binding:w.run_binding}})}));
    expect(response.status).toBe(200); expect(await response.json()).toMatchObject({status:"answered",requestId:w.run_id,answer:"HTTP bot answer"});
    const status=await worker.fetch(new Request(`https://pi.test/bots/${w.company_id}/${w.company_agent_id}/run-status/${w.run_id}`,{headers}));
    expect(status.status).toBe(200); const statusText=await status.text(); expect(JSON.parse(statusText)).toMatchObject({answer:"HTTP bot answer"}); expect(statusText).not.toContain(GRANT.payload); expect(statusText).not.toContain(agentToken(env,w));
  });
  it("returns a completed run while a later run keeps its own active grant", async () => {
    const first=input(8); authority(first); const agent=stub(first);
    await scriptModels(agent,[fauxAssistantMessage("first completed")]);
    expect(release(await agent.wake(first))).toMatchObject({ok:true,value:{status:"answered"}});
    const second={...first,run_id:crypto.randomUUID(),prompt:"second task"}; second.run_binding={...GRANT,run_id:second.run_id};
    let finish!: () => void;
    const held=new Promise<void>((resolve) => { finish=resolve; });
    await scriptModels(agent,[async () => { await held; return fauxAssistantMessage("second completed"); }]);
    expect(release(await agent.wake(second))).toMatchObject({ok:true,value:{status:"running"}});
    try {
      expect(release(await agent.runStatus(first,first.run_id))).toMatchObject({ok:true,value:{requestId:first.run_id,answer:"first completed"}});
      expect(release(await agent.wake(first))).toMatchObject({ok:true,value:{answer:"first completed"}});
      await runInDurableObject(agent, async (instance:PiAgent) => { expect(instance.companyOs.describe().run_id).toBe(second.run_id); });
    } finally {
      finish();
      await runInDurableObject(agent, async (instance:PiAgent) => { await (await instance.runtime()).harness.waitForIdle(BACKGROUND_CONTEXT); });
    }
  });
  it("renews an active run without duplicating its model submission", async () => {
    const w=input(6); authority(w); const agent=stub(w);
    let finish!: () => void; const held=new Promise<void>((resolve) => { finish=resolve; });
    const model=vi.fn(async () => { await held; return fauxAssistantMessage("renewed run finished"); });
    await scriptModels(agent,[model]);
    expect(release(await agent.wake(w))).toMatchObject({ok:true,value:{status:"running"}});
    const renewed={...w,run_binding:{...w.run_binding,payload:"renewed-private-grant"}};
    vi.restoreAllMocks(); authority(renewed,{payload:renewed.run_binding.payload});
    try {
      expect(release(await agent.wake(renewed))).toMatchObject({ok:true,value:{status:"running"}});
      expect(release(await agent.runStatus(renewed,w.run_id))).toMatchObject({ok:true,value:{status:"running"}});
    } finally {
      finish();
      await runInDurableObject(agent, async (instance:PiAgent) => { await (await instance.runtime()).harness.waitForIdle(BACKGROUND_CONTEXT); });
    }
    expect(model).toHaveBeenCalledTimes(1);
    expect(release(await agent.runStatus(renewed,w.run_id))).toMatchObject({ok:true,value:{answer:"renewed run finished"}});
  });
  it("reads an existing result after execution is cancelled without admitting another turn", async () => {
    const w=input(4); authority(w); const agent=stub(w); const model=vi.fn(() => fauxAssistantMessage("completed before cancellation")); await scriptModels(agent,[model]);
    expect(release(await agent.wake(w))).toMatchObject({ok:true,value:{status:"answered"}});
    await evictDurableObject(agent);
    vi.restoreAllMocks(); authority(w,{executionDenied:true,historicalModel:true});
    expect(release(await agent.runStatus(w,w.run_id))).toMatchObject({ok:true,value:{answer:"completed before cancellation"}});
    expect(release(await agent.wake(w))).toMatchObject({ok:false,status:403});
    expect(model).toHaveBeenCalledTimes(1);
  });
  it("requires a per-agent credential without falling back to the legacy shared token", () => {
    expect(() => agentToken({ ...env, COMPANY_OS_AGENT_TOKENS:"{}" },input(7))).toThrow("not configured");
    expect(() => parseWake({schema:"hsm.company_os.external_adapter.wake.v1",...input(7),instructions_bundle:{run_binding:{...GRANT,company_id:crypto.randomUUID()}}})).toThrow("differ");
  });
});
