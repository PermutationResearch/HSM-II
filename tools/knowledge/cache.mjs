// One cache per serving capability. Cache only selected pages and verified
// Blood Web responses. No global path index, disk cache or directory crawl.
import { lstatSync, realpathSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { once } from "node:events";
import { html as renderHtml, publication, select } from "./snapshot.mjs";

function stamp(file) {
  const s = lstatSync(file, { bigint: true, throwIfNoEntry: false });
  return s && [s.dev, s.ino, s.mode, s.size, s.mtimeNs, s.ctimeNs].join(":");
}

// Linux moves file times in steps of up to 10 ms. A second write in the same step
// can leave the stamp unchanged, so let the step of a fresh write pass before
// recording its stamp. Every later write then has another time.
const timeStep = 10;
const timer = new Int32Array(new SharedArrayBuffer(4));
function settledStamp(file) {
  const changed = lstatSync(file, { throwIfNoEntry: false })?.ctimeMs;
  const age = Date.now() - changed;
  if (age >= -1 && age <= timeStep) Atomics.wait(timer, 0, 0, timeStep + 2);
  return stamp(file);
}

// Project reports include launch input categories. An entry appearing in
// one of these directories changes its metadata, including atomic renames.
function inputs(root) {
  const result = [root];
  for (const dir of [
    ".omp",
    ".agent",
    ".cursor",
    ".vscode",
    ".claude",
    ".codex",
    ".beads",
    ".o2",
  ]) {
    const path = join(root, dir);
    result.push(path);
    if (
      (dir === ".omp" || dir === ".agent") &&
      lstatSync(path, { throwIfNoEntry: false })?.isDirectory()
    ) {
      result.push(join(path, "hooks"));
    }
  }
  return result;
}

function sources(options, name) {
  const { root, docsRoot, checkout } = options;
  const { HOME, XDG_STATE_HOME, CHECKOUTS_STATE, CHECKOUTS_DIR, ISSUES_HOME } = process.env;
  const state = XDG_STATE_HOME || join(HOME, ".local/state");
  switch (name) {
    case "docs":
      return [docsRoot, join(docsRoot, "llm"), join(docsRoot, "route-to-llm.json")];
    case "skills":
      return [options.skillReport];
    case "issueIds":
      return [".", "issues.jsonl", "config.yaml", "policy.yaml", "gates.jsonl"].map((f) =>
        join(root, ".beads", f),
      );
    case "checkout":
      return [
        join(CHECKOUTS_STATE || join(state, "checkouts"), checkout, "record.json"),
        ...inputs(join(CHECKOUTS_DIR || join(HOME, "agent-checkouts"), checkout)),
      ];
    case "watch":
      return [join(ISSUES_HOME || join(state, "issues"), "config.json"), ...inputs(root)];
  }
}

function current(group) {
  for (const [file, before] of group.files) {
    if (stamp(file) !== before) return false;
  }
  return true;
}

function workspaceIdentity(path) {
  const stat = lstatSync(path, { bigint: true });
  return [path, stat.dev, stat.ino].join(":");
}

function selectedSources(options) {
  const groups = new Map();
  const root = realpathSync.native(options.root);
  const identity = () => workspaceIdentity(root) + "/" + workspaceIdentity(join(root, ".git"));
  const original = identity();
  let checkoutIdentity;
  return (reset = false) => {
    if (reset) return groups.clear();
    if (realpathSync.native(options.root) !== root || identity() !== original) {
      throw new Error("Project replaced, start a new knowledge session");
    }
    if (groups.size && Array.from(groups.values()).every(current)) return;
    // Commit the dependency sets only after all inputs have been validated.
    const next = new Map();
    const result = select(options, (name, load) => {
      let group = groups.get(name);
      if (!group || !current(group)) {
        const files = new Map();
        for (const file of sources(options, name)) files.set(file, settledStamp(file));
        // A route-map change can keep most selected documents byte-identical.
        // Carry those references forward and drop no-longer-mapped files.
        const texts = new Map();
        const value = load((file, read) => {
          const before = settledStamp(file);
          files.set(file, before);
          const unchanged = group?.texts.has(file) && group.files.get(file) === before;
          const text = unchanged ? group.texts.get(file) : read(file);
          texts.set(file, text);
          return text;
        });
        group = { files, texts, value };
      }
      next.set(name, group);
      return group.value;
    });
    if (result.roots.length > 1) {
      const copy = workspaceIdentity(result.roots[1]);
      checkoutIdentity ??= copy;
      if (copy !== checkoutIdentity)
        throw new Error("Checkout replaced, start a new knowledge session");
    }
    for (const [name, group] of next) groups.set(name, group);
    return result;
  };
}

const maxBytes = 4 * 1024 * 1024;
const markdown = "text/markdown";
const html = "text/html";

function representation(path, accept) {
  if (path === "/snapshot.json") return [path, "application/json"];
  if (path === "/llms.txt") return [path, "text/plain"];
  if (path.endsWith(".md")) return [path.slice(0, -3), markdown];
  if (path.endsWith(".html")) return [path.slice(0, -5), html];
  return [path, accept === markdown ? markdown : html];
}

export function projectCache(options, launch, key = "") {
  const notice = options.onCache || (() => {});
  const scan = selectedSources(options);
  const originals = new Map();
  let revision;
  let upstream;
  let pending;
  const entries = new Map();
  let bytes = 0;

  function discard(id) {
    bytes -= entries.get(id).body.length;
    entries.delete(id);
  }

  async function refresh(selection) {
    const next = publication(key, selection, revision);
    const changed = new Set();
    for (const [route, page] of next.routes) {
      if (revision?.routes.get(route) !== page) changed.add(route);
    }
    const reused = next.routes.size - changed.size;
    if (revision) {
      for (const route of revision.routes.keys()) if (!next.routes.has(route)) changed.add(route);
      if (!changed.size && next.manifest === revision.manifest) return;
    }
    // Blood Web owns the original bodies for this session. Keep only their
    // fingerprints here, so an edit does not pin an old copy in the launcher.
    if (!upstream) {
      upstream = await launch(next);
      for (const [route, { hash, title }] of next.routes) originals.set(route, { hash, title });
      notice({ kind: "startup", pid: upstream.pid });
    }
    revision = next;
    for (const [id, item] of entries) {
      if (
        item.route === "/snapshot.json" ||
        changed.has(item.route) ||
        (item.route === "/llms.txt" && changed.has("/"))
      )
        discard(id);
    }
    notice({ kind: "refresh", changed: [...changed], reused });
  }

  // Overlay only the latest changed routes, rendering edited HTML on demand.
  // Reverting a page returns it to Blood Web, even after LRU eviction.
  async function response(current, route, type) {
    if (route === "/snapshot.json") return Buffer.from(current.manifest);
    if (route === "/llms.txt") return Buffer.from(current.routes.get("/").markdown);
    const page = current.routes.get(route);
    const original = originals.get(route);
    if (original?.hash === page.hash && original.title === page.title)
      return upstream.read(route, type);
    return Buffer.from(type === markdown ? page.markdown : renderHtml(key, page, current.pages));
  }

  // Source files can change again during startup or while readers are waiting.
  async function stabilize(selection) {
    for (let i = 0; i < 3; i++) {
      await refresh(selection);
      selection = scan();
      if (!selection) return;
    }
    throw new Error("Project is still changing");
  }

  async function update() {
    if (pending) return pending;
    try {
      const selection = scan();
      if (selection) {
        pending = stabilize(selection);
        await pending;
      }
    } catch (error) {
      // No stale fallback after missing or invalid project inputs.
      revision = undefined;
      entries.clear();
      bytes = 0;
      scan(true);
      notice({ kind: "invalid" });
      throw error;
    } finally {
      pending = undefined;
    }
  }

  return {
    update,
    async close() {
      try {
        await pending;
      } finally {
        await upstream?.close();
      }
    },
    async read(path, accept) {
      await update();
      const [name, type] = representation(path, accept);
      const route = name === "/index" ? "/" : name;
      const current = revision;
      if (!current.routes.has(route) && path !== "/snapshot.json" && path !== "/llms.txt") return;
      const id = route + ":" + type;
      const found = entries.get(id);
      if (found) {
        entries.delete(id);
        entries.set(id, found);
        notice({ kind: "hit", route });
        return found;
      }
      const body = await response(current, route, type);
      if (revision !== current) throw new Error("Snapshot changed during read");
      notice({ kind: "miss", route });
      const item = { route, type, body };
      if (body.length <= maxBytes && !entries.has(id)) {
        while (bytes + body.length > maxBytes) discard(entries.keys().next().value);
        entries.set(id, item);
        bytes += body.length;
      }
      return item;
    },
  };
}

export async function serveCache(options, key, port, ready, signal, launch) {
  const prefix = "/" + key;
  const cache = projectCache(options, launch, key);
  const server = createServer(async (req, res) => {
    res.setHeader("Cache-Control", "private, no-store");
    if (!["GET", "HEAD"].includes(req.method) || !req.url.startsWith(prefix + "/")) {
      return res.writeHead(404).end();
    }
    try {
      const entry = await cache.read(req.url.slice(prefix.length), req.headers.accept);
      if (!entry) return res.writeHead(404).end();
      res.writeHead(200, {
        "Content-Type": entry.type + "; charset=utf-8",
        "Content-Length": entry.body.length,
        "X-Content-Type-Options": "nosniff",
        Vary: "Accept",
      });
      res.end(req.method === "HEAD" ? undefined : entry.body);
    } catch {
      res.writeHead(503).end();
    }
  });
  try {
    server.listen(port, "127.0.0.1");
    await once(server, "listening");
    await cache.update();
    signal.throwIfAborted();
    ready("http://127.0.0.1:" + port + prefix);
    await once(signal, "abort");
  } finally {
    server.close();
    server.closeAllConnections();
    await cache.close();
  }
}
