import { evictDurableObject, runDurableObjectAlarm, runInDurableObject } from "cloudflare:test";
import { fauxAssistantMessage, fauxToolCall, type TranscriptContext } from "@earendil-works/pi-ai";
import { describe, expect, it } from "vitest";
import type { PiAgent } from "../src/agent.ts";
import { agentStub, eventually, release, scriptModels, call } from "./helpers.ts";

function userTexts(context: TranscriptContext): string[] {
  return context.messages
    .filter((message) => message.role === "user")
    .map((message) => (typeof message.content === "string" ? message.content : message.content.map((part) => ("text" in part ? part.text : "")).join("")));
}

const LONG = `Decision for the record: ${"we keep the Montreal office and close Laval; ".repeat(14)}`;

describe("PiAgent turns", () => {
  it("starts every turn fresh from the OptChat view and logs the turn", async () => {
    const { name, stub } = agentStub();
    const contexts: TranscriptContext[] = [];
    await scriptModels(stub, [
      (context) => {
        contexts.push(context);
        return fauxAssistantMessage("Noted the code word.");
      },
      (context) => {
        contexts.push(context);
        return fauxAssistantMessage(fauxToolCall("zoom", { id: 0, n: 1 }), { stopReason: "toolUse" });
      },
      (context) => {
        contexts.push(context);
        return fauxAssistantMessage("The code word is heliotrope.");
      },
    ]);
    expect((await call(stub, "chat", name, { text: "remember: the code word is heliotrope" }))).toMatchObject({ status: "answered", answer: "Noted the code word." });
    const second = (await call(stub, "chat", name, { text: "what was the code word?" }));
    expect(second).toMatchObject({ status: "answered", answer: "The code word is heliotrope." });

    // Turn 2 sees the view (with turn 1 summarized) and its own message, not turn 1's raw transcript.
    const turn2 = userTexts(contexts[1]!);
    expect(turn2).toHaveLength(1);
    expect(turn2[0]).toContain("<chat>\n0+1|user: remember: the code word is heliotrope\n1+1|talk: Noted the code word.\n</chat>");
    expect(turn2[0]).toContain("what was the code word?");
    expect(contexts[1]!.messages.some((message) => message.role === "assistant")).toBe(false);
    // The zoom tool result reached the model verbatim.
    const toolResult = contexts[2]!.messages.find((message) => message.role === "toolResult");
    expect(JSON.stringify(toolResult)).toContain("0+0|user: remember: the code word is heliotrope");

    const log = (await call(stub, "log", name, 0, 50));
    expect(log.messages.map((message) => message.kind)).toEqual(["user", "talk", "user", "tool", "echo", "talk"]);
    expect(log.messages[3]!.text).toBe('zoom {"id":0,"n":1}');
  });

  it("summarizes long messages from the alarm, in the background", async () => {
    const { name, stub } = agentStub();
    await scriptModels(stub, [fauxAssistantMessage("ok")]);
    (await call(stub, "chat", name, { text: LONG }));
    // Nothing calls the compactor after the turn: the alarm the turn scheduled does it.
    const status = await eventually(
      async () => (await call(stub, "status", name)),
      (value) => value.memory.settled && value.alarm === null,
    );
    expect(status.memory.settled).toBe(true);
    const view = (await call(stub, "view", name)).view;
    expect(view).toContain("0+1|summary(user: Decision for the record");
    // The original stays whole in the log.
    expect((await call(stub, "zoom", name, 0, 1)).text).toBe(`0+0|user: ${LONG}`);
  });

  it("waits for the memory instead of answering on an unsummarized view, then answers from the alarm", async () => {
    const { name, stub } = agentStub();
    await scriptModels(stub, [fauxAssistantMessage("first"), fauxAssistantMessage("second")], () =>
      fauxAssistantMessage("", { stopReason: "error", errorMessage: "compactor provider down" }),
    );
    (await call(stub, "chat", name, { text: LONG }));
    const waiting = (await call(stub, "chat", name, { text: "and now?", requestId: "req-2" }));
    expect(waiting).toEqual({ status: "waiting_for_memory", requestId: "req-2" });
    let status = (await call(stub, "status", name));
    expect(status.inbox).toBe(1);
    expect(status.compactorFailures[0]).toMatchObject({ level: 0, idx: 0, error: expect.stringContaining("compactor provider down") });

    await runInDurableObject(stub, async (instance: PiAgent) => {
      const runtime = await instance.runtime();
      runtime.plane.fauxCompactor!.setResponses(Array.from({ length: 50 }, () => (context: TranscriptContext) => fauxAssistantMessage(`summary(${userTexts(context).at(-1)!.length})`)));
    });
    expect(await runDurableObjectAlarm(stub)).toBe(true);
    status = (await call(stub, "status", name));
    expect(status.inbox).toBe(0);
    expect(status.compactorFailures).toEqual([]);
    const log = (await call(stub, "log", name, 0, 50));
    expect(log.messages.map((message) => `${message.kind}:${message.text}`)).toContain("talk:second");
  });

  it("keeps its memory and transcript across eviction", async () => {
    const { name, stub } = agentStub();
    await scriptModels(stub, [fauxAssistantMessage("stored")]);
    (await call(stub, "chat", name, { text: "the deadline is March 3" }));
    await eventually(async () => (await call(stub, "status", name)), (value) => value.memory.settled && value.alarm === null);
    await evictDurableObject(stub);
    const contexts: TranscriptContext[] = [];
    await scriptModels(stub, [
      (context) => {
        contexts.push(context);
        return fauxAssistantMessage("March 3");
      },
    ]);
    expect((await call(stub, "chat", name, { text: "when is the deadline?" }))).toMatchObject({ answer: "March 3" });
    expect(userTexts(contexts[0]!)[0]).toContain("0+1|user: the deadline is March 3");
  });

  it("delivers a message sent mid-turn to the running turn", async () => {
    const { name, stub } = agentStub();
    // Plain flags polled with timers: a promise resolved in one I/O context
    // would resume the waiter in that context (Durable Object vs test).
    const gate = { entered: false, released: false };
    const poll = async (done: () => boolean) => {
      while (!done()) await new Promise((resolve) => setTimeout(resolve, 10));
    };
    const contexts: TranscriptContext[] = [];
    await scriptModels(stub, [
      async () => {
        gate.entered = true;
        await poll(() => gate.released);
        return fauxAssistantMessage(fauxToolCall("date", { id: 0 }), { stopReason: "toolUse" });
      },
      (context) => {
        contexts.push(context);
        return fauxAssistantMessage("done, including the extra request");
      },
    ]);
    const first = call(stub, "chat", name, { text: "start the report" });
    await poll(() => gate.entered);
    expect((await call(stub, "chat", name, { text: "also include March", requestId: "steer-1" }))).toEqual({ status: "steered", requestId: "steer-1" });
    gate.released = true;
    expect(await first).toMatchObject({ status: "answered", answer: "done, including the extra request" });
    expect(userTexts(contexts[0]!).some((text) => text.includes("also include March"))).toBe(true);
  });

  it("rejects input for another agent name and empty input", async () => {
    const { name, stub } = agentStub();
    await scriptModels(stub, [fauxAssistantMessage("ok")]);
    (await call(stub, "chat", name, { text: "hello" }));
    expect(release(await stub.chat("someone-else", { text: "hi" }))).toMatchObject({ ok: false, status: 409 });
    expect(release(await stub.chat(name, { text: "   " }))).toMatchObject({ ok: false, status: 400 });
  });
});
