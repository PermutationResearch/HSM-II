import { createScheduler } from "./subagent-scheduler.mjs";
import { createFleetService } from "./fleet-service.mjs";
import { Harness } from "@earendil-works/pi-durable";
import { createWorkflowExtension } from "./subagent-workflow.mjs";
import { createSubagentExtension } from "./subagents.mjs";
import { contentText } from "@earendil-works/pi-ai";
import { createMemoryLink, MEMORY_SETTINGS } from "./memory-extension.mjs";

// Host contract: acquire() -> { storage, memory, env, agent, configureRoot?, close }.
// Hosts own persistence, ownership and execution; this module owns the agent.
export async function openRuntime(host, { models, registry, agent, settings = MEMORY_SETTINGS,
  resume = true, projectInitial = true } = {}, ctx) {
  const resources = await host.acquire();
  let harness;
  let scheduler;
  try {
    harness = await Harness.open(resources.storage, { models, registry, settings, env: resources.env }, ctx);
    const root = await harness.root(ctx, { agent: resources.agent ?? agent });
    await resources.configureRoot?.(harness, root, ctx);
    const memory = resources.memory;
    const childLinks = new Map();
    const resolveChild = async (id, context) => {
      if (!resources.memoryForConversation) throw new Error("Host does not provide isolated subagent memory.");
      if (!childLinks.has(id)) {
        const childMemory = resources.memoryForConversation(id);
        const conversation = await harness.conversation(id, context);
        if (!childMemory || !conversation) throw new Error("Subagent memory is unavailable.");
        childLinks.set(id, createMemoryLink({ memory: childMemory, harness, conversation }));
      }
      return childLinks.get(id);
    };
    const link = memory ? createMemoryLink({ memory, harness, conversation: root, resolveChild, beforeView: resources.beforeView }) : undefined;
    const subagents = createSubagentExtension({ harness, ...resources.subagentOptions });
    scheduler = createScheduler({ harness, subagents, parentId: root.id,
      onError: error => console.error(`companyos scheduler: ${error.message}`) });
    subagents.setScheduler((parentId, args, context) => scheduler.create(parentId, args, context));
    registry.install(subagents.extension);
    registry.install(scheduler.extension);
    registry.install(createWorkflowExtension({ subagents }).extension);
    if (link) {
      registry.install(link.extension);
      if (projectInitial && !(await harness.inspect(ctx)).tasks.length) await link.project(ctx);
    }
    if (resume) { harness.resume(); scheduler.start(ctx); }
    let closed = false;
    let closing;
    let tail = Promise.resolve();
    return {
      harness, root, memory, subagents, scheduler, world: resources.world,
      scheduledJobs: () => scheduler.list(root.id, ctx),
      ...createFleetService({ harness, root, subagents, context: ctx }),
      status: () => ({ conversation: root.id, memory: memory?.status() }),
      view: () => memory?.render(),
      memoryTree: () => memory?.snapshot(),
      submit(content, requestId) {
        if (closed) return Promise.reject(new Error("Runtime is closed."));
        const next = tail.then(async () => {
          const settled = await (await root.submit({ type: "input", content,
            ...(requestId === undefined ? {} : { requestId }) }, ctx)).wait(ctx);
          if (settled.status !== "done") return { ...settled, text: "" };
          await link?.project(ctx, settled.answer);
          const page = await root.entries({ minEntryId: settled.answer, maxEntryId: settled.answer }, 1, undefined, ctx);
          const entry = page.items[0];
          if (entry?.id !== settled.answer) throw new Error(`Durable answer entry ${settled.answer} is missing.`);
          const text = (entry.model ?? []).filter(message => message.role === "assistant")
            .map(message => contentText(message.content)).join("");
          return { ...settled, text };
        });
        tail = next.catch(() => {});
        return next;
      },
      close() {
        if (closing) return closing;
        closed = true;
        closing = (async () => {
          try { await scheduler.close(); await tail; await harness.close(ctx); }
          finally { await resources.close(); }
        })();
        return closing;
      },
    };
  } catch (error) {
    await scheduler?.close();
    try { if (harness) await harness.close(ctx); else await resources.storage.close(ctx); }
    finally { await resources.close(); }
    throw error;
  }
}
