import { env } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { BACKGROUND_CONTEXT } from "@earendil-works/chord/context";
import { fauxAssistantMessage, fauxToolCall } from "@earendil-works/pi-ai";
import { afterEach, describe, expect, it, vi } from "vitest";
import { botKey, type BotWake } from "../src/bot-identity.ts";
import { COMPANY_ID, RUN_ID, FakeCompanyOs, GRANT, release, scriptModels } from "./helpers.ts";

const agentId="33333333-3333-4333-8333-000000000001";
const taskId="44444444-4444-4444-8444-444444444444";
const approvalId="55555555-5555-4555-8555-555555555555";
const wake:BotWake={company_id:COMPANY_ID,company_agent_id:agentId,run_id:RUN_ID,task_id:taskId,prompt:"write safe/a then report completion",run_binding:GRANT};
function setup(profile:BotWake=wake) {
  const fake=new FakeCompanyOs(); fake.install(); const original=vi.mocked(globalThis.fetch).getMockImplementation()!;
  let decision="pending"; let effects=0;
  const writes:unknown[]=[];
  vi.mocked(globalThis.fetch).mockImplementation(async (...args) => {
    const request=new Request(args[0],args[1]); const url=new URL(request.url);
    if(url.pathname.endsWith("principal-session")) return Response.json({ok:true,company_id:COMPANY_ID,principal_kind:"company_agent",principal_id:profile.company_agent_id});
    if(url.pathname.endsWith("/identity")) return Response.json({verified:true,company_id:COMPANY_ID,company_agent_id:profile.company_agent_id,run_id:RUN_ID,task_id:taskId,provider:"faux",model:"faux-agent"});
    if(url.pathname.endsWith("/world/calls")) {
      const input=await request.json(); writes.push(input);
      if(decision==="ambiguous") { effects++; throw new Error("response lost after effect"); }
      if(decision!=="approved") return Response.json({code:decision==="rejected"?"world_call_approval_rejected":"world_call_approval_required",approval_request_id:approvalId},{status:403});
      effects++; decision="consumed";
      return Response.json({outcome:{ok:true,value:"effect done"},event_id:crypto.randomUUID()});
    }
    return original(...args);
  });
  return {fake,writes,decide:(value:string)=>{decision=value;},effects:()=>effects};
}
const owned:ReturnType<typeof env.PI_AGENT.get>[]=[];
function own(profile:BotWake) { const stub=env.PI_AGENT.get(env.PI_AGENT.idFromName(botKey(profile))); owned.push(stub); return stub; }
afterEach(async()=>{
  for(const stub of owned.splice(0)) await runInDurableObject(stub,async(instance,state)=>{
    await(await instance.runtime()).harness.waitForIdle(BACKGROUND_CONTEXT);
    await state.storage.deleteAlarm();
  });
  vi.restoreAllMocks();
});
describe("durable human approval continuation",()=>{
  it("keeps the same run waiting, then retries only the approved exact call before completing",async()=>{
    const host=setup(); const stub=own(wake);
    await scriptModels(stub,[fauxAssistantMessage(fauxToolCall("world_call",{name:"put!",args:["safe/a",3]}),{stopReason:"toolUse"}),fauxAssistantMessage("Waiting for human approval."),fauxAssistantMessage("Completed after the approved write.")]);
    expect(release(await stub.wake(wake))).toMatchObject({ok:true,value:{status:"waiting_for_approval",requestId:RUN_ID,approval_request_ids:[approvalId]}});
    expect(host.effects()).toBe(0);
    host.decide("approved");
    expect(release(await stub.wake(wake))).toMatchObject({ok:true,value:{status:"waiting_for_approval"}});
    expect(host.effects()).toBe(0);
    const resumed={...wake,approval_continuation:true};
    expect(release(await stub.wake(resumed))).toMatchObject({ok:true,value:{status:"answered",requestId:RUN_ID,answer:"Completed after the approved write."}});
    expect(host.effects()).toBe(1); expect(host.writes).toEqual([{name:"put!",args:["safe/a",3]},{name:"put!",args:["safe/a",3]}]);
    expect(release(await stub.wake(resumed))).toMatchObject({ok:true,value:{status:"answered"}}); expect(host.effects()).toBe(1);
    await runInDurableObject(stub,async instance=>{await(await instance.runtime()).harness.waitForIdle(BACKGROUND_CONTEXT);});
  });
  it("replays the approved receipt when the continuation repeats the exact call",async()=>{
    const profile={...wake,company_agent_id:"33333333-3333-4333-8333-000000000005"};
    const host=setup(profile); const stub=own(profile);
    const call=()=>fauxAssistantMessage(fauxToolCall("world_call",{name:"put!",args:["safe/a",3]}),{stopReason:"toolUse"});
    await scriptModels(stub,[call(),fauxAssistantMessage("Waiting for approval."),call(),fauxAssistantMessage("Completed using the approved receipt.")]);
    expect(release(await stub.wake(profile))).toMatchObject({ok:true,value:{status:"waiting_for_approval"}});
    host.decide("approved");
    expect(release(await stub.wake({...profile,approval_continuation:true}))).toMatchObject({ok:true,value:{status:"answered",answer:"Completed using the approved receipt."}});
    expect(host.effects()).toBe(1);
    expect(host.writes).toHaveLength(2);
  });
  it.each([false,true])("replays reordered nested arguments with legacy stored identity=%s",async legacy=>{
    const profile={...wake,company_agent_id:legacy?"33333333-3333-4333-8333-000000000007":"33333333-3333-4333-8333-000000000006"};
    const host=setup(profile); const stub=own(profile);
    const first={name:"put!",args:["safe/a",{outer:{z:3,a:1},list:[{b:2,a:1}]}]};
    const reordered={args:["safe/a",{list:[{a:1,b:2}],outer:{a:1,z:3}}],name:"put!"};
    const call=(input:Parameters<typeof fauxToolCall>[1])=>fauxAssistantMessage(fauxToolCall("world_call",input),{stopReason:"toolUse"});
    await scriptModels(stub,[call(first),fauxAssistantMessage("Waiting for approval."),call(reordered),fauxAssistantMessage("Completed using the approved receipt.")]);
    expect(release(await stub.wake(profile))).toMatchObject({ok:true,value:{status:"waiting_for_approval"}});
    if(legacy) await runInDurableObject(stub,async(_instance,state)=>{
      const row=state.storage.sql.exec<{id:string;context_json:string}>("SELECT id,context_json FROM pi_pending_calls WHERE run_id=?",RUN_ID).toArray()[0]!;
      const bytes=new TextEncoder().encode(row.context_json);
      const digest=Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",bytes)),b=>b.toString(16).padStart(2,"0")).join("");
      state.storage.sql.exec("UPDATE pi_pending_calls SET id=? WHERE id=?",`${RUN_ID}:${digest}`,row.id);
    });
    host.decide("approved");
    expect(release(await stub.wake({...profile,approval_continuation:true}))).toMatchObject({ok:true,value:{status:"answered"}});
    expect(host.effects()).toBe(1);
    expect(host.writes).toHaveLength(2);
  });
  it("reports a rejected approval as terminal refusal without taking the effect",async()=>{
    const profile={...wake,company_agent_id:"33333333-3333-4333-8333-000000000002"};
    const host=setup(profile); const stub=own(profile);
    await scriptModels(stub,[fauxAssistantMessage(fauxToolCall("world_call",{name:"put!",args:["safe/a",3]}),{stopReason:"toolUse"}),fauxAssistantMessage("Waiting for human approval.")]);
    await stub.wake(profile).then(release); host.decide("rejected");
    expect(release(await stub.wake({...profile,approval_continuation:true}))).toMatchObject({ok:true,value:{status:"unanswered",requestId:RUN_ID}});
    expect(host.effects()).toBe(0);
  });
  it("fails closed after an ambiguous approved effect and never repeats it",async()=>{
    const profile={...wake,company_agent_id:"33333333-3333-4333-8333-000000000003"};
    const host=setup(profile); const stub=own(profile);
    await scriptModels(stub,[fauxAssistantMessage(fauxToolCall("world_call",{name:"put!",args:["safe/a",3]}),{stopReason:"toolUse"}),fauxAssistantMessage("Waiting for human approval.")]);
    await stub.wake(profile).then(release); host.decide("ambiguous");
    const continuation={...profile,approval_continuation:true};
    const result=release(await stub.wake(continuation));
    expect(result).toMatchObject({ok:true,value:{status:"unanswered",requestId:RUN_ID,reason:expect.stringContaining("outcome is unknown")}});
    expect(host.effects()).toBe(1);
    expect(release(await stub.wake(continuation))).toMatchObject({ok:true,value:{status:"unanswered"}});
    expect(host.effects()).toBe(1);
  });
  it("joins the original pending generation before its same-run approved continuation",async()=>{
    const profile={...wake,company_agent_id:"33333333-3333-4333-8333-000000000004"};
    const host=setup(profile); const stub=own(profile);
    let finish!:()=>void; const held=new Promise<void>(resolve=>{finish=resolve;});
    await scriptModels(stub,[fauxAssistantMessage(fauxToolCall("world_call",{name:"put!",args:["safe/a",3]}),{stopReason:"toolUse"}),async()=>{await held;return fauxAssistantMessage(fauxToolCall("world_call",{name:"put!",args:["safe/a",3]}),{stopReason:"toolUse"});},fauxAssistantMessage("Finished the approved continuation.")]);
    expect(release(await stub.wake(profile))).toMatchObject({ok:true,value:{status:"waiting_for_approval"}});
    host.decide("approved"); const releaseTimer=setTimeout(finish,100);
    try {
      expect(release(await stub.wake({...profile,approval_continuation:true}))).toMatchObject({ok:true,value:{status:"answered",answer:"Finished the approved continuation."}});
      expect(host.effects()).toBe(1);
    } finally {clearTimeout(releaseTimer);finish();}
  });
});
