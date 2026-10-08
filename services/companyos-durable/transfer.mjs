// Offline, lossless transfer between normal machines. Source history is retained.
import { createHash, randomUUID } from "node:crypto";
import { backup, DatabaseSync } from "node:sqlite";
import { chmod, copyFile, link, lstat, mkdir, mkdtemp, open, readFile, rm } from "node:fs/promises";
import { constants } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { acquireStorageOwnership, assertNoPendingImport } from "./storage.mjs";
import { CURRENT_SQLITE_SCHEMA_VERSION } from "@earendil-works/pi-durable/storage/sqlite";

const FORMAT = "companyos-durable-sqlite";
const VERSION = 1;
const FILES = ["conversation.sqlite", "memory.sqlite"];
const digest = bytes => createHash("sha256").update(bytes).digest("hex");
async function exists(path) {
  try { await lstat(path); return true; }
  catch (error) { if (error.code === "ENOENT") return false; throw error; }
}
async function sync(path) {
  const file = await open(path, "r");
  try { await file.sync(); } finally { await file.close(); }
}
async function writeDurable(path, value) {
  const temporary = `${path}.${randomUUID()}.tmp`;
  try {
    const file = await open(temporary, "wx", 0o600);
    try { await file.writeFile(JSON.stringify(value, null, 2) + "\n"); await file.sync(); }
    finally { await file.close(); }
    // Publish a complete file atomically, without replacing an existing marker.
    await link(temporary, path);
    await sync(dirname(path));
  } finally { await rm(temporary, { force: true }); }
}
async function checkedDatabase(source, memory = false) {
  const info = await lstat(source);
  if (!info.isFile()) throw new Error(`History must be a regular file: ${source}`);
  const database = new DatabaseSync(source, { readOnly: true });
  try {
    const tables = database.prepare("SELECT name FROM sqlite_master WHERE type='table'").all().map(table => table.name);
    const required = memory ? ["messages", "nodes", "turns", "meta"] : ["conversations", "entries", "tasks", "durable_schema"];
    if (required.some(name => !tables.includes(name))) throw new Error(`Invalid ${memory ? "memory" : "conversation"} database.`);
    if (!memory && database.prepare("SELECT version FROM durable_schema WHERE singleton = 1").get()?.version !== CURRENT_SQLITE_SCHEMA_VERSION) {
      throw new Error("Unsupported Pi Durable SQLite schema version.");
    }
    const integrity = database.prepare("PRAGMA quick_check").all();
    if (integrity.length !== 1 || Object.values(integrity[0])[0] !== "ok") throw new Error("SQLite integrity check failed.");
    return database;
  } catch (error) { database.close(); throw error; }
}
async function snapshot(source, destination, memory = false) {
  const database = await checkedDatabase(source, memory);
  try { await backup(database, destination); }
  finally { database.close(); }
  await chmod(destination, 0o600);
  await sync(destination);
}

export async function exportSession(config, destination) {
  destination = resolve(destination);
  const release = await acquireStorageOwnership(config.storagePath, [config.memoryPath]);
  let created = false;
  try {
    await assertNoPendingImport(config);
    await mkdir(destination, { mode: 0o700 }); // exclusive: never replace a bundle
    created = true;
    const sources = [config.storagePath, config.memoryPath];
    const files = {};
    for (let i = 0; i < FILES.length; i++) {
      const path = join(destination, FILES[i]);
      await snapshot(sources[i], path, i === 1);
      files[FILES[i]] = digest(await readFile(path));
    }
    // Manifest is the completion marker; a partial export cannot be imported.
    await writeDurable(join(destination, "manifest.json"), {
      format: FORMAT, version: VERSION, piDurable: "1.0.0", sessionId: config.sessionId,
      workspace: config.cwd, createdAt: new Date().toISOString(), files,
    });
    await sync(dirname(destination));
    return destination;
  } catch (error) {
    if (created) await rm(destination, { recursive: true, force: true });
    throw error;
  } finally { release(); }
}

