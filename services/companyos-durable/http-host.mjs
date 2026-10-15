import { createServer } from "node:http";
import { timingSafeEqual } from "node:crypto";
import { memoryTreeOpenUI } from "./memory-tree-visual.mjs";

const MAX_BODY = 100_000;
function reply(response, status, body) {
  response.writeHead(status, { "content-type": "application/json", "cache-control": "no-store" });
  response.end(JSON.stringify(body));
}
function authorized(header, token) {
  const actual = Buffer.from(header ?? "");
  const expected = Buffer.from(`Bearer ${token}`);
  return actual.length === expected.length && timingSafeEqual(actual, expected);
}

// A normal-machine transport, using exactly the runtime used by terminal chat.
// Bind to loopback; a reverse proxy owns external TLS/access if needed later.
export async function listenHttp(runtime, { token, port = 8787, maxPending = 16 } = {}) {
  if (typeof token !== "string" || token.length < 16) throw new Error("COMPANYOS_HTTP_TOKEN must contain at least 16 characters.");
  if (!Number.isInteger(port) || port < 0 || port > 65535) throw new Error("Invalid HTTP port.");
  let pending = 0;
  const server = createServer(async (request, response) => {
    if (!authorized(request.headers.authorization, token)) {
      reply(response, 401, { error: "Unauthorized" });
      request.resume();
      return;
    }
    if (request.method === "GET" && request.url === "/status") return reply(response, 200, runtime.status());
    if (request.method === "GET" && request.url === "/view") return reply(response, 200, { view: runtime.view() });
    if (request.method === "GET" && request.url === "/memory/tree") {
      const tree = runtime.memoryTree?.();
      if (!tree) return reply(response, 404, { error: "This runtime has no chat memory." });
      try { return reply(response, 200, { tree, openui: memoryTreeOpenUI(tree) }); }
      catch (error) { return reply(response, 200, { tree, openui: null, error: error.message }); }
    }
    if (request.method === "GET" && (request.url === "/agents" || request.url === "/schedules" || request.url.startsWith("/agents/"))) {
      try {
        if (request.url === "/agents") return reply(response, 200, { agents: await runtime.fleet() });
        if (request.url === "/schedules") return reply(response, 200, { jobs: await runtime.scheduledJobs() });
        return reply(response, 200, { entries: await runtime.agentTranscript(decodeURIComponent(request.url.slice(8))) });
      } catch (error) { reply(response, 400, { error: error.message }); return; }
    }
    if (request.method !== "POST" || !["/chat", "/agents/control"].includes(request.url)) {
      reply(response, 404, { error: "Not found" }); request.resume(); return;
    }
    if (pending >= maxPending) {
      reply(response, 429, { error: "Too many pending requests" }); request.resume(); return;
    }
    pending++;
    try {
      const chunks = [];
      let size = 0;
      for await (const chunk of request) {
        size += chunk.length;
        if (size > MAX_BODY) { reply(response, 413, { error: "Request exceeds 100000 bytes" }); return; }
        chunks.push(chunk);
      }
      let body;
      try { body = JSON.parse(Buffer.concat(chunks).toString("utf8")); }
      catch { reply(response, 400, { error: "Invalid JSON" }); return; }
      if (request.url === "/agents/control") {
        if (!body || !["steer", "stop"].includes(body.action) || !["string", "number"].includes(typeof body.id)
          || (body.action === "steer" && (typeof body.message !== "string" || !body.message.trim()
            || typeof body.requestId !== "string" || !/^[A-Za-z0-9._:-]{1,128}$/.test(body.requestId)))) {
          reply(response, 400, { error: "id and action required; steering requires message and stable requestId" }); return;
        }
        reply(response, 200, await runtime.controlAgent(body)); return;
      }
      if (!body || typeof body.content !== "string" || !body.content.trim()
        || typeof body.requestId !== "string" || !/^[A-Za-z0-9._:-]{1,128}$/.test(body.requestId)) {
        reply(response, 400, { error: "content and stable requestId required" }); return;
      }
      reply(response, 200, await runtime.submit(body.content, body.requestId));
    } catch (error) {
      if (!response.headersSent) reply(response, 500, { error: "Chat failed" });
      console.error(`companyos HTTP: ${error.message}`);
    } finally { pending--; }
  });
  server.requestTimeout = 30_000;
  server.headersTimeout = 15_000;
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, "127.0.0.1", resolve);
  });
  let closing;
  return { address: server.address(), close() {
    closing ??= new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
    return closing;
  } };
}
