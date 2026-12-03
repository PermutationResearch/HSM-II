// Test harness, not a product server: a Board on Postgres, off Vercel, with the receipt watcher
// mounted and two callers known by static bearer tokens that run.sh generates.
//
//   - the owner: a person, who may do everything on the board.
//   - the agent: the same person's credential behind a proxy, as Board's sandbox policy does it.
//     This server is that proxy: it pins the agent's profile and what it may do, so the agent
//     can't drop its profile and lift its own hold.
import { createHash, timingSafeEqual } from "node:crypto";
import { createServer } from "node:http";
import { Readable } from "node:stream";
import pg from "pg";
import { board, HttpError } from "@vercel/board";
import { postgres } from "@vercel/board/backend-postgres";
import { receiptWatcher, SCHEMA_SQL, TAIL } from "../../receipts.mjs";

const { DATABASE_URL, PORT, OWNER_TOKEN, AGENT_TOKEN, TENANT } = process.env;
for (const [name, value] of Object.entries({
  DATABASE_URL,
  PORT,
  OWNER_TOKEN,
  AGENT_TOKEN,
  TENANT,
})) {
  if (!value) throw new Error(`${name} is not set`);
}
const HOST = "127.0.0.1";
const ORIGIN = `http://${HOST}:${PORT}`;
const AGENT_PROFILE = "ops-agent";
const AGENT_CAN = "*=read,post,react,label";

const digest = (text) => createHash("sha256").update(text).digest();
const same = (a, b) => timingSafeEqual(digest(a), digest(b));

const pool = new pg.Pool({ connectionString: DATABASE_URL, max: 10 });
await pool.query(SCHEMA_SQL);

// Attachments in memory: the stories send none.
const files = new Map();
const blob = {
  put: async (key, data, contentType) => void files.set(key, { data, contentType }),
  get: async (key) => files.get(key) ?? null,
};

const backend = postgres({ pool, blob, autoMigrate: true });
const team = board({
  backend,
  url: `${ORIGIN}/api/board`,
  basePath: "/api/board",
  authenticate: async ({ credential }) => {
    if (!credential) return null;
    if (same(credential, OWNER_TOKEN) || same(credential, AGENT_TOKEN))
      return { id: "e2e:user:owner", kind: "person", handle: "owner" };
    throw new HttpError(401, "unauthorized", "unknown token");
  },
  watch: { receipts: { tail: TAIL, run: receiptWatcher(pool, { tenant: TENANT }) } },
});

const server = createServer(async (req, res) => {
  const abort = new AbortController();
  res.on("close", () => abort.abort());
  try {
    const headers = new Headers();
    for (const [name, value] of Object.entries(req.headers)) {
      if (value !== undefined) headers.set(name, Array.isArray(value) ? value.join(", ") : value);
    }
    const bearer = headers.get("authorization")?.replace(/^Bearer /i, "") ?? "";
    if (same(bearer, AGENT_TOKEN)) {
      headers.set("x-board-profile", AGENT_PROFILE);
      headers.set("x-board-can", AGENT_CAN);
    } else {
      headers.delete("x-board-can");
    }
    const hasBody = req.method !== "GET" && req.method !== "HEAD";
    const response = await team.fetch(
      new Request(`${ORIGIN}${req.url}`, {
        method: req.method,
        headers,
        signal: abort.signal,
        ...(hasBody ? { body: Readable.toWeb(req), duplex: "half" } : {}),
      }),
    );
    res.writeHead(response.status, Object.fromEntries(response.headers));
    if (response.body) Readable.fromWeb(response.body).pipe(res);
    else res.end();
  } catch (error) {
    if (abort.signal.aborted) return;
    console.error(error);
    if (!res.headersSent) res.writeHead(500);
    res.end();
  }
});

server.listen(Number(PORT), HOST, () => console.log(`board on ${ORIGIN}/api/board`));

process.on("SIGTERM", async () => {
  server.closeAllConnections();
  server.close();
  await backend.close();
  await pool.end();
});
