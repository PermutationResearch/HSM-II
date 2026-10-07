import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, mkdir, readFile, realpath, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BACKGROUND_CONTEXT as ctx } from "@earendil-works/chord/context";
import { createModels } from "@earendil-works/pi-ai/models";
import { createRegistry } from "@earendil-works/pi-durable";
import { openNodeSqliteStorage } from "@earendil-works/pi-durable/storage/sqlite/node";
import { openChatSession } from "./session.mjs";
import { acquireStorageOwnership, importSessionStorage, prepareSessionStorage, resolveSessionStorage } from "./storage.mjs";

async function fixture(t) {
  const dir = await realpath(await mkdtemp(join(tmpdir(), "companyos-history-")));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const workspace = join(dir, "workspace");
  await mkdir(workspace);
  const env = { COMPANYOS_DATA_HOME: join(dir, "persistent"), COMPANYOS_SESSION: "test-session" };
  return { dir, workspace, env, config: await resolveSessionStorage(env, workspace) };
}
const options = () => ({ models: createModels(), registry: createRegistry(),
  agent: { model: { provider: "openai", modelId: "test-model" } } });
async function history(session) {
  return (await session.root.entries({}, 100, undefined, ctx)).items;
}

test("linked worktrees share repository history, which survives removal", async t => {
  const { dir, workspace, env } = await fixture(t);
  const git = args => execFileSync("git", args, { cwd: workspace, stdio: "pipe" });
  git(["init", "-q"]);
  git(["-c", "user.name=History Test", "-c", "user.email=history@example.invalid", "commit", "--allow-empty", "-qm", "initial"]);
  const worktree = join(dir, "disposable");
  git(["worktree", "add", "--detach", worktree, "HEAD"]);
  const autoEnv = { COMPANYOS_DATA_HOME: env.COMPANYOS_DATA_HOME };
  const config = await resolveSessionStorage(autoEnv, worktree);
  const mainConfig = await resolveSessionStorage(autoEnv, workspace);
  assert.equal(config.storagePath, mainConfig.storagePath, "worktree paths must not split one repository's session");
  assert.ok(!config.storagePath.startsWith(worktree));
  let session = await openChatSession(config, options(), ctx);
  const originalRoot = session.root.id;
  const evidence = await session.root.commit(tx => tx.appendEntry(session.root.id,
    { kind: "test.evidence", data: { finding: "intermediate result" } }), ctx);
  await session.close();
  git(["worktree", "remove", worktree]);
  session = await openChatSession(mainConfig, options(), ctx);
  try {
    assert.equal(session.root.id, originalRoot);
    const entries = await history(session);
    assert.deepEqual(entries.find(entry => entry.id === evidence.id)?.data, { finding: "intermediate result" });
    assert.equal((await session.root.agent(ctx)).cwd, workspace);
    assert.ok(entries.some(entry => entry.kind === "companyos.workspace" && entry.data.cwd === worktree));
    assert.ok(entries.some(entry => entry.kind === "companyos.workspace" && entry.data.cwd === workspace));
  } finally { await session.close(); }
  assert.equal((await stat(config.storagePath)).mode & 0o777, 0o600);
});

test("explicit session identity reopens across directory moves and separates sessions", async t => {
  const { dir, env, config } = await fixture(t);
  const other = join(dir, "another-checkout");
  await mkdir(other);
  assert.equal((await resolveSessionStorage(env, other)).storagePath, config.storagePath);
  assert.notEqual((await resolveSessionStorage({ ...env, COMPANYOS_SESSION: "other" }, other)).storagePath, config.storagePath);
  assert.equal((await resolveSessionStorage({ ...env, COMPANYOS_STORAGE: "custom.sqlite" }, other)).storagePath, join(other, "custom.sqlite"));
  await assert.rejects(resolveSessionStorage({ ...env, COMPANYOS_SESSION: "../escape" }, other), /COMPANYOS_SESSION/);
  await assert.rejects(resolveSessionStorage({ COMPANYOS_DATA_HOME: ".history" }, other), /absolute path/);
});

test("legacy history is detected before silently opening an empty session", async t => {
  const { workspace, config } = await fixture(t);
  const legacy = join(workspace, "companyos.sqlite");
  await writeFile(legacy, "existing history");
  await assert.rejects(prepareSessionStorage(config), /--import-storage PATH/);
  assert.equal(await readFile(legacy, "utf8"), "existing history");
  await assert.rejects(stat(config.storagePath), { code: "ENOENT" });
});

test("legacy SQLite import retains committed WAL contents and refuses replacement", async t => {
  const { workspace, config } = await fixture(t);
  const legacy = join(workspace, "companyos.sqlite");
  const storage = await openNodeSqliteStorage(legacy);
  // Keep the production SQLite connection open so the commit is still in WAL.
  await storage.commit([{ type: "conversation", value: { id: 1 } }], ctx);
  await importSessionStorage(config, legacy);
  const imported = await openNodeSqliteStorage(config.storagePath);
  try { assert.equal((await imported.conversation(1, ctx)).id, 1); }
  finally { await imported.close(ctx); }
  const before = await readFile(config.storagePath);
  await assert.rejects(importSessionStorage(config, legacy), /already contains history/);
  assert.deepEqual(await readFile(config.storagePath), before);
  assert.equal((await storage.conversation(1, ctx)).id, 1, "source must remain usable");
  await storage.close(ctx);
});

test("ownership prevents concurrent harness recovery and releases on process death", async t => {
  const { config } = await fixture(t);
  const release = await acquireStorageOwnership(config.storagePath);
  await assert.rejects(acquireStorageOwnership(config.storagePath), /Another process owns/);
  release();
  const script = `import { acquireStorageOwnership } from ${JSON.stringify(new URL("./storage.mjs", import.meta.url).href)};
    await acquireStorageOwnership(process.argv[1]); console.log('owned'); setInterval(() => {}, 1000);`;
  const child = spawn(process.execPath, ["--input-type=module", "-e", script, config.storagePath], { stdio: ["ignore", "pipe", "pipe"] });
  t.after(() => child.kill("SIGKILL"));
  const ready = await once(child.stdout, "data");
  assert.match(String(ready[0]), /owned/);
  await assert.rejects(acquireStorageOwnership(config.storagePath), /Another process owns/);
  const exited = once(child, "exit");
  child.kill("SIGKILL");
  await exited;
  const reopened = await acquireStorageOwnership(config.storagePath);
  reopened();
});

test("unfinished work is not resumed against a different checkout", async t => {
  const { config, env, dir } = await fixture(t);
  const session = await openChatSession(config, options(), ctx);
  // Commit a task the empty registry cannot dispatch; it survives reopening.
  try {
    await session.root.commit(tx => tx.createTask({ definition: {
      name: "test.unavailable", version: 1, initial: () => ({ phase: "pending" }),
    } }, {}, { ownership: { kind: "conversation" }, conversationId: session.root.id }), ctx);
  } finally { await session.close(); }
  const other = join(dir, "other");
  await mkdir(other);
  const changed = await resolveSessionStorage(env, other);
  await assert.rejects(openChatSession(changed, options(), ctx), /Unfinished work belongs to/);
  const reopened = await openChatSession(config, options(), ctx);
  try { assert.equal((await reopened.harness.inspect(ctx)).tasks.length, 1); }
  finally { await reopened.close(); }
});
