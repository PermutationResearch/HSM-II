import { randomBytes } from "node:crypto";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, lstatSync, realpathSync } from "node:fs";
import { get } from "node:http";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join } from "node:path";
import { setTimeout as pause } from "node:timers/promises";
import { digest, routePath, scope, snapshot } from "./snapshot.mjs";

const host = "127.0.0.1";

// No redirects, proxies, resolver, cookies, authorization or environment-based fetch settings.
function request(port, path, accept, limit = 1024 * 1024) {
  return new Promise((resolve, reject) => {
    const req = get(
      {
        host,
        port,
        path,
        agent: false,
        headers: { Accept: accept },
        signal: AbortSignal.timeout(3000),
      },
      (response) => {
        response.on("error", reject);
        if (
          response.statusCode !== 200 ||
          response.headers["content-type"]?.split(";")[0] !== accept
        ) {
          response.destroy();
          reject(new Error("Unexpected Blood Web response"));
          return;
        }
        let length = 0;
        const chunks = [];
        response.on("data", (chunk) => {
          length += chunk.length;
          if (length > limit)
            return response.destroy(new Error("Knowledge response exceeds size limit"));
          chunks.push(chunk);
        });
        response.on("end", () => resolve(Buffer.concat(chunks)));
      },
    );
    req.on("error", reject);
  });
}

export async function readPage(url, dir, route = "/") {
  const match = /^http:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/([a-f0-9]{32})\/?$/.exec(url);
  if (!match || Number(match[1]) > 65535)
    throw new Error("Expected BLOOD_KNOWLEDGE_URL from the local server");
  routePath(route);
  const [, port, key] = match;
  const catalog = JSON.parse(await request(port, "/" + key + "/snapshot.json", "application/json"));
  let folder = realpathSync.native(dir);
  if (!lstatSync(folder).isDirectory()) throw new Error("Expected a workspace directory");
  while (!catalog.workspaces.includes(scope(key, folder))) {
    if (lstatSync(join(folder, ".git"), { throwIfNoEntry: false }) || dirname(folder) === folder) {
      throw new Error("Knowledge snapshot belongs to a different project");
    }
    folder = dirname(folder);
  }
  if (!Object.hasOwn(catalog.pages, route)) throw new Error("Page is not in the selected snapshot");
  const bytes = await request(port, "/" + key + route, "text/markdown");
  if (digest(bytes) !== catalog.pages[route])
    throw new Error("Knowledge page differs from selected snapshot");
  return bytes;
}

async function freePort() {
  const probe = createServer();
  await new Promise((resolve, reject) => probe.once("error", reject).listen(0, host, resolve));
  const { port } = probe.address();
  await new Promise((resolve) => probe.close(resolve));
  return port;
}

export async function serve(options, ready) {
  const { webBin } = options;
  if (!webBin || !isAbsolute(webBin))
    throw new Error("Select an absolute --web-bin path to Blood Web");
  const port = options.port === undefined ? await freePort() : Number(options.port);
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error("Invalid local port");
  const key = randomBytes(16).toString("hex");
  const abort = new AbortController();
  const stop = () => abort.abort();
  const signals = ["SIGINT", "SIGTERM", "SIGHUP"];
  options.signal?.throwIfAborted();
  options.signal?.addEventListener("abort", stop, { once: true });
  for (const signal of signals) process.on(signal, stop);
  try {
    if (options.watchChanges) {
      const { serveCache } = await import("./cache.mjs");
      // Never expose a route to the immutable originals through the public
      // capability. All links and manifest scopes still use the public key.
      const privateKey = randomBytes(16).toString("hex");
      return await serveCache(options, key, port, ready, abort.signal, async (revision) =>
        launch(options, privateKey, await freePort(), revision, abort.signal),
      );
    }
    const server = await launch(options, key, port, undefined, abort.signal);
    try {
      ready(server.url);
      if (!(await server.ended)) throw new Error("Blood Web exited unexpectedly");
    } finally {
      await server.close();
    }
  } finally {
    options.signal?.removeEventListener("abort", stop);
    for (const signal of signals) process.off(signal, stop);
  }
}

async function launch(options, key, port, revision, signal) {
  signal.throwIfAborted();
  const dir = mkdtempSync(join(tmpdir(), "blood-knowledge-"));
  let child;
  let ended;
  const stop = () => child?.kill("SIGTERM");
  const close = async () => {
    signal.removeEventListener("abort", stop);
    if (child?.pid && child.exitCode === null && !child.signalCode) stop();
    await ended;
  };
  try {
    const expected = snapshot(dir, key, options, revision);
    child = spawn(options.webBin, ["serve", dir], {
      cwd: "/",
      stdio: ["ignore", "ignore", "inherit"],
      env: { PORT: String(port), PATH: "/usr/bin:/bin", BLOOD_WEB_PUBLIC: "0" },
    });
    ended = new Promise((resolve) => {
      child.once("error", () => resolve(false));
      child.once("exit", (code) => resolve(code === 0 || child.killed));
    });
    signal.addEventListener("abort", stop, { once: true });
    // Confirm the actual server loaded this snapshot, including Markdown negotiation.
    const url = "http://" + host + ":" + port + "/" + key;
    for (let tries = 0; ; tries++) {
      signal.throwIfAborted();
      if (child.exitCode !== null || child.signalCode || !child.pid)
        throw new Error("Blood Web did not start");
      try {
        const actual = await request(port, "/" + key + "/snapshot.json", "application/json");
        if (actual.toString() !== expected) throw new Error("Unexpected knowledge server");
        if (revision) {
          const index = await request(port, "/" + key + "/", "text/markdown");
          if (digest(index) !== revision.routes.get("/").hash)
            throw new Error("Unexpected knowledge index");
        } else {
          await readPage(url, options.root);
        }
        break;
      } catch (error) {
        if (error.code !== "ECONNREFUSED" || tries >= 100) throw error;
        await pause(Math.min(50, 2 ** (tries + 1)));
      }
    }
    // Folder mode loads all bodies before listening.
    return {
      url,
      ended,
      close,
      pid: child.pid,
      read: (path, type) => request(port, "/" + key + path, type, 12 * 1024 * 1024),
    };
  } catch (error) {
    await close();
    throw error;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
