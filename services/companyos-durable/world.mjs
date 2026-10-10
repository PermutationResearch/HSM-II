// Living-world messages for the summary-tree memory.
//
// Company OS keeps an append-only ledger of its "living world" (small checked
// function definitions people ask for, accept, call, repair and roll back). The
// ledger in Postgres stays the authority; this file only copies it, read-only,
// into the memory log as messages of kind "world" so the agent can remember
// what the world holds and why, and zoom into it like any other message.
//
// The projection is idempotent: each ledger event becomes at most one message,
// keyed by the event id, and the key is claimed in the same transaction as the
// append (Memory.appendWorldPage). The server commit-safe projection cursor is
// advanced in that same transaction; recent-window polling is never a fallback.
//
// This sketch has no Company OS governance plane, so nothing here mutates the
// world: only two GET requests exist (events and definitions). Credentials are
// read from the environment and never printed.

export const WORLD_KIND = "world";
export const WORLD_EVENTS_LIMIT = 100;
export const WORLD_TIMEOUT_MS = 5_000;
const DEFAULT_API_BASE = "http://127.0.0.1:3847";

const oneLine = (text) => String(text).replace(/\s+/g, " ").trim();
const clip = (text, max) => {
  const line = oneLine(text);
  return line.length <= max ? line : `${line.slice(0, max - 1)}…`;
};
const json = (value, max) => {
  try { return clip(JSON.stringify(value) ?? "", max); } catch { return "?"; }
};

/** Compact, readable text of one ledger event. */
export function worldText(event) {
  const name = oneLine(event.name ?? "");
  const payload = event.payload && typeof event.payload === "object" ? event.payload : {};
  const by = event.actor ? ` by ${oneLine(event.actor)}` : "";
  if (String(event.kind).startsWith("repair_")) {
    const refs = ["episode_id", "bead_id", "task_id", "candidate_version_id", "verification_id", "receipt_id"]
      .flatMap(key => typeof payload[key] === "string" ? [`${key}=${payload[key]}`] : []);
    return `world: ${oneLine(event.kind).replace(/_/g, " ")} ${name}${refs.length ? ` (${refs.join(", ")})` : ""}`;
  }
  const version = Number.isInteger(payload.version) ? ` v${payload.version}` : "";
  const note = typeof payload.note === "string" && payload.note.trim() ? ` (${clip(payload.note, 120)})` : "";
  let body;
  switch (event.kind) {
    case "call_failed": {
      const error = payload.error;
      const reason = typeof error === "string" ? error : error?.message ?? error?.kind ?? "unknown error";
      const args = payload.args === undefined ? "" : ` (args ${json(payload.args, 120)})`;
      body = `${name} call failed: ${clip(reason, 200)}${args}`;
      break;
    }
    case "called": {
      const writes = Array.isArray(payload.writes) && payload.writes.length ? ` (${payload.writes.length} state write(s))` : "";
      body = `${name} called${by}${writes}`;
      break;
    }
    case "requested": {
      const intent = typeof payload.intent === "string" && payload.intent.trim() ? `: ${clip(payload.intent, 160)}` : "";
      body = `requested ${name}${by}${intent}`;
      break;
    }
    case "proposed":
      body = `proposed ${name}${version}${by}${payload.checks_passed === false ? " (checks failed)" : ""}`;
      break;
    case "accepted":
    case "rejected":
    case "rolled_back":
    case "retired":
      body = `${String(event.kind).replace(/_/g, " ")} ${name}${version}${by}${note}`;
      break;
    default:
      body = `${oneLine(event.kind ?? "event")} ${name}${by}`;
  }
  return `world: ${oneLine(body)}`;
}

const timeOf = (event) => {
  const time = Date.parse(event.created_at);
  return Number.isNaN(time) ? 0 : time;
};

/**
 * Append one `world` message per ledger event that is not in the log yet.
 * `events` is the API's order (newest first) or any order: they are appended
 * oldest first. Events without an id are skipped (no way to dedupe them).
 * Returns the number of messages appended.
 */
export function projectWorldEvents(memory, events) {
  const items = (events ?? [])
    .map((event, position) => ({ event, position }))
    .filter(({ event }) => event && (typeof event.id === "string" || typeof event.id === "number") && `${event.id}` !== "")
    .sort((a, b) => timeOf(a.event) - timeOf(b.event) || b.position - a.position)
    .map(({ event }) => ({
      kind: WORLD_KIND, text: worldText(event).slice("world: ".length), key: `world:${event.id}`,
      date: Number.isNaN(Date.parse(event.created_at)) ? undefined : new Date(event.created_at),
    }));
  if (!items.length) return 0;
  return memory.append(items).length;
}

/**
 * What the environment says about Company OS access. `config` is set only when
 * every credential is present; `missing` names the absent variables (never values).
 */
export function worldSettings(env = process.env) {
  const syncRequested = env.COMPANYOS_WORLD_SYNC === "1";
  const wanted = { HSM_COMPANY_ID: env.HSM_COMPANY_ID, HSM_PRINCIPAL_TOKEN: env.HSM_PRINCIPAL_TOKEN, HSM_COMPANY_API_BEARER_TOKEN: env.HSM_COMPANY_API_BEARER_TOKEN };
  const missing = Object.keys(wanted).filter(name => !wanted[name]?.trim());
  const config = missing.length ? undefined : {
    apiBase: (env.HSM_COMPANY_API_BASE?.trim() || DEFAULT_API_BASE).replace(/\/+$/, ""),
    companyId: wanted.HSM_COMPANY_ID.trim(),
    principalToken: wanted.HSM_PRINCIPAL_TOKEN.trim(),
    bearer: wanted.HSM_COMPANY_API_BEARER_TOKEN.trim(),
  };
  return { syncRequested, config, missing };
}

