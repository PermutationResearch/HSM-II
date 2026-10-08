import { createHash, randomUUID } from "node:crypto";
import { execFileSync } from "node:child_process";
import { chmod, link, lstat, mkdir, realpath, rm, stat } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { backup, DatabaseSync } from "node:sqlite";

async function exists(path) {
  try { await stat(path); return true; }
  catch (error) { if (error.code === "ENOENT") return false; throw error; }
}

function expandPath(path, home, cwd) {
  if (path === "~") return home;
  return resolve(cwd, path.startsWith("~/") ? join(home, path.slice(2)) : path);
}

// The common Git directory is shared by linked worktrees. A session ID can
// also be supplied explicitly to reopen history after moving the repository.
export async function resolveSessionStorage(env = process.env, launchCwd = process.cwd()) {
  const home = homedir();
  const cwd = await realpath(expandPath(env.COMPANYOS_CWD || launchCwd, home, launchCwd));
  let workspaceIdentity = cwd;
  let kind = "directory";
  try {
    const common = execFileSync("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"],
      { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
    workspaceIdentity = await realpath(common);
    kind = "repo";
  } catch { /* A non-Git workspace still retains history outside its directory. */ }
  const automaticId = `${kind}-${createHash("sha256").update(workspaceIdentity).digest("hex").slice(0, 24)}`;
  const sessionId = env.COMPANYOS_SESSION || automaticId;
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,79}$/.test(sessionId)) {
    throw new Error("COMPANYOS_SESSION must be 1–80 letters, digits, dots, underscores or hyphens, starting with a letter or digit.");
  }
  const dataHome = expandPath(env.COMPANYOS_DATA_HOME || join(home, ".hsmii", "company-os"), home, launchCwd);
  if (env.COMPANYOS_DATA_HOME && !isAbsolute(env.COMPANYOS_DATA_HOME) && !env.COMPANYOS_DATA_HOME.startsWith("~/")) {
    throw new Error("COMPANYOS_DATA_HOME must be an absolute path outside disposable worktrees.");
  }
  const explicitStorage = Boolean(env.COMPANYOS_STORAGE);
  const storagePath = explicitStorage
    ? expandPath(env.COMPANYOS_STORAGE, home, launchCwd)
    : join(dataHome, "pi-durable", "sessions", sessionId, "companyos.sqlite");
  if (env.COMPANYOS_STORAGE === ":memory:") throw new Error("Durable chat requires file-backed storage.");
  // The summary-tree memory sits beside the conversation and shares its ownership lock.
  const memoryPath = storagePath.replace(/\.sqlite$/, "") + ".memory.sqlite";
  return { cwd, sessionId, storagePath, memoryPath, explicitStorage,
    legacyPaths: [...new Set([join(launchCwd, "companyos.sqlite"), join(cwd, "companyos.sqlite")])]
      .filter(path => path !== storagePath) };
}

// A separate SQLite transaction provides process ownership. OS locks release
// on crash, so recovery needs no stale PID file deletion or timeout guessing.
export async function acquireStorageOwnership(storagePath, companions = []) {
  await mkdir(dirname(storagePath), { recursive: true, mode: 0o700 });
  const path = `${storagePath}.owner.sqlite`;
  for (const file of [storagePath, path, ...companions]) {
    try {
      const info = await lstat(file);
      if (!info.isFile()) throw new Error(`Durable session storage must be a regular file, not a symlink: ${file}`);
    } catch (error) { if (error.code !== "ENOENT") throw error; }
  }
  const owner = new DatabaseSync(path, { timeout: 0 });
  try {
    await chmod(path, 0o600);
    owner.exec("BEGIN EXCLUSIVE");
  } catch (cause) {
    owner.close();
    throw new Error(`Another process owns durable session ${storagePath}. Close it before reopening this session.`, { cause });
  }
  return () => { owner.exec("ROLLBACK"); owner.close(); };
}

export async function prepareSessionStorage(config, warn = console.error) {
  const legacy = [];
  for (const path of config.legacyPaths) if (await exists(path)) legacy.push(path);
  if (!config.explicitStorage && legacy.length) {
    const guidance = `Existing checkout-local history: ${legacy.join(", ")}. Import with node main.mjs --import-storage PATH; the source is retained.`;
    if (!await exists(config.storagePath)) throw new Error(guidance);
    warn(`companyos: ${guidance} Choose a separate COMPANYOS_SESSION if the destination already contains history.`);
  }
  const release = await acquireStorageOwnership(config.storagePath, config.memoryPath ? [config.memoryPath] : []);
  try {
    await assertNoPendingImport(config);
    if (config.memoryPath && !await exists(config.storagePath) && await exists(config.memoryPath)) {
      throw new Error("OptChat memory exists without its conversation database. Restore the complete session before opening; history retained.");
    }
    return release;
  }
  catch (error) { release(); throw error; }
}

export async function assertNoPendingImport(config) {
  if (await exists(`${config.storagePath}.importing.json`)) {
    throw new Error("Durable history import is incomplete. Run node main.mjs --recover-import before opening this session. History retained.");
  }
}

// SQLite backup includes committed WAL contents. Publish without overwriting
// an existing destination, and never rename/delete the source or its sidecars.
export async function importSessionStorage(config, sourcePath) {
  const source = await realpath(resolve(sourcePath));
  if (source === config.storagePath) throw new Error("Source and destination storage are the same.");
  const release = await acquireStorageOwnership(config.storagePath);
  const temporary = join(dirname(config.storagePath), `.import-${randomUUID()}.sqlite`);
  let database;
  try {
    await assertNoPendingImport(config);
    if (await exists(config.storagePath)) throw new Error("Destination already contains history; select a new COMPANYOS_SESSION or COMPANYOS_STORAGE. Nothing was overwritten.");
    database = new DatabaseSync(source, { readOnly: true });
    // Bound import to the pinned Pi Durable schema, rather than silently
    // accepting an unrelated SQLite database as a recovered conversation.
    const tables = database.prepare("SELECT name FROM sqlite_master WHERE type='table'").all();
    if (!tables.some(table => table.name === "conversations")) throw new Error("Source is not a Pi Durable conversation database.");
    await backup(database, temporary);
    await chmod(temporary, 0o600);
    await link(temporary, config.storagePath);
  } finally {
    database?.close();
    try { await rm(temporary, { force: true }); }
    finally { release(); }
  }
}
