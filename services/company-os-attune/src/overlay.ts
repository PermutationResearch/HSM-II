/**
 * Native-host adaptation: hosts that are not Chromium (the ChatGPT/Codex desktop app is a
 * native Swift bundle — Sparkle updater, no Electron Framework) expose no DevTools endpoint,
 * so there is nothing for the CDP session to attach to and never will be.
 *
 * Instead of injecting INTO the host renderer, the overlay floats a small always-on-top
 * native panel (AppKit `NSPanel` + `WKWebView`, see overlay/OverlayHost.swift) OVER it. The
 * panel's page is served from a loopback HTTP server owned by this sidecar and runs the very
 * same pieces the CDP path runs:
 *
 *   - the same attunement directory (style.css / main.js, loaded via `loadAttunement`),
 *   - the same page runtime (`buildBootstrap` / `wrapAttunementSource`, verbatim),
 *   - the same read-only allowlist (`CompanyOsReadBridge.handle`).
 *
 * Only the transport differs: where the CDP session installs `window[BINDING]` via
 * `Runtime.addBinding` and settles replies with `Runtime.evaluate`, the overlay page defines
 * `window[BINDING]` as a POST to this server and settles from the response body. The page
 * still never holds a credential — the bearer stays in this process, and the endpoint answers
 * only the fixed query set, under an unguessable per-session path, bound to loopback.
 */

import { spawn, type ChildProcess } from "node:child_process";
import { randomBytes } from "node:crypto";
import { watch, type FSWatcher } from "node:fs";
import { mkdir, stat } from "node:fs/promises";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import path from "node:path";
import { BRIDGE_BINDING_NAME, CompanyOsReadBridge, type BridgeRequest } from "./bridge.js";
import { buildBootstrap, wrapAttunementSource } from "./bootstrap.js";
import { loadAttunement, type LoadedAttunement } from "./manifest.js";

const MAX_BRIDGE_BODY_BYTES = 64 * 1024;
const RELOAD_POLL_MS = 1_000;

/** The page served into the overlay panel. Same runtime as the CDP path, different transport. */
export function buildOverlayPage(attunement: LoadedAttunement, basePath: string, revision: number): string {
  const { name } = attunement.manifest;
  const transport = `(() => {
  const BASE = ${JSON.stringify(basePath)};
  window[${JSON.stringify(BRIDGE_BINDING_NAME)}] = (payload) => {
    fetch(BASE + "/bridge", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: payload,
    })
      .then((response) => response.json())
      .then((reply) => window.__attune.bridge.settle(reply.callId, reply.ok, reply.ok ? reply.data : reply.error))
      .catch((error) => {
        try {
          window.__attune.bridge.settle(JSON.parse(payload).callId, false, String(error));
        } catch { /* unparseable payload settles by timeout */ }
      });
  };
  let lastRevision = ${JSON.stringify(revision)};
  setInterval(() => {
    fetch(BASE + "/rev")
      .then((response) => response.json())
      .then((body) => {
        if (typeof body.rev === "number" && body.rev !== lastRevision) window.location.reload();
      })
      .catch(() => { /* sidecar restarting; keep polling */ });
  }, ${RELOAD_POLL_MS});
})();`;

  const applyStyle = attunement.css.trim()
    ? `window.__attune.setStyle(${JSON.stringify(name)}, ${JSON.stringify(attunement.css)});`
    : "";
  const applyScript = attunement.js.trim() ? wrapAttunementSource(name, attunement.js) : "";

  return `<!doctype html>
<html>
<head>
<meta charset="utf-8">
<title>Company OS — ${name}</title>
<style>
  html, body { margin: 0; height: 100%; background: rgba(18, 18, 22, 0.97); }
  .overlay-hint { position: fixed; inset: auto auto 10px 12px; font: 11px -apple-system, sans-serif;
    color: rgba(235, 235, 245, 0.35); pointer-events: none; }
</style>
</head>
<body>
<div class="overlay-hint">company-os-attune overlay — edits to the attunement re-apply live</div>
<script>
// Attunements can adapt to running in the sidecar's own window (vs injected into a host
// app) by checking this flag — e.g. the kanban starts open and fills the panel here.
document.documentElement.dataset.attuneHost = "overlay";
${buildBootstrap(BRIDGE_BINDING_NAME)};
${transport}
${applyStyle}
${applyScript}
</script>
</body>
</html>`;
}

