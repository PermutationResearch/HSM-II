import { Harness } from "@earendil-works/pi-durable";
import { NodeExecutionEnv } from "@earendil-works/pi-durable/env/node";
import { openNodeSqliteStorage } from "@earendil-works/pi-durable/storage/sqlite/node";
import { chmod } from "node:fs/promises";
import { prepareSessionStorage } from "./storage.mjs";

// `openMemory(path)` opens the summary-tree memory inside the same ownership
// lock; it is closed after the harness stops and before the lock is released.
export async function openChatSession(config, { models, registry, agent, settings, openMemory }, ctx) {
  const release = await prepareSessionStorage(config);
  let storage;
  let harness;
  let memory;
  const closeMemory = () => { try { memory?.close(); } finally { release(); } };
  try {
    storage = await openNodeSqliteStorage(config.storagePath);
    await chmod(config.storagePath, 0o600);
    harness = await Harness.open(storage, { models, registry, settings,
      env: ({ cwd }) => new NodeExecutionEnv({ cwd: cwd || config.cwd }) }, ctx);
    const root = await harness.root(ctx, { agent: { ...agent, cwd: config.cwd } });
    const previous = await root.agent(ctx);
    if (previous.cwd !== config.cwd) {
      const inspection = await harness.inspect(ctx);
      if (inspection.tasks.length || inspection.submissions.length) {
        throw new Error(`Unfinished work belongs to ${previous.cwd}. Restore/reopen that workspace before resuming, or select a new COMPANYOS_SESSION. History remains at ${config.storagePath}.`);
      }
      await root.configure({ cwd: config.cwd }, ctx);
    }
    // Workspace association is append-only metadata, not a storage locator.
    await root.commit(tx => tx.appendEntry(root.id, {
      kind: "companyos.workspace", data: { sessionId: config.sessionId, cwd: config.cwd },
    }), ctx);
    if (openMemory) {
      memory = openMemory(config.memoryPath);
      await chmod(config.memoryPath, 0o600);
    }
    return { harness, root, memory, close: async () => {
      try { await harness.close(ctx); } finally { closeMemory(); }
    } };
  } catch (error) {
    try { if (harness) await harness.close(ctx); else await storage?.close(ctx); }
    finally { closeMemory(); }
    throw error;
  }
}
