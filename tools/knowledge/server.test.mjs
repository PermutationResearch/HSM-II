import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { readPage } from "./server.mjs";
import { digest, scope, snapshot } from "./snapshot.mjs";

function fixture(t) {
  const dir = realpathSync.native(mkdtempSync(join(tmpdir(), "kb-")));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  mkdirSync(join(dir, ".git"));
  return dir;
}

test("only selected files appear in the static snapshot", (t) => {
  const root = fixture(t);
  const output = fixture(t);
  const key = "a".repeat(32);
  mkdirSync(join(root, "llm"));
  writeFileSync(join(root, "llm/index.md"), "# Safe\n");
  writeFileSync(join(root, "route-to-llm.json"), JSON.stringify({ "/": "/llm/index.md" }));
  writeFileSync(join(root, "private.txt"), "not served");
  assert.throws(() => snapshot(output, key, { root }), /Select/);
  const manifest = snapshot(output, key, { root, docsRoot: root, routes: ["/"] });
  assert.ok(!manifest.includes(root));
  assert.deepEqual(readdirSync(join(output, key)).sort(), [
    "handbook.html",
    "handbook.md",
    "index.html",
    "index.md",
    "llms.txt",
    "snapshot.json",
  ]);
});

test("reader rejects a redirect or inconsistent representation", async (t) => {
  const root = fixture(t);
  const key = "b".repeat(32);
  let redirect = true;
  const server = createServer((req, res) => {
    if (req.url.endsWith("/snapshot.json")) {
      res.setHeader("Content-Type", "application/json");
      res.end(
        JSON.stringify({ workspaces: [scope(key, root)], pages: { "/": digest("expected") } }),
      );
    } else if (redirect) {
      res.writeHead(302, { Location: "/guide" });
      res.end();
    } else {
      res.setHeader("Content-Type", "text/markdown");
      res.end("different");
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const url = "http://127.0.0.1:" + server.address().port + "/" + key;
  await assert.rejects(readPage(url, root), /Unexpected Blood Web response/);
  redirect = false;
  await assert.rejects(readPage(url, root), /differs/);
});
