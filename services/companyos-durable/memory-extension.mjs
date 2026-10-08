// Pi Durable glue for the summary-tree memory.
//
// Pi Durable stays the execution record: entries, checkpoints, resume. The
// memory log is a projection of the root conversation's entries, advanced by a
// cursor in the same transaction as the messages it appends, so a crash at any
// point is caught up on the next projection.
//
// Each run sees a fresh context: the `beforeRequest` hook replaces everything
// before the run's first user message with that message prefixed by the view.
// The view is frozen per run (by its node list), so every request and every
// resume of one run sends the same bytes. Pi Durable's own compaction must be
// off: the view replaces it.

import { createHash } from "node:crypto";
import { Type } from "@earendil-works/pi-ai";
import { defineExtension, defineTool, GenerationTask, hook, LiveDoc, section } from "@earendil-works/pi-durable";
import { capText } from "./memory-core.mjs";
import { DATE_DESCRIPTION, MASTER, VIEW_DOC, ZOOM_DESCRIPTION } from "./prompts.mjs";

export const MEMORY_SETTINGS = Object.freeze({ compaction: { enabled: false } });

const textOf = (content) => typeof content === "string" ? content
  : content.map(block => block.type === "text" ? block.text : `[${block.type}]`).join("");

/** What a memory remembers of a conversation entry, to tell later whether it is still the same entry. */
export const entryRef = (entry) => ({
  entry: entry.id,
  digest: createHash("sha256").update(JSON.stringify([entry.id, entry.kind, entry.data ?? null, entry.model ?? null])).digest("hex"),
});

/**
 * The log messages one transcript entry contributes. Reasoning is never logged.
 * Every message is capped (head and tail, with a note of what was cut), not only
 * tool results: one oversized user paste or `write` call must not become a message
 * the compressor cannot ingest.
 */
export function entryMessages(entry, cap) {
  const message = entry.model?.[0];
  if (!message) return [];
  const date = new Date(message.timestamp ?? Date.now());
  const item = (kind, text) => ({ kind, text, date, entry: entry.id });
  if (entry.kind === "pi.user") {
    const text = textOf(message.content);
    return text.trim() ? [item("user", capText(text, cap))] : [];
  }
  if (entry.kind === "pi.assistant") {
    const items = [];
    let talk = "";
    for (const block of message.content) {
      if (block.type === "text") talk += block.text;
      else if (block.type === "toolCall") {
        if (talk.trim()) items.push(item("talk", capText(talk, cap)));
        talk = "";
        items.push(item("tool", capText(`${block.name} ${JSON.stringify(block.arguments)}`, cap)));
      }
    }
    if (talk.trim()) items.push(item("talk", capText(talk, cap)));
    return items;
  }
  if (entry.kind === "pi.tool-result") {
    const text = capText(textOf(message.content), cap);
    return [item("echo", message.isError ? `error: ${text}` : text)];
  }
  return [];
}

