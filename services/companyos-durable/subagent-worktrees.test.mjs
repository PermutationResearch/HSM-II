import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtemp, writeFile, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { createWorktreeManager } from "./subagent-worktrees.mjs";
const exec = promisify(execFile);
test("worktrees replay without discarding edits and reject paths inside repository", async t => {
  const cwd = await mkdtemp(join(tmpdir(), "worktrees-")); t.after(() => rm(cwd, { recursive: true, force: true }));
  const git = (...args) => exec("git", ["-C", cwd, ...args]);
  await git("init"); await git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-m", "Initial");
  const directory = await mkdtemp(join(tmpdir(), "agent-checkouts-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const manager = createWorktreeManager({ cwd, directory });
  const first = await manager.ensure("child-1"); await writeFile(join(first.path, "result.txt"), "preserve");
  assert.deepEqual(await manager.ensure("child-1"), first);
  assert.equal(await readFile(join(first.path, "result.txt"), "utf8"), "preserve");
  await assert.rejects(createWorktreeManager({ cwd, directory: join(cwd, "nested") }).ensure("child"), /outside/);
});

test("Agent executes file writes inside its durable worktree and resumes that same workspace", async t => {
  const { BACKGROUND_CONTEXT: ctx } = await import("@earendil-works/chord/context");
  const { createModels } = await import("@earendil-works/pi-ai/models");
  const { fauxProvider, fauxAssistantMessage, fauxToolCall } = await import("@earendil-works/pi-ai/providers/faux");
  const { createRegistry } = await import("@earendil-works/pi-durable");
  const { CodingTools } = await import("@earendil-works/pi-durable/tools");
  const { nodeHost } = await import("./node-host.mjs");
  const { openRuntime } = await import("./runtime.mjs");
  const { resolveSessionStorage } = await import("./storage.mjs");
  const dir = await mkdtemp(join(tmpdir(), "worktree-runtime-")); t.after(() => rm(dir, { recursive: true, force: true }));
  const cwd = join(dir, "repo");
  const { mkdir } = await import("node:fs/promises"); await mkdir(cwd);
  const git = (...args) => exec("git", ["-C", cwd, ...args]);
  await git("init"); await git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-m", "Initial");
  const config = await resolveSessionStorage({ COMPANYOS_DATA_HOME: join(dir, "data"), COMPANYOS_SESSION: "worktrees" }, cwd);
  const faux = fauxProvider(); const models = createModels(); models.setProvider(faux.provider);
  const agent = { model: { provider: faux.provider.id, modelId: faux.getModel().id } };
  const registry = createRegistry(); registry.install(CodingTools);
  const runtime = await openRuntime(nodeHost(config, { agent }), { models, registry, agent }, ctx);
  try {
    faux.setResponses([fauxAssistantMessage(fauxToolCall("bash", { command: "printf 'isolated' > result.txt" }), { stopReason: "toolUse" }), fauxAssistantMessage("written")]);
    const child = await runtime.subagents.spawn(runtime.root.id, { prompt: "write result", isolation: "worktree", name: "writer", requestId: "first-tool-call", run_in_background: false }, ctx);
    assert.equal(child.status, "completed");
    assert.equal(await readFile(join(child.worktree.path, "result.txt"), "utf8"), "isolated");
    await assert.rejects(readFile(join(cwd, "result.txt")), error => error.code === "ENOENT");
    faux.setResponses([fauxAssistantMessage("continued")]);
    const resumed = await runtime.subagents.spawn(runtime.root.id, { prompt: "continue", resume: "writer", isolation: "worktree", requestId: "resume-tool-call", run_in_background: false }, ctx);
    assert.deepEqual(resumed.worktree, child.worktree);
    assert.equal(await readFile(join(resumed.worktree.path, "result.txt"), "utf8"), "isolated");
  } finally { await runtime.close(); }
});
