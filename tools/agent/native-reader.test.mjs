// Test the native transport directly, with neither an installed helper nor a model.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { promisify } from "node:util";
import { digest, scope } from "../knowledge/snapshot.mjs";

const execute = promisify(execFile);
const agent = process.env.AGENT_BIN || resolve(import.meta.dirname, "agent");

async function fixture(t) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "native-reader-")));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const root = join(home, "fixture project");
  const src = join(root, "src");
  const nested = join(src, "nested");
  for (const dir of [root, nested]) mkdirSync(join(dir, ".git"), { recursive: true });
  const key = "c".repeat(32);
  const page = "Fixture text é \x1b[31m\n" + "ok\n".repeat(32_000);
  const routes = [
    "/",
    "/guide",
    "/guide/docs/Guide-1",
    "/flywheel/fx-2.1",
    "/skills/retry_write",
    "/handbook",
    "/checkout",
    "/roboomp",
  ];
  const catalog = {
    workspaces: [scope(key, root)],
    pages: Object.fromEntries(routes.map((route) => [route, digest(page)])),
  };
  const state = { calls: [], mode: "normal" };
  const server = createServer((req, res) => {
    state.calls.push([req.url, req.headers.accept]);
    if (req.url === "/" + key + "/snapshot.json") {
      res.setHeader("Content-Type", "application/json");
      return res.end(JSON.stringify(catalog));
    }
    if (state.mode === "redirect") {
      res.writeHead(302, { location: "/redirected" });
      return res.end();
    }
    res.setHeader(
      "Content-Type",
      state.mode === "wrong mime" ? "text/html" : "text/markdown; charset=utf-8",
    );
    if (state.mode === "too big") res.setHeader("Content-Length", "1048577");
    if (state.mode === "bad digest") return res.end("unexpected page");
    res.end(page);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const base = "http://127.0.0.1:" + server.address().port + "/" + key;
  const read = async (route, cwd = src, extra = {}) => {
    const env = {
      HOME: home,
      TMPDIR: home,
      PATH: "/usr/bin:/bin",
      AGENT_KEYCHAIN: "/usr/bin/false",
      OMP_BIN: "/usr/bin/false",
      BLOOD_KNOWLEDGE_URL: base + "/",
      HTTP_PROXY: "http://127.0.0.1:9",
      ...extra,
    };
    return (await execute(agent, ["knowledge", route], { env, cwd, timeout: 7000 })).stdout;
  };
  return { key, state, base, read, page, routes, src, nested };
}

test("native knowledge binds the resolved project, negotiates exact pages and strips controls after digest verification", async (t) => {
  const { key, state, read, page, routes } = await fixture(t);
  for (const route of routes) {
    assert.equal(await read(route), page.replace("\x1b", ""));
    assert.deepEqual(state.calls.splice(0), [
      ["/" + key + "/snapshot.json", "application/json"],
      ["/" + key + route, "text/markdown"],
    ]);
  }
});

test("native knowledge rejects malformed links, unsafe routes and isolated jobs before connecting", async (t) => {
  const { state, base, read, src } = await fixture(t);
  for (const route of [
    "/guide/..",
    "/guide/a?b",
    "/skills/a%20b",
    "/skills/-",
    "/flywheel/a..b",
    "/flywheel/a.md",
  ]) {
    await assert.rejects(read(route), /invalid knowledge route/);
  }
  for (const url of [
    base + "//",
    base + "#",
    base + "?query",
    base.slice(0, -1),
    base.replace(/:\d+\//, ":65536/"),
  ]) {
    await assert.rejects(read("/", src, { BLOOD_KNOWLEDGE_URL: url }), /BLOOD_KNOWLEDGE_URL/);
  }
  await assert.rejects(read("/", src, { AGENT_PROJECT_MODE: "isolated" }), /isolated jobs/);
  assert.deepEqual(state.calls, []);
});

test("native knowledge denies nested projects, unknown pages, redirects, mismatched bytes and excessive responses", async (t) => {
  const { state, read, nested } = await fixture(t);
  await assert.rejects(read("/", nested), /different project/);
  await assert.rejects(read("/guide/missing"), /not in the selected snapshot/);
  assert.equal(state.calls.length, 2);
  for (const [mode, error] of [
    ["redirect", /unexpected Blood Web response/],
    ["wrong mime", /unexpected Blood Web response/],
    ["bad digest", /differs from selected snapshot/],
    ["too big", /exceeds 1 MiB/],
  ]) {
    state.mode = mode;
    await assert.rejects(read("/"), error);
  }
  assert.ok(state.calls.every(([url]) => url !== "/redirected"));
});
