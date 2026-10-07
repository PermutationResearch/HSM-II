import assert from "node:assert/strict";
import { lstat, mkdir, mkdtemp, readdir, readFile, realpath, rename, rm, stat, symlink, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { test } from "node:test";
import { BACKGROUND_CONTEXT as ctx } from "@earendil-works/chord/context";
import { createModels } from "@earendil-works/pi-ai/models";
import { fauxAssistantMessage, fauxProvider } from "@earendil-works/pi-ai/providers/faux";
import { createRegistry } from "@earendil-works/pi-durable";
import { backup, DatabaseSync } from "node:sqlite";
import { Memory } from "./memory.mjs";
import { createMemoryLink, MEMORY_SETTINGS } from "./memory-extension.mjs";
import { openChatSession } from "./session.mjs";
import { importSessionStorage, resolveSessionStorage } from "./storage.mjs";

async function fixture(t, session = "memory-session") {
  const dir = await realpath(await mkdtemp(join(process.env.TMPDIR || tmpdir(), "companyos-memsession-")));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const workspace = join(dir, "workspace");
  await mkdir(workspace);
  const env = { COMPANYOS_DATA_HOME: join(dir, "data"), COMPANYOS_SESSION: session };
  return { dir, workspace, env, config: await resolveSessionStorage(env, workspace) };
}

/** A real session (Pi Durable on SQLite) with the memory attached the way main.mjs attaches it. */
async function open(config, { warnings = [], startupCatchUp = false } = {}) {
  const faux = fauxProvider();
  const models = createModels();
  models.setProvider(faux.provider);
  const registry = createRegistry();
  const session = await openChatSession(config, {
    models, registry, settings: MEMORY_SETTINGS,
    agent: { model: { provider: faux.provider.id, modelId: faux.getModel().id } },
    openMemory: path => Memory.open(path, { summarize: async () => { throw new Error("compressor must not be needed"); } }),
    warn: message => warnings.push(message),
  }, ctx);
  const link = createMemoryLink({ memory: session.memory, harness: session.harness, conversation: session.root });
  registry.install(link.extension);
  if (startupCatchUp) await link.catchUp(ctx);
  session.harness.resume();
  const requests = [];
  // `project: false` leaves the answer unprojected, as if the process died right after answering.
  const ask = async (content, answer, { project = true } = {}) => {
    faux.setResponses([context => { requests.push(structuredClone(context.messages)); return fauxAssistantMessage(answer); }]);
    const settled = await (await session.root.submit({ type: "input", content }, ctx)).wait(ctx);
    assert.equal(settled.status, "done", JSON.stringify(settled));
    if (project) await link.catchUp(ctx, settled.answer);
  };
  return { ...session, link, ask, requests };
}
const logOf = session => session.memory.log.map(message => `${message.kind}: ${message.text}`);
const strays = async config => (await readdir(join(config.storagePath, ".."))).filter(name => name.includes(".stale-"));
const viewOf = request => request.find(message => message.role === "user").content[0].text;

async function converse(config, turns) {
  const session = await open(config);
  try { for (const [question, answer] of turns) await session.ask(question, answer); }
  finally { await session.close(); }
}
const dropConversation = async config => {
  for (const suffix of ["", "-wal", "-shm"]) await rm(config.storagePath + suffix, { force: true });
};

test("importing a conversation next to a stale memory file rebuilds the memory instead of mixing histories", async t => {
  const { dir, config } = await fixture(t);
  const source = await fixture(t, "source");
  await converse(config, [["alpha one", "alpha reply one"], ["alpha two", "alpha reply two"], ["alpha three", "alpha reply three"]]);
  await converse(source.config, [["beta one", "beta reply one"]]);
  const staleBefore = await readFile(config.memoryPath);
  const conversationBefore = await readFile(source.config.storagePath);

  await dropConversation(config); // the destination has no conversation, but its memory file remains
  await importSessionStorage(config, source.config.storagePath);

  const warnings = [];
  const session = await open(config, { warnings, startupCatchUp: true });
  try {
    assert.deepEqual(logOf(session), ["user: beta one", "talk: beta reply one"],
      "the memory holds only the imported conversation");
    assert.match(warnings.join("\n"), /does not belong to this conversation/);
    const [moved, ...rest] = await strays(config);
    assert.ok(moved && !rest.length, `one stale file is kept aside, found: ${[moved, ...rest]}`);
    assert.deepEqual(await readFile(join(config.storagePath, "..", moved)), staleBefore, "the stale memory is kept byte for byte, never deleted");
    await session.ask("beta two", "beta reply two");
    assert.deepEqual(logOf(session).slice(-2), ["user: beta two", "talk: beta reply two"]);
  } finally { await session.close(); }
  assert.deepEqual(await readFile(source.config.storagePath), conversationBefore, "the import source is untouched");
  assert.ok(dir);
});

test("restoring an older conversation backup does not keep a memory that is ahead of it", async t => {
  const { config } = await fixture(t);
  await converse(config, [["first question", "first answer"]]);
  const snapshot = `${config.storagePath}.backup`;
  const database = new DatabaseSync(config.storagePath);
  await backup(database, snapshot);
  database.close();
  await converse(config, [["second question", "second answer"], ["third question", "third answer"]]);

  await dropConversation(config);
  await rename(snapshot, config.storagePath);
  const warnings = [];
  const session = await open(config, { warnings });
  try {
    assert.deepEqual(logOf(session), [], "nothing from the discarded future is remembered");
    assert.match(warnings.join("\n"), /not an entry of this conversation/);
    await session.link.catchUp(ctx);
    assert.deepEqual(logOf(session), ["user: first question", "talk: first answer"]);
    assert.equal((await strays(config)).length, 1);
  } finally { await session.close(); }
});

test("a memory that belongs to the conversation is kept across reopening", async t => {
  const { config } = await fixture(t);
  await converse(config, [["one", "reply one"], ["two", "reply two"]]);
  const session = await open(config);
  try {
    assert.deepEqual(logOf(session), ["user: one", "talk: reply one", "user: two", "talk: reply two"]);
    assert.deepEqual(await strays(config), []);
  } finally { await session.close(); }
});

test("a memory written before bindings existed is adopted when it matches and set aside when it does not", async t => {
  const { config } = await fixture(t);
  await converse(config, [["one", "reply one"]]);
  const unbind = () => {
    const database = new DatabaseSync(config.memoryPath);
    database.exec("DELETE FROM meta WHERE key IN ('anchor', 'origin')");
    database.close();
  };
  unbind();
  let session = await open(config);
  try {
    assert.deepEqual(logOf(session), ["user: one", "talk: reply one"], "a matching legacy file is adopted");
    assert.ok(session.memory.binding.anchor && session.memory.binding.origin, "and bound for the next open");
    assert.deepEqual(await strays(config), []);
  } finally { await session.close(); }

  const other = await fixture(t, "other");
  await converse(other.config, [["different", "different reply"]]);
  unbind();
  await dropConversation(config);
  await importSessionStorage(config, other.config.storagePath);
  session = await open(config);
  try {
    assert.deepEqual(logOf(session), [], "a legacy file whose messages are not in the conversation is not reused");
    assert.equal((await strays(config)).length, 1);
  } finally { await session.close(); }
});

test("a run resumed after a crash sees the answers that were never projected", async t => {
  const { config } = await fixture(t);
  const first = await open(config);
  try { await first.ask("remember: the launch is May 3", "noted, May 3", { project: false }); }
  finally { await first.close(); } // the process died after answering and before projecting
  const crashed = new DatabaseSync(config.memoryPath);
  assert.equal(crashed.prepare("SELECT COUNT(*) AS n FROM messages WHERE kind = 'talk'").get().n, 0,
    "the crash left the answer out of the memory");
  crashed.close();

  // Restart with unfinished work skips the startup projection, so the run itself must catch up before it starts.
  const second = await open(config, { startupCatchUp: false });
  try {
    await second.ask("when is the launch?", "May 3");
    assert.match(viewOf(second.requests[0]), /0\+1\|user: remember: the launch is May 3\n1\+1\|talk: noted, May 3\n/,
      "the first run's messages are in the second run's view");
  } finally { await second.close(); }
});

test("memory files must be regular files and are owned by the session that opened them", async t => {
  const { dir, config } = await fixture(t);
  await mkdir(join(config.storagePath, ".."), { recursive: true });
  const target = join(dir, "elsewhere.sqlite");
  await writeFile(target, "not ours");
  await symlink(target, config.memoryPath);
  await assert.rejects(open(config), /regular file, not a symlink/);
  assert.equal(await readFile(target, "utf8"), "not ours", "nothing was written through the symlink");
  assert.ok((await lstat(config.memoryPath)).isSymbolicLink());
  await rm(config.memoryPath);

  const session = await open(config);
  try {
    assert.equal((await stat(config.memoryPath)).mode & 0o777, 0o600, "the memory file is private");
    await assert.rejects(open(config), /Another process owns/, "a second process cannot open the memory beside it");
  } finally { await session.close(); }
  const reopened = await open(config);
  await reopened.close();
});