export function createMemoryLink({ memory, harness, conversation, beforeView, resolveChild, onError = error => console.error(`companyos memory: ${error.message}`) }) {
  let line = Promise.resolve();

  /** Project entries after the cursor, up to `upTo` (inclusive) when given. Serialized. */
  function catchUp(context, upTo) {
    const run = line.then(async () => {
      const from = memory.projected + 1;
      if (upTo !== undefined && upTo < from) return;
      const query = { minEntryId: from, ...(upTo === undefined ? {} : { maxEntryId: upTo }) };
      const entries = [];
      let cursor;
      do {
        const page = await conversation.entries(query, 200, cursor, context);
        entries.push(...page.items);
        cursor = page.next;
      } while (cursor);
      if (!entries.length) return;
      entries.sort((a, b) => a.id - b.id);
      const items = entries.flatMap(entry => entryMessages(entry, memory.limits.cap));
      // The cursor carries refs to the entries it stands for, so a memory file
      // that outlives its conversation is detected on the next open.
      memory.append(items, entries.at(-1).id, {
        anchor: entryRef(entries.at(-1)), ...(memory.projected === 0 ? { origin: entryRef(entries[0]) } : {}),
      });
    });
    line = run.catch(() => {});
    return run;
  }

  /**
   * Best-effort catch-up for after an answer exists: a failure is reported and
   * resolves `false`, because the next run's pre-run projection retries it and
   * the answer must not be lost to a memory error.
   */
  async function project(context, upTo) {
    try { await catchUp(context, upTo); return true; }
    catch (error) { onError(error); return false; }
  }

  async function runStart(api, context) {
    const live = await api.snapshot(LiveDoc, api.conversationId, context);
    const input = live?.run?.inputs?.[0];
    if (input === undefined) throw new Error("companyos memory: a model request outside a run");
    const record = await (await harness.submission(input, context))?.status(context);
    if (record?.entry === undefined) throw new Error(`companyos memory: run input ${input} has no transcript entry`);
    const page = await conversation.entries({ minEntryId: record.entry, maxEntryId: record.entry }, 1, undefined, context);
    const message = page.items[0]?.model?.[0];
    if (message?.role !== "user") throw new Error(`companyos memory: run entry ${record.entry} is not user input`);
    return { entry: record.entry, message };
  }

  async function beforeRequest(request, api, context) {
    try {
      if (api.conversationId !== conversation.id) {
        if (!resolveChild) return undefined;
        const child = await resolveChild(api.conversationId, context);
        return await child.beforeRequest(request, api, context);
      }
      return await freshContext(request, api, context);
    } catch (error) {
      if (api.signal.aborted) throw error;
      // Pi Durable reports a throwing hook and sends the unmodified request: the
      // whole raw transcript. Abort the run instead; once the invocation's signal
      // is aborted, the rethrown error ends the generation before any request.
      onError(error);
      const aborted = new Promise(resolve => api.signal.addEventListener("abort", resolve, { once: true }));
      // abortTask joins this invocation, so its own wait ends cancelled once the abort lands.
      const marking = harness.abortTask(api.taskId, context)
        .then(() => {}, failure => { if (!api.signal.aborted) onError(failure); });
      await Promise.race([aborted, marking]);
      if (api.signal.aborted) throw error;
      return { messages: [] }; // the abort did not land: an empty request fails at the provider, never the raw one
    }
  }

  async function freshContext(request, api, context) {
    const start = await runStart(api, context);
    let parts = memory.turn(start.entry);
    if (!parts) {
      // The view covers everything before the new message, and only summaries.
      if (beforeView) { try { await beforeView(); } catch (error) { onError(error); } }
      await catchUp(context, start.entry - 1);
      await memory.settle(api.signal);
      parts = memory.freezeTurn(start.entry);
    }
    // Entries after the run's start belong to this run: follow-ups are placed only after it answers.
    await catchUp(context);

    const key = JSON.stringify(start.message);
    let at = -1;
    for (let k = request.messages.length - 1; k >= 0 && at < 0; k--) {
      if (request.messages[k].role === "user" && JSON.stringify(request.messages[k]) === key) at = k;
    }
    if (at < 0) throw new Error(`companyos memory: the request does not contain run input ${start.entry}`);
    const content = typeof start.message.content === "string"
      ? [{ type: "text", text: start.message.content }] : start.message.content;
    const first = { ...request.messages[at], content: [{ type: "text", text: memory.render(parts) }, ...content] };
    // System messages are positional prompt and tool patches; all of them are kept, in order.
    const systems = request.messages.slice(0, at).filter(message => message.role === "system");
    return { messages: [...systems, first, ...request.messages.slice(at + 1)] };
  }

  const zoom = defineTool({
    name: "zoom",
    description: ZOOM_DESCRIPTION,
    parameters: Type.Object({ id: Type.Integer({ minimum: 0 }), n: Type.Integer({ minimum: 1 }) }),
    replay: "safe",
    execute: async ({ id, n }, api, context) => {
      const target = api.conversationId === conversation.id ? memory
        : (await resolveChild?.(api.conversationId, context))?.memory;
      if (!target) throw new Error("No memory for this conversation.");
      return { content: [{ type: "text", text: target.zoom(id, n) }] };
    },
  });
  const date = defineTool({
    name: "date",
    description: DATE_DESCRIPTION,
    parameters: Type.Object({ id: Type.Integer({ minimum: 0 }) }),
    replay: "safe",
    execute: async ({ id }, api, context) => {
      const target = api.conversationId === conversation.id ? memory
        : (await resolveChild?.(api.conversationId, context))?.memory;
      if (!target) throw new Error("No memory for this conversation.");
      return { content: [{ type: "text", text: target.date(id) }] };
    },
  });

  const extension = defineExtension({
    name: "companyos-memory",
    tools: [zoom, date],
    sections: [section("memory", () => `${MASTER}\n\n${VIEW_DOC}`, { tag: false })],
    hooks: [hook(GenerationTask, { beforeRequest })],
  });

  return { extension, catchUp, project, beforeRequest, memory };
}
