#!/usr/bin/env node

import { createHash } from "node:crypto";
import { createServer } from "node:http";
import { lstat, mkdir, open, readFile, readdir, realpath } from "node:fs/promises";
import { isAbsolute, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const LOOPBACK_HOSTS = new Set(["127.0.0.1", "::1"]);
const MAX_REQUEST_BYTES = 64 * 1024;
const OPERATION_ID = /^[A-Za-z0-9._:-]{1,160}$/u;

function sha256(bytes) {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

async function syncDirectory(path) {
  const handle = await open(path, "r");
  try { await handle.sync(); } finally { await handle.close(); }
}

async function durableAppend(path, line) {
  const handle = await open(path, "a", 0o600);
  try {
    await handle.writeFile(line);
    await handle.sync();
  } finally {
    await handle.close();
  }
}

async function durableCreate(path, bytes, parent) {
  const handle = await open(path, "wx", 0o600);
  try {
    await handle.writeFile(bytes);
    await handle.sync();
  } finally {
    await handle.close();
  }
  await syncDirectory(parent);
}

async function readBody(request) {
  const chunks = [];
  let size = 0;
  for await (const chunk of request) {
    size += chunk.length;
    if (size > MAX_REQUEST_BYTES) throw Object.assign(new Error("request body too large"), { statusCode: 413 });
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

function sendJson(response, statusCode, value) {
  const bytes = Buffer.from(`${JSON.stringify(value)}\n`);
  response.writeHead(statusCode, {
    "content-type": "application/json",
    "content-length": bytes.length,
    "cache-control": "no-store",
  });
  response.end(bytes);
}

async function validateStorageRoot(storageRoot) {
  if (!storageRoot || typeof storageRoot !== "string" || !isAbsolute(storageRoot)) {
    throw new Error("an explicit absolute storage root is required");
  }
  const entry = await lstat(storageRoot);
  if (!entry.isDirectory() || entry.isSymbolicLink()) throw new Error("storage root must be a real directory");
  if ((entry.mode & 0o077) !== 0) throw new Error("storage root must be private (mode 0700 or stricter)");
  return realpath(storageRoot);
}

async function loadState(recordsRoot, attemptsPath) {
  const byOperation = new Map();
  const byIdempotencyKey = new Map();
  for (const name of await readdir(recordsRoot)) {
    if (!name.endsWith(".json")) continue;
    const record = JSON.parse(await readFile(join(recordsRoot, name), "utf8"));
    if (!OPERATION_ID.test(record.operation_id) || record.state !== "accepted" || record.effect_count !== 1) {
      throw new Error(`invalid durable assignment record: ${name}`);
    }
    if (byOperation.has(record.operation_id) || byIdempotencyKey.has(record.idempotency_key_digest)) {
      throw new Error("duplicate durable assignment identity");
    }
    byOperation.set(record.operation_id, record);
    byIdempotencyKey.set(record.idempotency_key_digest, record);
  }
  let attempts = 0;
  try {
    const lines = (await readFile(attemptsPath, "utf8")).split("\n").filter(Boolean);
    for (const line of lines) {
      const attempt = JSON.parse(line);
      if (!attempt.operation_id || !attempt.request_digest) throw new Error("invalid attempt record");
    }
    attempts = lines.length;
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  return { byOperation, byIdempotencyKey, attempts };
}

function publicRecord(record) {
  return {
    operation_id: record.operation_id,
    idempotency_key_digest: record.idempotency_key_digest,
    request_digest: record.request_digest,
    state: record.state,
    accepted_at: record.accepted_at,
    effect_count: record.effect_count,
  };
}

export async function startGovernedContractorSink({
  host = "127.0.0.1",
  port = 0,
  storageRoot,
  controlToken,
} = {}) {
  if (!LOOPBACK_HOSTS.has(host)) throw new Error("contractor sink must bind to a numeric loopback address");
  if (!Number.isInteger(port) || port < 0 || port > 65535) throw new Error("port must be an integer from 0 through 65535");
  const root = await validateStorageRoot(storageRoot);
  const recordsRoot = join(root, "records");
  await mkdir(recordsRoot, { recursive: true, mode: 0o700 });
  const recordsStat = await lstat(recordsRoot);
  if ((recordsStat.mode & 0o077) !== 0) throw new Error("records directory must be private");
  const attemptsPath = join(root, "attempts.ndjson");
  const state = await loadState(recordsRoot, attemptsPath);
  let mutationQueue = Promise.resolve();
  let closed = false;

  const server = createServer(async (request, response) => {
    try {
      const url = new URL(request.url || "/", `http://${host}`);
      if (request.method === "GET" && url.pathname === "/state") {
        const assignments = [...state.byOperation.values()].map(publicRecord)
          .sort((left, right) => left.operation_id.localeCompare(right.operation_id));
        return sendJson(response, 200, {
          authority: "synthetic_contractor_sink",
          totals: { attempts: state.attempts, effects: assignments.length },
          assignments,
        });
      }
      if (request.method === "GET" && url.pathname.startsWith("/assignments/")) {
        const operationId = decodeURIComponent(url.pathname.slice("/assignments/".length));
        const record = state.byOperation.get(operationId);
        return record
          ? sendJson(response, 200, publicRecord(record))
          : sendJson(response, 404, { code: "assignment_absent", operation_id: operationId });
      }
      if (request.method !== "POST" || url.pathname !== "/assignments") {
        return sendJson(response, 404, { code: "not_found" });
      }
      if (!/^application\/json(?:;|$)/iu.test(request.headers["content-type"] || "")) {
        return sendJson(response, 415, { code: "json_required" });
      }
      const raw = await readBody(request);
      const task = async () => {
        let body;
        try { body = JSON.parse(raw); }
        catch { return sendJson(response, 400, { code: "invalid_json" }); }
        if (!body || !OPERATION_ID.test(body.operation_id || "") || typeof body.idempotency_key !== "string" || body.idempotency_key.length === 0) {
          return sendJson(response, 400, { code: "invalid_assignment_identity" });
        }
        const requestDigest = sha256(raw);
        const idempotencyKeyDigest = sha256(body.idempotency_key);
        await durableAppend(attemptsPath, `${JSON.stringify({
          operation_id: body.operation_id,
          idempotency_key_digest: idempotencyKeyDigest,
          request_digest: requestDigest,
          attempted_at: new Date().toISOString(),
        })}\n`);
        state.attempts += 1;

        const control = request.headers["x-governed-sink-control"];
        if (control) {
          if (!controlToken || request.headers["x-governed-sink-control-token"] !== controlToken) {
            return sendJson(response, 403, { code: "test_control_refused" });
          }
          if (!new Set(["accept_then_drop", "drop_before_acceptance"]).has(control)) {
            return sendJson(response, 400, { code: "unknown_test_control" });
          }
          if (control === "drop_before_acceptance") {
            response.socket?.destroy();
            return;
          }
        }

        const operationRecord = state.byOperation.get(body.operation_id);
        const keyRecord = state.byIdempotencyKey.get(idempotencyKeyDigest);
        const existing = operationRecord || keyRecord;
        if (existing) {
          const identical = existing.operation_id === body.operation_id
            && existing.idempotency_key_digest === idempotencyKeyDigest
            && existing.request_digest === requestDigest;
          if (!identical) return sendJson(response, 409, { code: "idempotency_conflict" });
          if (control === "accept_then_drop") {
            response.socket?.destroy();
            return;
          }
          return sendJson(response, 200, { ...publicRecord(existing), replayed: true });
        }

        const record = {
          operation_id: body.operation_id,
          idempotency_key_digest: idempotencyKeyDigest,
          request_digest: requestDigest,
          state: "accepted",
          accepted_at: new Date().toISOString(),
          effect_count: 1,
        };
        const recordPath = join(recordsRoot, `${createHash("sha256").update(body.operation_id).digest("hex")}.json`);
        await durableCreate(recordPath, `${JSON.stringify(record, null, 2)}\n`, recordsRoot);
        state.byOperation.set(record.operation_id, record);
        state.byIdempotencyKey.set(record.idempotency_key_digest, record);
        if (control === "accept_then_drop") {
          response.socket?.destroy();
          return;
        }
        return sendJson(response, 201, { ...publicRecord(record), replayed: false });
      };
      mutationQueue = mutationQueue.then(task, task);
      await mutationQueue;
    } catch (error) {
      if (response.destroyed) return;
      sendJson(response, error.statusCode || 500, {
        code: error.statusCode ? "request_refused" : "sink_internal_error",
      });
    }
  });

  await new Promise((resolveListen, rejectListen) => {
    server.once("error", rejectListen);
    server.listen(port, host, () => {
      server.off("error", rejectListen);
      resolveListen();
    });
  });
  const address = server.address();
  const renderedHost = host.includes(":") ? `[${host}]` : host;
  return {
    baseUrl: `http://${renderedHost}:${address.port}`,
    storageRoot: root,
    close: async () => {
      if (closed) return;
      closed = true;
      await new Promise((resolveClose, rejectClose) => server.close((error) => error ? rejectClose(error) : resolveClose()));
    },
  };
}

function argument(args, name) {
  const index = args.indexOf(name);
  if (index < 0 || index + 1 >= args.length) throw new Error(`${name} is required`);
  return args[index + 1];
}

async function main(args) {
  const host = argument(args, "--host");
  const port = Number(argument(args, "--port"));
  const storageRoot = argument(args, "--storage-root");
  const controlToken = process.env.HSM_GOVERNED_SINK_CONTROL_TOKEN;
  const sink = await startGovernedContractorSink({ host, port, storageRoot, controlToken });
  process.stdout.write(`${JSON.stringify({ base_url: sink.baseUrl, storage_root: sink.storageRoot })}\n`);
  const stop = async () => {
    await sink.close();
    process.exitCode = 0;
  };
  process.once("SIGINT", stop);
  process.once("SIGTERM", stop);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  });
}