export interface OverlayServerOptions {
  attunementDirectory: string;
  bridge: CompanyOsReadBridge;
  /** 0 (default) picks an ephemeral loopback port. */
  port?: number;
  watchFiles?: boolean;
  logger?: (message: string) => void;
  /** Test hook; defaults to a random URL-safe token. */
  token?: string;
}

export class OverlayServer {
  private server?: Server;
  private watcher?: FSWatcher;
  private revision = 1;
  private revisionTimer?: NodeJS.Timeout;
  readonly token: string;

  constructor(private readonly options: OverlayServerOptions) {
    this.token = options.token ?? randomBytes(16).toString("hex");
  }

  private log(message: string): void {
    (this.options.logger ?? ((line: string) => console.log(line)))(message);
  }

  get basePath(): string {
    return `/t/${this.token}`;
  }

  /** Loopback URL of the overlay page; only valid after start(). */
  get url(): string {
    const address = this.server?.address() as AddressInfo | null | undefined;
    if (!address) throw new Error("overlay server is not started");
    return `http://127.0.0.1:${address.port}${this.basePath}/`;
  }

  async start(): Promise<void> {
    // Fail fast on a broken attunement before opening the port.
    await loadAttunement(this.options.attunementDirectory);
    const server = createServer((request, response) => void this.route(request, response));
    this.server = server;
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(this.options.port ?? 0, "127.0.0.1", resolve);
    });
    if (this.options.watchFiles !== false) this.startWatching();
    this.log(`overlay page at ${this.url}`);
  }

  async stop(): Promise<void> {
    if (this.revisionTimer) clearTimeout(this.revisionTimer);
    this.watcher?.close();
    const server = this.server;
    this.server = undefined;
    if (server) await new Promise<void>((resolve) => server.close(() => resolve()));
  }

  private startWatching(): void {
    // Attunement assets are flat inside their directory, so one directory watch covers the
    // manifest and any file it names — including files added after start.
    try {
      this.watcher = watch(this.options.attunementDirectory, () => {
        if (this.revisionTimer) clearTimeout(this.revisionTimer);
        this.revisionTimer = setTimeout(() => {
          this.revision += 1;
          this.log(`attunement changed — overlay reloads (rev ${this.revision})`);
        }, 150);
      });
      this.log("watching attunement directory — save to re-apply");
    } catch {
      this.log(`could not watch ${this.options.attunementDirectory}`);
    }
  }

  private async route(request: IncomingMessage, response: ServerResponse): Promise<void> {
    const url = new URL(request.url ?? "/", "http://127.0.0.1");
    if (!url.pathname.startsWith(`${this.basePath}/`) && url.pathname !== this.basePath) {
      response.writeHead(404, { "content-type": "text/plain" }).end("not found");
      return;
    }
    const route = url.pathname.slice(this.basePath.length) || "/";
    try {
      if (request.method === "GET" && route === "/") {
        const attunement = await loadAttunement(this.options.attunementDirectory);
        response
          .writeHead(200, { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" })
          .end(buildOverlayPage(attunement, this.basePath, this.revision));
        return;
      }
      if (request.method === "GET" && route === "/rev") {
        response
          .writeHead(200, { "content-type": "application/json", "cache-control": "no-store" })
          .end(JSON.stringify({ rev: this.revision }));
        return;
      }
      if (request.method === "POST" && route === "/bridge") {
        const body = await readBody(request, MAX_BRIDGE_BODY_BYTES);
        if (body === undefined) {
          response.writeHead(413, { "content-type": "text/plain" }).end("payload too large");
          return;
        }
        let parsed: BridgeRequest;
        try {
          parsed = JSON.parse(body) as BridgeRequest;
        } catch {
          response.writeHead(400, { "content-type": "text/plain" }).end("invalid JSON");
          return;
        }
        if (!parsed?.callId || typeof parsed.query !== "string") {
          response.writeHead(400, { "content-type": "text/plain" }).end("callId and query are required");
          return;
        }
        const reply = await this.options.bridge.handle(parsed);
        response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(reply));
        return;
      }
      response.writeHead(404, { "content-type": "text/plain" }).end("not found");
    } catch (error) {
      response
        .writeHead(500, { "content-type": "text/plain" })
        .end(error instanceof Error ? error.message : String(error));
    }
  }
}

