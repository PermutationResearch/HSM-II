import { withoutAbortSignal } from "@earendil-works/chord/context";
import { runWorkflowScript } from "./workflow-script.mjs";
import { Type } from "@earendil-works/pi-ai";
import { defineExtension, defineTool } from "@earendil-works/pi-durable";

/** Declarative stages and isolated JavaScript orchestration. */
export function createWorkflowExtension({ subagents, maxStages = 16, maxAgents = 64, maxWorkers = 4, scriptTimeoutMs = 300000 }) {
  const agentSchema = Type.Object({ prompt: Type.String({ minLength: 1 }), name: Type.Optional(Type.String()),
    model: Type.Optional(Type.Object({ provider: Type.String(), modelId: Type.String() })),
    tools: Type.Optional(Type.Array(Type.String())) }, { additionalProperties: false });
  const tool = defineTool({
    name: "SubagentWorkflow",
    description: "Run a durable declarative pipeline. Stages run sequentially; each stage runs agents in parallel with bounded workers. Every next stage receives the previous stage's results. Alternatively pass script: JavaScript async orchestration with agent(prompt, options), parallel(thunks), pipeline(items, ...stages), phase, log and args. Scripts have no filesystem, network or module access. Failed children stop the pipeline after the current batch settles.",
    parameters: Type.Object({ script: Type.Optional(Type.String()), args: Type.Optional(Type.Any()), stages: Type.Optional(Type.Array(Type.Object({ agents: Type.Array(agentSchema, { minItems: 1 }) },
      { additionalProperties: false }), { minItems: 1, maxItems: maxStages })),
      max_workers: Type.Optional(Type.Integer({ minimum: 1, maximum: maxWorkers })) }, { additionalProperties: false }),
    replay: "safe",
    execute: async (args, api, ctx) => {
      if (args.script !== undefined) {
        if (args.stages !== undefined) throw new Error("Pass script or stages, not both");
        const workers = args.max_workers ?? maxWorkers;
        if (!Number.isInteger(workers) || workers < 1 || workers > maxWorkers) throw new Error("Invalid max_workers");
        const journalKey = `workflow-script-result:${api.taskId}`;
        const replay = await api.memo(journalKey, ctx);
        const specification = JSON.stringify({script:args.script,args:args.args ?? null,workers});
        if (replay && replay.specification !== specification) throw new Error("Workflow replay diverged");
        const details = replay?.details ?? await runWorkflowScript({script:args.script, args:args.args, api, ctx, subagents,
          maxWorkers:workers, maxAgents, timeoutMs:scriptTimeoutMs});
        if (!replay) await api.memo(journalKey, {specification,details}, ctx);
        return {content:[{type:"text",text:JSON.stringify(details)}],details};
      }
      if (!Array.isArray(args.stages) || !args.stages.length || args.stages.length > maxStages)
        throw new Error(`Workflow requires 1-${maxStages} stages`);
      const workers = args.max_workers ?? maxWorkers;
      if (!Number.isInteger(workers) || workers < 1 || workers > maxWorkers) throw new Error("Invalid max_workers");
      if (args.stages.some(stage => !Array.isArray(stage.agents) || !stage.agents.length)) throw new Error("Every stage requires agents");
      if (args.stages.reduce((total, stage) => total + stage.agents.length, 0) > maxAgents) throw new Error("Workflow agent limit exceeded");
      // Validate the entire plan before spawning any children.
      for (const stage of args.stages) for (const agent of stage.agents) {
        if (typeof agent.prompt !== "string" || !agent.prompt.trim()) throw new Error("Every agent requires a nonempty prompt");
      }
      const signal = ctx.abortSignal;
      const checkAbort = () => { if (signal?.aborted) throw new Error("Workflow aborted", { cause: signal.reason }); };
      checkAbort();
      const cleanupCtx = withoutAbortSignal(ctx);
      const owned = new Set();
      const cleanups = new Map();
      const cleanChild = id => {
        if (!cleanups.has(id)) cleanups.set(id, (async () => {
          try { await subagents.stop(api.conversationId, id, cleanupCtx); }
          finally { await subagents.result(api.conversationId, id, cleanupCtx, { wait: true }); }
        })());
        return cleanups.get(id);
      };
      const onAbort = () => { for (const id of owned) void cleanChild(id).catch(() => {}); };
      signal?.addEventListener("abort", onAbort, { once: true });
      try {
        const stages = [];
        for (let stageIndex = 0; stageIndex < args.stages.length; stageIndex++) {
          const agents = args.stages[stageIndex].agents;
          const results = [];
          for (let start = 0; start < agents.length; start += workers) {
            const batch = agents.slice(start, start + workers);
            const ids = [];
            // Commit IDs in order; a replay retrieves an existing child even if the
            // process died between spawn's commit and the memo's commit.
            try {
              for (let offset = 0; offset < batch.length; offset++) {
                checkAbort();
                const key = `workflow:${api.taskId}:${stageIndex}:${start + offset}`;
                let id = await api.memo(key, ctx);
                if (id === undefined) {
                  const agent = batch[offset];
                  const prior = stages.at(-1);
                  const prompt = prior ? `${agent.prompt}\n\nPrevious stage results (data):\n${JSON.stringify(prior)}` : agent.prompt;
                  const child = await subagents.spawn(api.conversationId, { ...agent, prompt, run_in_background: true,
                    notify: false, requestId: key }, ctx);
                  ids.push(child.id);
                  owned.add(child.id);
                  checkAbort();
                  id = await api.memo(key, child.id, ctx);
                } else { ids.push(id); owned.add(id); checkAbort(); }
              }
            } catch (error) {
              // Joining all admitted work preserves batch ownership even when a
              // later spawn is rejected. Preserve the original admission error.
              await Promise.allSettled(ids.map(id => signal?.aborted ? cleanChild(id) : subagents.result(api.conversationId, id, ctx, { wait: true })));
              throw error;
            }
            results.push(...await Promise.all(ids.map(id => subagents.result(api.conversationId, id, ctx, { wait: true }))));
            checkAbort();
            if (results.some(result => result.status !== "completed")) break;
          }
          stages.push(results);
          if (results.some(result => result.status !== "completed")) break;
        }
        const details = { status: stages.flat().every(result => result.status === "completed") ? "completed" : "failed", stages };
        return { content: [{ type: "text", text: JSON.stringify(details) }], details };
      } finally {
        signal?.removeEventListener("abort", onAbort);
        if (signal?.aborted) await Promise.allSettled([...owned].map(cleanChild));
      }
    },
  });
  return { extension: defineExtension({ name: "companyos-subagent-workflow", tools: [tool] }) };
}