async function getJson(config, path, { fetch = globalThis.fetch, timeoutMs = WORLD_TIMEOUT_MS } = {}) {
  const url = `${config.apiBase}/api/company/companies/${encodeURIComponent(config.companyId)}/${path}`;
  const response = await fetch(url, {
    method: "GET",
    headers: {
      accept: "application/json",
      authorization: `Bearer ${config.bearer}`,
      "x-hsm-principal-token": config.principalToken,
      "x-hsm-principal-company-id": config.companyId,
    },
    signal: AbortSignal.timeout(timeoutMs),
  });
  if (!response.ok) throw new Error(`Company OS answered HTTP ${response.status}`);
  return response.json();
}

/** Recent ledger events, newest first, from `GET .../world/events?limit=N`. */
export async function fetchWorldEvents(config, { limit = WORLD_EVENTS_LIMIT, ...options } = {}) {
  const body = await getJson(config, `world/events?limit=${limit}`, options);
  if (!Array.isArray(body?.events)) throw new Error("Company OS returned no events list");
  return body.events;
}

/** The world as it is now, from `GET .../world`. */
export async function fetchWorld(config, options) {
  const body = await getJson(config, "world", options);
  if (!Array.isArray(body?.definitions)) throw new Error("Company OS returned no definitions list");
  return body;
}

/**
 * The pre-view hook: fetch recent events and project them. Never throws: a
 * failure costs one short warning per outage (not per turn) and the turn goes on.
 * Resolves `true` when the projection ran.
 */
export function createWorldSync({ memory, config, fetch, limit = WORLD_EVENTS_LIMIT, warn = (message) => console.error(message) }) {
  let failing = false;
  let tail = Promise.resolve();
  const sync = async () => {
    try {
      for (let page = 0; page < 20; page++) {
        const after = memory.worldCursor;
        const body = await getJson(config, `world/projection?after=${after}&limit=${limit}`, { fetch });
        if (!body || body.gap !== false || !Array.isArray(body.entries) || !Number.isSafeInteger(body.cursor) || body.cursor < after || typeof body.has_more !== "boolean") throw new Error("projection unavailable, malformed, or retention gap; cursor retained");
        let sequence = after;
        const items = body.entries.map(event => {
          if (!event || typeof event.id !== "string" || !event.id || typeof event.kind !== "string" || !Number.isSafeInteger(event.sequence) || event.sequence <= sequence || event.sequence > body.cursor) throw new Error("projection is not strictly ordered; cursor retained");
          sequence = event.sequence;
          return { kind: WORLD_KIND, text: worldText(event).slice(7), key: `world:${event.id}`, date: Number.isNaN(Date.parse(event.created_at)) ? undefined : new Date(event.created_at) };
        });
        if (body.has_more && (!items.length || body.cursor === after)) throw new Error("projection did not advance; cursor retained");
        memory.appendWorldPage(items, body.cursor);
        if (!body.has_more) break;
      }
      failing = false;
      return true;
    } catch (error) {
      if (!failing) warn(`companyos: world sync skipped (${clip(error?.message ?? error, 160)}); continuing without it`);
      failing = true;
      return false;
    }
  };
  return () => {
    const result = tail.then(sync);
    tail = result.catch(() => undefined);
    return result;
  };
}

/**
 * Everything main.mjs needs from the environment: the settings (for `/world`) and,
 * only when COMPANYOS_WORLD_SYNC=1 and every credential is set, the pre-view `sync`.
 * Sync is off by default; asking for it without credentials says so once, naming
 * the missing variables.
 */
export function worldFromEnv({ memory, env = process.env, fetch, warn = (message) => console.error(message) }) {
  const settings = worldSettings(env);
  if (!settings.syncRequested) return { settings, sync: undefined };
  if (!settings.config) {
    warn(`companyos: COMPANYOS_WORLD_SYNC=1 but ${settings.missing.join(", ")} not set; world sync is off`);
    return { settings, sync: undefined };
  }
  return { settings, sync: createWorldSync({ memory, config: settings.config, fetch, warn }) };
}

/** Accepted definitions as plain lines. Retired ones are left out. */
export function formatWorld(body) {
  const live = body.definitions.filter(definition => definition?.status !== "retired");
  const lines = live.map((definition) => {
    const params = Array.isArray(definition.params)
      ? definition.params.map(param => (typeof param === "string" ? param : param?.name ?? json(param, 40))).join(" ") : "";
    const tags = [definition.effect, Number.isInteger(definition.version) ? `v${definition.version}` : undefined].filter(Boolean).join(", ");
    const doc = definition.doc ? ` - ${clip(definition.doc, 160)}` : "";
    return `${definition.name}(${params})${tags ? ` [${tags}]` : ""}${doc}`;
  });
  const header = live.length ? `${live.length} accepted definition(s):` : "No accepted definitions yet.";
  const pending = Number(body.pending_review) > 0 ? [`(${body.pending_review} awaiting review)`] : [];
  return [header, ...lines, ...pending].join("\n");
}

/** `/world`: read-only list of accepted definitions. Never throws. */
export async function worldCommand({ settings, fetch } = {}) {
  if (!settings?.config) {
    return `world: not configured; set ${(settings?.missing ?? []).join(", ") || "HSM_COMPANY_ID, HSM_PRINCIPAL_TOKEN, HSM_COMPANY_API_BEARER_TOKEN"}`;
  }
  try { return formatWorld(await fetchWorld(settings.config, { fetch })); }
  catch (error) { return `world: unavailable (${clip(error?.message ?? error, 160)})`; }
}
