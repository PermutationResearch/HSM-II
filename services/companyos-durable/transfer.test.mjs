import assert from "node:assert/strict";
import { mkdtemp, mkdir, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BACKGROUND_CONTEXT as ctx } from "@earendil-works/chord/context";
import { createModels } from "@earendil-works/pi-ai/models";
import { createRegistry } from "@earendil-works/pi-durable";
import { Memory } from "./memory.mjs";
import { openChatSession } from "./session.mjs";
import { acquireStorageOwnership, prepareSessionStorage, resolveSessionStorage } from "./storage.mjs";
import { exportSession, importSession, recoverImport } from "./transfer.mjs";

const options = () => ({ models: createModels(), registry: createRegistry(),
  agent: { model: { provider: "openai", modelId: "test-model" } } });
const memoryOptions = { limits: { node: 64, view: 180 },
  summarize: async () => ({ content: [{ type: "text", text: "short summary" }] }) };
async function fixture(t) {
  const dir = await realpath(await mkdtemp(join(tmpdir(), "companyos-transfer-")));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const workspace = join(dir, "workspace"); await mkdir(workspace);
  const config = name => resolveSessionStorage({ COMPANYOS_DATA_HOME: join(dir, "data"), COMPANYOS_SESSION: name }, workspace);
  const source = await config("source");
  const session = await openChatSession(source, options(), ctx);
  const evidence = await session.root.commit(tx => tx.appendEntry(session.root.id,
    { kind: "test.evidence", data: { finding: "checkpoint retained" } }), ctx);
  await session.root.commit(tx => tx.createTask({ definition: {
    name: "test.unavailable", version: 1, initial: () => ({ phase: "pending" }),
  } }, {}, { ownership: { kind: "conversation" }, conversationId: session.root.id }), ctx);
  const rootId = session.root.id;
  await session.close();
  const memory = Memory.open(source.memoryPath, memoryOptions);
  memory.append(Array.from({ length: 16 }, (_, i) => ({ kind: "user", text: `original message ${i}` })), evidence.id);
  await memory.settle(); await memory.idle();
  memory.freezeTurn(1234);
  const expected = { render: memory.render(), frozen: memory.render(memory.turn(1234)),
    zoom: memory.zoom(0, 1), count: memory.count, projected: memory.projected };
  memory.close();
  return { dir, config, source, rootId, evidence, expected, bundle: join(dir, "bundle") };
}

test("portable export/import preserves checkpoints, immutable memory and selected/frozen views", async t => {
  const f = await fixture(t);
  await exportSession(f.source, f.bundle);
  const target = await f.config("destination");
  await importSession(target, f.bundle);
  const session = await openChatSession(target, options(), ctx);
  try {
    assert.equal(session.root.id, f.rootId);
    assert.deepEqual((await session.root.entries({ minEntryId: f.evidence.id, maxEntryId: f.evidence.id }, 1, undefined, ctx)).items[0].data, { finding: "checkpoint retained" });
    assert.equal((await session.harness.inspect(ctx)).tasks.length, 1, "unfinished checkpoint survives transfer");
  } finally { await session.close(); }
  // A looser budget must not reconstruct and expand a saved compacted layout.
  const memory = Memory.open(target.memoryPath, { ...memoryOptions, limits: { node: 64, view: 10000 } });
  try {
    assert.equal(memory.render(), f.expected.render);
    assert.equal(memory.render(memory.turn(1234)), f.expected.frozen);
    assert.equal(memory.zoom(0, 1), f.expected.zoom);
    assert.equal(memory.count, f.expected.count);
    assert.equal(memory.projected, f.expected.projected);
  } finally { memory.close(); }
  await assert.rejects(importSession(target, f.bundle), /already contains history/);
  await assert.rejects(exportSession(f.source, f.bundle), { code: "EEXIST" });
});

test("half-published imports cannot open and explicit recovery rolls forward without losing history", async t => {
  const f = await fixture(t);
  await exportSession(f.source, f.bundle);
  const target = await f.config("interrupted");
  await assert.rejects(importSession(target, f.bundle, { afterPublish: () => { throw new Error("simulated process stop"); } }), /simulated/);
  await assert.rejects(prepareSessionStorage(target), /--recover-import/);
  await recoverImport(target);
  const release = await prepareSessionStorage(target); release();
  const session = await openChatSession(target, options(), ctx);
  try { assert.equal(session.root.id, f.rootId); }
  finally { await session.close(); }
  const memory = Memory.open(target.memoryPath, memoryOptions);
  try { assert.equal(memory.render(memory.turn(1234)), f.expected.frozen); }
  finally { memory.close(); }
});

test("active sessions, altered bundles and unsupported versions are refused", async t => {
  const f = await fixture(t);
  const release = await acquireStorageOwnership(f.source.storagePath);
  try { await assert.rejects(exportSession(f.source, f.bundle), /Another process owns/); }
  finally { release(); }
  await exportSession(f.source, f.bundle);
  const target = await f.config("invalid");
  const manifestPath = join(f.bundle, "manifest.json");
  const manifest = JSON.parse(await readFile(manifestPath, "utf8"));
  await writeFile(manifestPath, JSON.stringify({ ...manifest, version: 99 }));
  await assert.rejects(importSession(target, f.bundle), /Unsupported/);
  await writeFile(manifestPath, JSON.stringify(manifest));
  await writeFile(join(f.bundle, "memory.sqlite"), "altered");
  await assert.rejects(importSession(target, f.bundle), /checksum mismatch/);
});
