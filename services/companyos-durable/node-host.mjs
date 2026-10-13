import { NodeExecutionEnv } from "@earendil-works/pi-durable/env/node";
import { openNodeSqliteStorage } from "@earendil-works/pi-durable/storage/sqlite/node";
import { createRegistry } from "@earendil-works/pi-durable";
import { CodingTools } from "@earendil-works/pi-durable/tools";
import { createModels } from "@earendil-works/pi-ai/models";
import { openrouterProvider } from "@earendil-works/pi-ai/providers/openrouter";
import { deepseekProvider } from "@earendil-works/pi-ai/providers/deepseek";
import { openaiProvider } from "@earendil-works/pi-ai/providers/openai";
import { dirname, join } from "node:path";
import { homedir } from "node:os";
import { loadAgentCatalog } from "./agent-catalog.mjs";
import { createWorktreeManager } from "./subagent-worktrees.mjs";
import { chmod } from "node:fs/promises";
import { prepareSessionStorage } from "./storage.mjs";
import { bindMemory, reconcileMemory } from "./memory-binding.mjs";
import { worldFromEnv } from "./world.mjs";
import { Memory } from "./memory.mjs";
import { openRuntime } from "./runtime.mjs";

export function nodeHost(config, { agent, openMemory, catalog = new Map(), warn, worldEnv = {} } = {}) {
  return { async acquire() {
    const release = await prepareSessionStorage(config);
    let storage;
    let memory;
    let world;
    let worldSync;
    const childMemories = new Map();
    try {
      storage = await openNodeSqliteStorage(config.storagePath);
      await chmod(config.storagePath, 0o600);
      return { storage, get memory() { return memory; }, get world() { return world; },
        get beforeView() { return worldSync; },
        subagentOptions: { catalog, worktrees: createWorktreeManager({ cwd: config.cwd, directory: join(dirname(config.storagePath), "worktrees") }) },
        memoryForConversation(id) {
          if (!openMemory) return undefined;
          if (!childMemories.has(id)) childMemories.set(id, openMemory(config.memoryPath, Buffer.from(String(id)).toString("hex")));
          return childMemories.get(id);
        }, agent: { ...agent, cwd: config.cwd },
        env: ({ cwd }) => new NodeExecutionEnv({ cwd: cwd || config.cwd }),
        async configureRoot(harness, root, ctx) {
          const previous = await root.agent(ctx);
          if (previous.cwd !== config.cwd) {
            const inspection = await harness.inspect(ctx);
            if (inspection.tasks.length || inspection.submissions.length) {
              throw new Error(`Unfinished work belongs to ${previous.cwd}. Restore/reopen that workspace before resuming, or select a new COMPANYOS_SESSION. History remains at ${config.storagePath}.`);
            }
            await root.configure({ cwd: config.cwd }, ctx);
          }
          await root.commit(tx => tx.appendEntry(root.id, {
            kind: "companyos.workspace", data: { sessionId: config.sessionId, cwd: config.cwd },
          }), ctx);
          if (openMemory) {
            await reconcileMemory(root, config.memoryPath, ctx, warn);
            memory = openMemory(config.memoryPath);
            await chmod(config.memoryPath, 0o600);
            await bindMemory(root, memory, ctx);
            ({ settings: world, sync: worldSync } = worldFromEnv({ memory, env: worldEnv, warn }));
          }
        },
        close() { try { for (const child of childMemories.values()) child.close(); memory?.close(); } finally { release(); } },
      };
    } catch (error) {
      try { await storage?.close(); } finally { try { for (const child of childMemories.values()) child.close(); memory?.close(); } finally { release(); } }
      throw error;
    }
  } };
}

export async function openNodeRuntime(config, ctx, env = process.env, onEvent = () => {}) {
  const providerName = env.COMPANYOS_PROVIDER ?? "openrouter";
  const model = env.COMPANYOS_MODEL ?? env.DEFAULT_LLM_MODEL ?? "openai/gpt-oss-120b:free";
  const compactModel = env.COMPANYOS_COMPACT_MODEL ?? model;
  const judgeModel = env.COMPANYOS_JUDGE_MODEL ?? compactModel;
  const providers = { openrouter: openrouterProvider, deepseek: deepseekProvider, openai: openaiProvider };
  if (!providers[providerName]) throw new Error(`Unknown COMPANYOS_PROVIDER "${providerName}" (openrouter | deepseek | openai)`);
  const models = createModels();
  models.setProvider(providers[providerName]());
  const registry = createRegistry();
  registry.install(CodingTools);
  let compressor;
  const summarize = async request => {
    compressor ??= models.getModel(providerName, compactModel);
    if (!compressor) {
      await models.refresh({ providers: [providerName] });
      compressor = models.getModel(providerName, compactModel);
    }
    if (!compressor) throw new Error(`Unknown compressor model ${providerName}/${compactModel}`);
    const reply = await models.completeSimple(compressor, request);
    if (["error", "aborted"].includes(reply.stopReason)) throw new Error(reply.errorMessage ?? reply.stopReason);
    return reply;
  };
  let judgeInstance;
  const judge = async request => {
    judgeInstance ??= models.getModel(providerName, judgeModel);
    if (!judgeInstance) {
      await models.refresh({ providers: [providerName] });
      judgeInstance = models.getModel(providerName, judgeModel);
    }
    if (!judgeInstance) throw new Error(`Unknown judge model ${providerName}/${judgeModel}`);
    const reply = await models.completeSimple(judgeInstance, request);
    if (["error", "aborted"].includes(reply.stopReason)) throw new Error(reply.errorMessage ?? reply.stopReason);
    return reply;
  };
  const catalog = await loadAgentCatalog({ cwd: config.cwd,
    globalDirs: [join(homedir(), ".agents/agents"), join(homedir(), ".pi/agent/agents")] });
  const agent = { model: { provider: providerName, modelId: model } };
  return openRuntime(nodeHost(config, { agent, catalog, worldEnv: env,
    openMemory: (path, namespace) => Memory.open(path, { summarize, judge, onEvent, namespace }) }), { models, registry, agent }, ctx);
}
