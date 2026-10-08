import { Type } from "@earendil-works/pi-ai";
import { AssistantEntry, configure, defineDoc, defineExtension, defineTask, defineTool } from "@earendil-works/pi-durable";

export const SubagentsDoc = defineDoc({
  kind: "companyos.subagents", version: 1, scope: "conversation", history: "latest", fork: "initial",
  initial: () => ({ agents: {}, requests: {} }),
});
const textOf = message => (message?.content ?? []).filter(part => part.type === "text").map(part => part.text).join("");
const reply = value => ({ content: [{ type: "text", text: JSON.stringify(value) }], details: value });
const terminal = result => ({ status: "terminal", outcome: { status: "completed", result } });
const Anchor = defineTask({
  name: "companyos.subagent-anchor", version: 1, initial: () => ({ phase: "done" }),
  phases: { done: (_task, runtime, ctx) => runtime.commit(() => terminal(null), ctx) },
  abort: (_task, runtime, ctx) => runtime.commit(() => ({ status: "terminal", outcome: { status: "aborted" } }), ctx),
});

/** Durable child conversations; all ownership and replay decisions live in the parent document. */
export function createSubagentExtension({ harness, maxConcurrent = 4, removeExtensions = [], notify = true, catalog = new Map(), worktrees, allowNested = false, maxDepth = 2 } = {}) {
  if (!harness) throw new Error("Subagents require a harness");
  if (!Number.isInteger(maxConcurrent) || maxConcurrent < 1) throw new Error("maxConcurrent must be a positive integer");
  const extensionName = "companyos-subagents";
  // Serialize steering admission with the final result snapshot. Durable submissions
  // carry the work across restarts; this lock only closes the live admission race.
  let scheduler;
  const locks = new Map();
  async function exclusive(id, operation) {
    const preceding = locks.get(id) ?? Promise.resolve();
    let release;
    const held = new Promise(resolve => { release = resolve; });
    const tail = preceding.then(() => held);
    locks.set(id, tail);
    await preceding;
    try { return await operation(); }
    finally { release(); if (locks.get(id) === tail) locks.delete(id); }
  }
  const Worker = defineTask({
    name: "companyos.subagent-worker", version: 1, initial: () => ({ phase: "deliver" }),
    phases: {
      deliver: async (task, runtime, ctx) => {
        const child = await runtime.conversation(task.input.conversationId, ctx);
        const submission = await child.submit({ type: "input", content: task.input.prompt,
          requestId: `subagent:${task.id}` }, ctx);
        const settled = await submission.wait(ctx);
        await exclusive(task.input.id, async () => {
          await child.waitForIdle(ctx);
          await stopDescendants(child.id, ctx);
          const context = await runtime.context(child.id, ctx);
          const finalAnswer = context.entries.findLast(entry => entry.kind === "pi.assistant" && entry.model?.[0]?.stopReason !== "toolUse");
          await runtime.commit(async tx => {
            const state = await tx.doc(SubagentsDoc, task.input.rootId ?? runtime.conversationId);
            const agent = state.agents[task.input.id];
            if (settled.status === "done" && settled.type === "input") {
              agent.status = "completed";
              agent.text = textOf(finalAnswer?.model?.[0] ?? (await tx.entry(AssistantEntry, settled.answer))?.model?.[0]);
              agent.answerId = finalAnswer?.id ?? settled.answer;
            } else { agent.status = settled.reason === "aborted" ? "stopped" : "failed"; agent.error = settled.reason ?? "unanswered"; }
            return { status: "running", checkpoint: { phase: "report" } };
          }, ctx);
        });
      },
      report: async (task, runtime, ctx) => {
        const state = await runtime.snapshot(SubagentsDoc, task.input.rootId ?? runtime.conversationId, ctx);
        const agent = state.agents[task.input.id];
        if (task.input.notify && agent.status !== "stopped") {
          const parent = await runtime.conversation(task.input.parentId ?? runtime.conversationId, ctx);
          await parent.submit({ type: "input", content: `[subagent ${agent.id} ${agent.status}] ${agent.text ?? agent.error}`,
            requestId: `subagent-report:${task.id}`, whenBusy: "followUp" }, ctx);
        }
        await runtime.commit(() => terminal(agent), ctx);
      },
    },
    abort: (task, runtime, ctx) => runtime.commit(async tx => {
      const state = await tx.doc(SubagentsDoc, task.input.rootId ?? runtime.conversationId);
      const agent = state.agents[task.input.id];
      if (agent.status === "running") agent.status = "stopped";
      return { status: "terminal", outcome: { status: "aborted" } };
    }, ctx),
  });
  const delegationTools = ["Agent", "get_subagent_result", "steer_subagent", "stop_subagent", "list_subagents", "list_subagent_types"];
  async function fleet(parentId, ctx) {
    const root = await harness.root(ctx);
    if (parentId !== root.id) throw new Error("Fleet requires root conversation");
    return Object.values((await harness.snapshot(SubagentsDoc, root.id, ctx))?.agents ?? {});
  }
  async function parentFor(parentId, ctx) {
    const root = await harness.root(ctx);
    if (parentId === root.id) return root;
    const owner = (await fleet(root.id, ctx)).find(agent => agent.id === parentId);
    if (!owner || owner.status !== "running" || !(allowNested || owner.allowedSubagents?.length)) throw new Error("Subagents can only be managed by the root conversation or an authorized running child");
    return harness.conversation(parentId, ctx);
  }
  async function list(parentId, ctx) {
    await parentFor(parentId, ctx);
    const root = await harness.root(ctx);
    const state = await harness.snapshot(SubagentsDoc, root.id, ctx);
    return Object.values(state?.agents ?? {}).filter(agent => (agent.parentId ?? root.id) === parentId);
  }
  async function find(parentId, id, ctx) {
    const agents = await list(parentId, ctx);
    const agent = agents.find(item => item.id === id || item.name === id);
    if (!agent) throw new Error(`Unknown subagent: ${id}`);
    return agent;
  }
  async function result(parentId, id, ctx, { wait = false } = {}) {
    const agent = await find(parentId, id, ctx);
    if (wait) await harness.waitForTask(agent.taskId, ctx);
    return find(parentId, id, ctx);
  }
  async function spawn(parentId, args, ctx) {
    if (args.schedule !== undefined) { await parentFor(parentId, ctx); if (!scheduler) throw new Error("Scheduling is not configured"); return scheduler(parentId, args, ctx); }
    const allowed = new Set(["prompt", "name", "description", "model", "tools", "run_in_background", "requestId", "notify", "resume", "subagent_type", "isolation"]);
    for (const key of Object.keys(args)) if (!allowed.has(key)) throw new Error(`Unsupported Agent option: ${key}`);
    if (typeof args.prompt !== "string" || !args.prompt.trim()) throw new Error("Agent requires a nonempty prompt");
    if (args.model && (typeof args.model !== "object" || !args.model.provider || !args.model.modelId))
      throw new Error("model requires {provider, modelId}");
    const parent = await parentFor(parentId, ctx);
    const selected = await parent.agent(ctx);
    const root = await harness.root(ctx);
    const owner = parentId === root.id ? null : (await fleet(root.id, ctx)).find(agent => agent.id === parentId);
    const depth = (owner?.depth ?? 0) + 1;
    if (depth > Math.min(maxDepth, owner?.maxDepth ?? maxDepth)) throw new Error("Subagent maximum delegation depth reached");
    const resumed = args.resume ? (await list(parentId, ctx)).find(agent => agent.id === args.resume || agent.name === args.resume) : undefined;
    const typeName = args.subagent_type ?? resumed?.subagentType;
    const definition = typeName ? catalog.get(typeName.toLowerCase()) ?? (typeName.toLowerCase() === "general-purpose" ? { name: "general-purpose", instructions: "" } : undefined) : undefined;
    if (typeName && !definition) throw new Error(`Unknown subagent type: ${args.subagent_type}`);
    if (owner?.allowedSubagents && !owner.allowedSubagents.some(name => name === "*" || name.toLowerCase() === typeName?.toLowerCase())) throw new Error("Subagent type is not allowed by parent");
    const nested = depth < Math.min(maxDepth, definition?.maxDepth ?? maxDepth) && (allowNested || definition?.allowedSubagents?.length);
    const requestedTools = args.tools ?? definition?.tools;
    const childTools = selected.tools.filter(tool => (!requestedTools || requestedTools.includes(tool.name)) && !definition?.disallowedTools?.includes(tool.name) && (nested || !delegationTools.includes(tool.name)));
    if (args.isolation && args.isolation !== "worktree") throw new Error("Unsupported isolation");
    if (args.isolation && !worktrees) throw new Error("Unsupported worktree isolation: host worktrees are not configured");
    if (args.tools?.some(name => !selected.tools.some(tool => tool.name === name))) throw new Error("Unknown or unavailable child tool");
    const id = await parent.commit(async tx => {
      const state = await tx.doc(SubagentsDoc, root.id);
      if (args.requestId && Object.hasOwn(state.requests, args.requestId)) return state.requests[args.requestId];
      if (Object.values(state.agents).filter(agent => agent.status === "running").length >= maxConcurrent)
        throw new Error(`Subagent concurrency limit (${maxConcurrent}) reached`);
      const background = { ownership: { kind: "conversation" }, background: true };
      const previous = args.resume ? Object.values(state.agents).find(agent => (agent.parentId ?? root.id) === parentId && (agent.id === args.resume || agent.name === args.resume)) : undefined;
      if (args.resume && !previous) throw new Error(`Unknown subagent: ${args.resume}`);
      if (previous?.status === "running") throw new Error("Use steer_subagent for a running child");
      if (!previous && args.name && Object.values(state.agents).some(agent => (agent.parentId ?? root.id) === parentId && (agent.name === args.name || agent.id === args.name))) throw new Error(`Subagent name already exists: ${args.name}`);
      const anchor = previous ? null : await tx.createTask(Anchor, null, background);
      const child = previous ? { id: previous.conversationId } : await tx.createConversation({ ownership: { kind: "task", taskId: anchor } });
      const worktree = previous?.worktree ?? (args.isolation ? await worktrees.ensure(`${root.id}:${args.requestId ?? child.id}`) : undefined);
      await configure(tx, child.id, { extensions: selected.extensions.filter(extension => ![...(nested ? [] : [extensionName]), "companyos-subagent-workflow", "companyos-subagent-scheduler", ...removeExtensions.map(item => typeof item === "string" ? item : item.name)].includes(extension.name)),
        ...((args.model ?? definition?.model) ? { model: args.model ?? definition.model } : {}), tools: childTools, ...(worktree ? { cwd: worktree.path } : {}),
        instructions: `${definition?.instructions ?? ""}\nYou are subagent ${args.name ?? child.id}. Complete the assigned task and return a concise result.` });
      const id = child.id;
      const taskId = await tx.createTask(Worker, { id, conversationId: child.id, prompt: args.prompt,
        rootId: root.id, parentId, notify: notify && args.notify !== false && args.run_in_background !== false }, background);
      state.agents[id] = { id, name: args.name ?? previous?.name ?? id, conversationId: child.id, taskId, status: "running", parentId, depth, ...(definition ? { subagentType: definition.name, ...(definition.allowedSubagents ? { allowedSubagents: definition.allowedSubagents } : {}), ...(definition.maxDepth !== undefined ? { maxDepth: definition.maxDepth } : {}) } : {}), ...(worktree ? { worktree } : {}) };
      if (args.requestId) state.requests[args.requestId] = id;
      return id;
    }, ctx);
    harness.resume();
    return result(parentId, id, ctx, { wait: args.run_in_background === false });
  }
  async function steer(parentId, id, message, ctx, { requestId } = {}) {
    if (typeof message !== "string" || !message.trim()) throw new Error("Steering requires a nonempty message");
    const found = await find(parentId, id, ctx);
    return exclusive(found.id, async () => {
    const agent = await find(parentId, found.id, ctx);
    if (agent.status !== "running") throw new Error("Only running subagents can be steered");
    const child = await harness.conversation(agent.conversationId, ctx);
    const submission = await child.submit({ type: "input", content: message, whenBusy: "steer", ...(requestId ? { requestId } : {}) }, ctx);
    return { id, submissionId: submission.id };
    });
  }
  async function stopDescendants(parentId, ctx) {
    const root = await harness.root(ctx);
    const children = (await fleet(root.id, ctx)).filter(agent => agent.parentId === parentId && agent.status === "running");
    for (const child of children) { await stopDescendants(child.id, ctx); await harness.abortTask(child.taskId, ctx); await harness.waitForTask(child.taskId, ctx); await (await harness.conversation(child.id, ctx)).abort(ctx); }
  }
  async function stop(parentId, id, ctx) {
    const agent = await find(parentId, id, ctx);
    await stopDescendants(agent.id, ctx);
    await harness.abortTask(agent.taskId, ctx);
    await harness.waitForTask(agent.taskId, ctx);
    await (await harness.conversation(agent.conversationId, ctx)).abort(ctx);
    return result(parentId, id, ctx, { wait: true });
  }
  async function types(parentId, ctx) {
    await parentFor(parentId, ctx);
    const root = await harness.root(ctx);
    const owner = parentId === root.id ? undefined : (await fleet(root.id, ctx)).find(agent => agent.id === parentId);
    const definitions = [...catalog.values()];
    if (!catalog.has("general-purpose")) definitions.unshift({ name: "general-purpose" });
    return definitions.filter(definition => !owner?.allowedSubagents || owner.allowedSubagents.some(name => name === "*" || name.toLowerCase() === definition.name.toLowerCase()))
      .map(({ name, model, tools, allowedSubagents }) => ({ name, ...(model ? { model } : {}), ...(tools ? { tools } : {}), ...(allowedSubagents ? { allowedSubagents } : {}) }));
  }
  const idSchema = Type.Object({ id: Type.String() });
  const tools = [defineTool({ name: "Agent", description: "Run an isolated durable subagent. Background runs survive parent turns and process restarts. Concurrency is bounded; nested delegation is bounded and opt-in.",
    parameters: Type.Object({ prompt: Type.String(), subagent_type: Type.Optional(Type.String()), schedule: Type.Optional(Type.Union([Type.String(), Type.Object({ at: Type.String() }), Type.Object({ every: Type.String() }), Type.Object({ cron: Type.String() })])), isolation: Type.Optional(Type.Literal("worktree")), name: Type.Optional(Type.String()), description: Type.Optional(Type.String()),
      model: Type.Optional(Type.Object({ provider: Type.String(), modelId: Type.String() })),
      tools: Type.Optional(Type.Array(Type.String())), run_in_background: Type.Optional(Type.Boolean()), notify: Type.Optional(Type.Boolean()), resume: Type.Optional(Type.String()) }, { additionalProperties: false }),
    replay: "safe", execute: async (args, api, ctx) => reply(await spawn(api.conversationId, { ...args, requestId: `tool:${api.taskId}` }, ctx)) }),
  defineTool({ name: "get_subagent_result", description: "Retrieve a durable subagent result; optionally wait for completion.", parameters: Type.Object({ id: Type.String(), wait: Type.Optional(Type.Boolean()) }), replay: "safe",
    execute: async (args, api, ctx) => reply(await result(api.conversationId, args.id, ctx, args)) }),
  defineTool({ name: "steer_subagent", description: "Steer a running child at its next tool boundary.", parameters: Type.Object({ id: Type.String(), message: Type.String() }), replay: "safe",
    execute: async (args, api, ctx) => reply(await steer(api.conversationId, args.id, args.message, ctx, { requestId: `steer:${api.taskId}` })) }),
  defineTool({ name: "stop_subagent", description: "Stop a child and its pending work.", parameters: idSchema, replay: "unsafe",
    execute: async (args, api, ctx) => reply(await stop(api.conversationId, args.id, ctx)) }),
  defineTool({ name: "list_subagents", description: "List root-owned children and their committed status.", parameters: Type.Object({}), replay: "safe",
    execute: async (_args, api, ctx) => reply({ agents: await list(api.conversationId, ctx) }) }),
  defineTool({ name: "list_subagent_types", description: "Discover available custom agent types, models, tools and delegation allowlists.", parameters: Type.Object({}), replay: "safe",
    execute: async (_args, api, ctx) => reply({ types: await types(api.conversationId, ctx) }) })];
  const extension = defineExtension({ name: extensionName, tasks: [Anchor, Worker], tools });
  return { extension, spawn, list, fleet, types, result, steer, stop, setScheduler(fn) { scheduler = fn; } };
}
