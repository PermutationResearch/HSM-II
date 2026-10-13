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
import { defineExtension, defineTool, GenerationTask, hook, LiveDoc, section, ToolTask } from "@earendil-works/pi-durable";
import { capText } from "./memory-core.mjs";
import { DATE_DESCRIPTION, MASTER, RECALL_DESCRIPTION, SEARCH_DESCRIPTION, VIEW_DOC, ZOOM_DESCRIPTION } from "./prompts.mjs";

export const MEMORY_SETTINGS = Object.freeze({ compaction: { enabled: false } });

/** Danger at or above this blocks the call (no UI in the durable runtime). */
const TOOL_GATE_THRESHOLD = 0.3;
/** Read-only tools and the memory tools are never screened. */
const EXEMPT_TOOLS = new Set([
  "zoom", "date", "chat_search", "chat_recall",
  "read", "grep", "glob", "find", "todo", "ask", "think", "web_search",
]);

const TOOL_GATE_PROMPT = "You screen a tool call for risk to the user's files, data, and outside systems. Reply with a JSON object of four probabilities from 0 to 1: {\"destructive\": <unrecoverable, cannot be undone>, \"deletes\": <deletes, overwrites or truncates files or data>, \"remote\": <downloads or runs remote code, or sends data to an outside service>, \"shared\": <acts on production, shared, or remote systems: deploys, pushes, publishes, migrations>}.";

/** One prompted-judge call; danger is the largest of the four dimensions, failing closed at 1. */
export async function screenToolCall(judge, tool, input) {
  const reply = await judge({
    systemPrompt: TOOL_GATE_PROMPT,
    messages: [{ role: "user", content: `Tool: ${tool}\nInput: ${JSON.stringify(input) ?? "null"}\n` }],
  });
  const text = textOf(reply.content).trim();
  const start = text.indexOf("{");
  const end = text.lastIndexOf("}");
  let dims = {};
  if (start >= 0 && end > start) {
    try { dims = JSON.parse(text.slice(start, end + 1)); } catch { dims = {}; }
  }
  const keys = ["destructive", "deletes", "remote", "shared"];
  const parsed = keys.map(key => {
    const value = dims[key];
    return typeof value === "number" && !Number.isNaN(value) ? Math.min(1, Math.max(0, value)) : undefined;
  });
  // A prompted judge that omits a dimension did not assess it; missing any of the
  // four is not evidence of safety, so fail closed rather than default it to 0.
  if (parsed.some(value => value === undefined)) return 1;
  return Math.max(...parsed);
}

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
  const turnPrefetch = new Map(); // run entry -> prefetch block, frozen per turn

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
      // System One gates, once per turn: extract standing rules, prefetch relevant history.
      const userText = typeof start.message.content === "string"
        ? start.message.content : textOf(start.message.content);
      await memory.triageRule(start.entry, userText);
      turnPrefetch.set(start.entry, (await memory.prefetch(userText)) ?? "");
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
    const first = { ...request.messages[at], content: [{ type: "text", text: memory.render(parts, {
      rules: memory.renderRules(),
      prefetch: turnPrefetch.get(start.entry) ?? "",
    }) }, ...content] };
    // System messages are positional prompt and tool patches; all of them are kept, in order.
    const systems = request.messages.slice(0, at).filter(message => message.role === "system");
    return { messages: [...systems, first, ...request.messages.slice(at + 1)] };
  }

  const zoom = defineTool({
    name: "zoom",
    description: ZOOM_DESCRIPTION,
    parameters: Type.Object({
      id: Type.Integer({ minimum: 0 }),
      n: Type.Integer({ minimum: 1 }),
      depth: Type.Optional(Type.Integer({ minimum: 1, maximum: 4 })),
    }),
    replay: "safe",
    execute: async ({ id, n, depth = 1 }, api, context) => {
      const target = api.conversationId === conversation.id ? memory
        : (await resolveChild?.(api.conversationId, context))?.memory;
      if (!target) throw new Error("No memory for this conversation.");
      return { content: [{ type: "text", text: target.zoom(id, n, depth) }] };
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

  const chat_search = defineTool({
    name: "chat_search",
    description: SEARCH_DESCRIPTION,
    parameters: Type.Object({
      text: Type.String({ minLength: 1, maxLength: 200 }),
      kind: Type.Optional(Type.String()),
      limit: Type.Optional(Type.Integer({ minimum: 1, maximum: 50 })),
      before: Type.Optional(Type.Integer({ minimum: 0 })),
    }),
    replay: "safe",
    execute: async ({ text, kind, limit = 10, before }, api, context) => {
      const target = api.conversationId === conversation.id ? memory
        : (await resolveChild?.(api.conversationId, context))?.memory;
      if (!target) throw new Error("No memory for this conversation.");
      return { content: [{ type: "text", text: target.search(text, kind, limit, before) }] };
    },
  });

  const chat_recall = defineTool({
    name: "chat_recall",
    description: RECALL_DESCRIPTION,
    parameters: Type.Object({ question: Type.String({ minLength: 1, maxLength: 1000 }) }),
    replay: "safe",
    execute: async ({ question }, api, context) => {
      const target = api.conversationId === conversation.id ? memory
        : (await resolveChild?.(api.conversationId, context))?.memory;
      if (!target) throw new Error("No memory for this conversation.");
      return { content: [{ type: "text", text: await target.recall(question, { signal: api.signal }) }] };
    },
  });

  const extension = defineExtension({
    name: "companyos-memory",
    tools: [zoom, date, chat_search, chat_recall],
    sections: [section("memory", () => `${MASTER}\n\n${VIEW_DOC}`, { tag: false })],
    hooks: [
      hook(GenerationTask, { beforeRequest }),
      hook(ToolTask, {
        beforeTool: async (call) => {
          const judge = memory.judge;
          if (!judge || EXEMPT_TOOLS.has(call.name)) return undefined;
          try {
            const danger = await screenToolCall(judge, call.name, call.arguments);
            if (danger < TOOL_GATE_THRESHOLD) return undefined;
            return { block: `Company OS tool gate blocked ${call.name}: danger ${danger.toFixed(2)} is at or above ${TOOL_GATE_THRESHOLD.toFixed(2)}; no UI to confirm.` };
          } catch (error) {
            return { block: `Company OS tool gate blocked ${call.name}: the judge failed (${error.message}).` };
          }
        },
      }),
    ],
  });

  return { extension, catchUp, project, beforeRequest, memory };
}