async function validateBundle(source) {
  const manifest = JSON.parse(await readFile(join(source, "manifest.json"), "utf8"));
  if (manifest.format !== FORMAT || manifest.version !== VERSION || manifest.piDurable !== "1.0.0") {
    throw new Error("Unsupported durable history bundle format or Pi Durable version.");
  }
  for (const name of FILES) {
    if (typeof manifest.files?.[name] !== "string" || digest(await readFile(join(source, name))) !== manifest.files[name]) {
      throw new Error(`History checksum mismatch: ${name}`);
    }
  }
  return manifest;
}

// A marker prevents either host from opening a physically half-published pair.
// Immutable staged copies remain until publication completes, so recovery can
// roll forward explicitly after a process crash, without deleting history.
export async function importSession(config, source, { afterPublish } = {}) {
  source = resolve(source);
  const manifest = await validateBundle(source);
  const release = await acquireStorageOwnership(config.storagePath, [config.memoryPath]);
  let stage;
  try {
    await assertNoPendingImport(config);
    for (const path of [config.storagePath, config.memoryPath]) {
      if (await exists(path)) throw new Error("Destination already contains history. Nothing was overwritten.");
    }
    stage = await mkdtemp(join(dirname(config.storagePath), ".history-import-"));
    await chmod(stage, 0o700);
    const entries = [];
    for (let i = 0; i < FILES.length; i++) {
      const path = join(stage, FILES[i]);
      // Bundle files are immutable standalone snapshots, not live databases.
      // Verify the exact copies we will publish, rather than only the source.
      await copyFile(join(source, FILES[i]), path, constants.COPYFILE_EXCL);
      await chmod(path, 0o600);
      const sha256 = digest(await readFile(path));
      if (sha256 !== manifest.files[FILES[i]]) throw new Error(`History checksum mismatch: ${FILES[i]}`);
      (await checkedDatabase(path, i === 1)).close();
      await sync(path);
      entries.push({ staged: path, target: i === 0 ? config.storagePath : config.memoryPath,
        sha256 });
    }
    await sync(stage);
    await writeDurable(`${config.storagePath}.importing.json`, { version: VERSION, stage, entries });
    for (let i = 0; i < entries.length; i++) {
      await link(entries[i].staged, entries[i].target);
      await sync(dirname(entries[i].target));
      await afterPublish?.(i); // test seam: an interrupted publication remains recoverable
    }
    await finish(config, stage);
    return manifest;
  } finally {
    // A marker may exist even when its fsync failed. Retain staged history in
    // that case too; never leave a marker pointing at copies we removed.
    if (stage && !await exists(`${config.storagePath}.importing.json`)) await rm(stage, { recursive: true, force: true });
    release();
  }
}

async function finish(config, stage) {
  await rm(`${config.storagePath}.importing.json`);
  await sync(dirname(config.storagePath));
  await rm(stage, { recursive: true, force: true });
}

export async function recoverImport(config) {
  const release = await acquireStorageOwnership(config.storagePath, [config.memoryPath]);
  try {
    const marker = JSON.parse(await readFile(`${config.storagePath}.importing.json`, "utf8"));
    const parent = dirname(config.storagePath);
    if (marker.version !== VERSION || typeof marker.stage !== "string"
      || dirname(marker.stage) !== parent || !marker.stage.startsWith(join(parent, ".history-import-"))
      || marker.entries?.length !== 2) throw new Error("Invalid import recovery marker.");
    const targets = [config.storagePath, config.memoryPath];
    // Validate every retained/published copy before any mutation.
    for (let i = 0; i < targets.length; i++) {
      const entry = marker.entries[i];
      if (entry.target !== targets[i] || entry.staged !== join(marker.stage, FILES[i])
        || digest(await readFile(entry.staged)) !== entry.sha256
        || (await exists(entry.target) && digest(await readFile(entry.target)) !== entry.sha256)) {
        throw new Error("Import recovery checksum or path mismatch; history retained.");
      }
    }
    for (const entry of marker.entries) {
      if (!await exists(entry.target)) await link(entry.staged, entry.target);
      await sync(dirname(entry.target));
    }
    await finish(config, marker.stage);
  } finally { release(); }
}