function readBody(request: IncomingMessage, limit: number): Promise<string | undefined> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    let size = 0;
    request.on("data", (chunk: Buffer) => {
      size += chunk.length;
      if (size > limit) {
        request.removeAllListeners("data");
        request.removeAllListeners("end");
        resolve(undefined);
        return;
      }
      chunks.push(chunk);
    });
    request.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    request.on("error", reject);
  });
}

const PACKAGE_ROOT = path.resolve(import.meta.dirname, "..");
const OVERLAY_SOURCE = path.join(PACKAGE_ROOT, "overlay", "OverlayHost.swift");
const OVERLAY_BINARY = path.join(PACKAGE_ROOT, "overlay", ".build", "OverlayHost");

async function mtimeOf(candidate: string): Promise<number | undefined> {
  try {
    return (await stat(candidate)).mtimeMs;
  } catch {
    return undefined;
  }
}

/** Compile the AppKit host on first use (and after edits); cache the binary beside it. */
export async function ensureOverlayHostBinary(logger?: (message: string) => void): Promise<string> {
  const sourceMtime = await mtimeOf(OVERLAY_SOURCE);
  if (sourceMtime === undefined) {
    throw new Error(`overlay host source not found at ${OVERLAY_SOURCE}`);
  }
  const binaryMtime = await mtimeOf(OVERLAY_BINARY);
  if (binaryMtime !== undefined && binaryMtime > sourceMtime) return OVERLAY_BINARY;

  logger?.("compiling native overlay host (first run only)…");
  await mkdir(path.dirname(OVERLAY_BINARY), { recursive: true });
  await new Promise<void>((resolve, reject) => {
    const compiler = spawn("xcrun", ["swiftc", "-O", "-o", OVERLAY_BINARY, OVERLAY_SOURCE], {
      stdio: ["ignore", "inherit", "inherit"],
    });
    compiler.on("error", reject);
    compiler.on("exit", (code) => {
      if (code === 0) resolve();
      else reject(new Error(`swiftc exited with code ${code} — is the Xcode Command Line Tools SDK installed?`));
    });
  });
  return OVERLAY_BINARY;
}

/**
 * Launch the floating panel. The child holds our pipe as stdin and quits on EOF, so the
 * panel can never outlive the sidecar even if the kill signal is lost.
 */
export async function launchOverlayHost(
  overlayUrl: string,
  title: string,
  logger?: (message: string) => void,
): Promise<ChildProcess> {
  const binary = await ensureOverlayHostBinary(logger);
  const child = spawn(binary, ["--url", overlayUrl, "--title", title], {
    stdio: ["pipe", "ignore", "inherit"],
  });
  await new Promise<void>((resolve, reject) => {
    const onSpawn = () => {
      child.off("error", onError);
      resolve();
    };
    const onError = (error: Error) => {
      child.off("spawn", onSpawn);
      reject(error);
    };
    child.once("spawn", onSpawn);
    child.once("error", onError);
  });
  return child;
}
