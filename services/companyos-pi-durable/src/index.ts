// HTTP surface for operators and clients. Every request needs the operator
// bearer token; without OPERATOR_TOKEN configured the Worker refuses all
// requests. Company bots use stable company/agent UUID addresses; the historical
// name-based operator namespace requires explicit opt-in.
import { AGENT_NAME, PiAgent } from "./agent.ts";
import { botIdentity, botKey, parseWake } from "./bot-identity.ts";
import { GovernanceError } from "./company-os.ts";
import type { Result } from "./agent.ts";

export { PiAgent };

const encoder = new TextEncoder();

async function authorized(request: Request, env: Env): Promise<boolean> {
  const expected = env.OPERATOR_TOKEN ?? "";
  if (expected.length < 32) return false;
  const header = request.headers.get("authorization") ?? "";
  const presented = header.startsWith("Bearer ") ? header.slice(7) : "";
  // Compare digests so the comparison is constant-time and length-independent.
  const [a, b] = await Promise.all([
    crypto.subtle.digest("SHA-256", encoder.encode(presented)),
    crypto.subtle.digest("SHA-256", encoder.encode(expected)),
  ]);
  return crypto.subtle.timingSafeEqual(a, b) && presented.length > 0;
}

function json(value: unknown, status = 200): Response {
  return Response.json(value, { status });
}

async function body(request: Request): Promise<Record<string, unknown>> {
  try {
    const value = await request.json();
    return value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

function integer(value: unknown): number | undefined {
  const parsed = typeof value === "number" ? value : Number(value);
  return value !== null && value !== "" && Number.isSafeInteger(parsed) ? parsed : undefined;
}

function reply<T>(result: Result<T>): Response {
  return result.ok ? json(result.value) : json({ error: result.error }, result.status);
}

const badInteger = (): Response => json({ error: "expected an integer" }, 400);

async function route(request: Request, env: Env): Promise<Response> {
  const url = new URL(request.url);
  if (request.method === "POST" && url.pathname === "/wake") {
    try {
      const wake = parseWake(await body(request));
      const stub = env.PI_AGENT.get(env.PI_AGENT.idFromName(botKey(wake)));
      return reply(await stub.wake(wake));
    } catch (error) { return json({ error: error instanceof GovernanceError ? error.message : "invalid wake" }, error instanceof GovernanceError ? error.status : 400); }
  }
  const bot = /^\/bots\/([^/]+)\/([^/]+)\/run-status\/([^/]+)$/.exec(url.pathname);
  if (bot && request.method === "GET") {
    try {
      const identity = botIdentity(bot[1], bot[2]);
      const stub = env.PI_AGENT.get(env.PI_AGENT.idFromName(botKey(identity)));
      return reply(await stub.runStatus(identity, bot[3]!));
    } catch (error) { return json({ error: error instanceof GovernanceError ? error.message : "invalid bot identity" }, error instanceof GovernanceError ? error.status : 400); }
  }
  if (env.ALLOW_LEGACY_OPERATOR_AGENTS !== "true") return json({ error: "legacy operator agents are disabled" }, 403);
  const match = /^\/agents\/([^/]+)(\/.*)?$/.exec(url.pathname);
  if (!match) return json({ error: "not found" }, 404);
  const agent = decodeURIComponent(match[1]!);
  if (!AGENT_NAME.test(agent)) return json({ error: "invalid agent name" }, 400);
  const rest = match[2] ?? "/";
  const stub = env.PI_AGENT.get(env.PI_AGENT.idFromName(agent));
  const method = request.method;

  if (method === "POST" && rest === "/chat") {
    const input = await body(request);
    return reply(await stub.chat(agent, { text: String(input.text ?? ""), requestId: typeof input.requestId === "string" ? input.requestId : undefined }));
  }
  if (method === "GET" && rest === "/status") return reply(await stub.status(agent));
  if (method === "GET" && rest === "/view") return reply(await stub.view(agent));
  if (method === "GET" && rest === "/zoom") {
    const id = integer(url.searchParams.get("id"));
    const n = integer(url.searchParams.get("n"));
    return id === undefined || n === undefined ? badInteger() : reply(await stub.zoom(agent, id, n));
  }
  if (method === "GET" && rest === "/log") {
    const from = integer(url.searchParams.get("from") ?? 0);
    const limit = integer(url.searchParams.get("limit") ?? 100);
    return from === undefined || limit === undefined ? badInteger() : reply(await stub.log(agent, from, limit));
  }
  if (method === "PUT" && rest === "/run-binding") return reply(await stub.bindRun(agent, await body(request)));
  if (method === "PUT" && rest === "/world-steward") return reply(await stub.setWorldSteward(agent, (await body(request)).enabled));
  if (method === "GET" && rest === "/self-updates") return reply(await stub.listSelfUpdates(agent));
  const version = /^\/self-updates\/(\d+)(\/activate)?$/.exec(rest);
  if (version && method === "GET" && !version[2]) return reply(await stub.getSelfUpdate(agent, Number(version[1])));
  if (version && method === "POST" && version[2]) return reply(await stub.activateSelfUpdate(agent, Number(version[1])));
  if (method === "POST" && rest === "/self-updates/rollback") {
    const input = await body(request);
    const to = integer(input.to_version);
    return to === undefined ? badInteger() : reply(await stub.rollbackSelfUpdate(agent, to, String(input.reason ?? "")));
  }
  return json({ error: "not found" }, 404);
}

export default {
  async fetch(request, env): Promise<Response> {
    if (!(await authorized(request, env))) return json({ error: "unauthorized" }, 401);
    return route(request, env);
  },
} satisfies ExportedHandler<Env>;
