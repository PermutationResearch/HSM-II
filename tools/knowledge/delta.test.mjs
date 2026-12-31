import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { readPage, serve } from "./server.mjs";

const binary = process.env.BLOOD_WEB_BIN;
const sha = (body) => createHash("sha256").update(body).digest("hex");
const quote = (s) => "'" + s.replaceAll("'", "'\\''") + "'";
const md = "text/markdown";

test(
  "real Blood Web serves edits, invalidation, recovery and reversion with one staging directory and one launch",
  { timeout: 30000, skip: !binary && "Set BLOOD_WEB_BIN" },
  async (t) => {
    const home = realpathSync.native(mkdtempSync(join(tmpdir(), "delta-test-")));
    const root = join(home, "fixture");
    const docsRoot = join(home, "docs");
    const signal = new AbortController();
    let running;
    t.after(async () => {
      signal.abort();
      try {
        await running;
      } finally {
        rmSync(home, { recursive: true, force: true });
      }
    });
    mkdirSync(join(root, ".git"), { recursive: true });
    mkdirSync(join(docsRoot, "llm"), { recursive: true });
    const route = "/guide/one";
    const other = "/guide/two";
    const file = join(docsRoot, "llm/one.md");
    const body = (title) => "# " + title + "\n\nRésumé <script>example</script>\n";
    const unchanged = "# Constant\n";
    writeFileSync(
      join(docsRoot, "route-to-llm.json"),
      JSON.stringify({
        [route]: "/llm/one.md",
        [other]: "/llm/two.md",
        "/guide/private": "/llm/private.md",
      }),
    );
    writeFileSync(file, body("Initial"));
    writeFileSync(join(docsRoot, "llm/two.md"), unchanged);
    writeFileSync(join(docsRoot, "llm/private.md"), "UNPUBLISHED");

    // Count executions at the OS boundary independently of the cache's diagnostics.
    const launches = join(home, "launches");
    const webBin = join(home, "counted blood-web");
    writeFileSync(
      webBin,
      "#!/bin/sh\nset -eu\n" +
        'test "$1" = serve\ntest -d "$2"\n' +
        'printf "%s\\n" "$2" >> ' +
        quote(launches) +
        "\n" +
        "exec " +
        quote(realpathSync.native(binary)) +
        ' "$@"\n',
      { mode: 0o700 },
    );
    const ready = Promise.withResolvers();
    running = serve(
      { root, webBin, docsRoot, routes: [route, other], watchChanges: true, signal: signal.signal },
      ready.resolve,
    );
    const url = await Promise.race([ready.promise, running]);
    const stages = () => readFileSync(launches, "utf8").trim().split("\n");
    assert.equal(stages().length, 1);
    assert.equal(existsSync(stages()[0]), false);

    async function get(path, accept, expected = 200) {
      const res = await fetch(url + path, {
        headers: { Accept: accept },
        redirect: "error",
        signal: AbortSignal.timeout(4000),
      });
      assert.equal(res.status, expected, path);
      const text = await res.text();
      if (expected === 200) {
        assert.equal(res.headers.get("content-type").split(";")[0], accept, path);
        assert.equal(Number(res.headers.get("content-length")), Buffer.byteLength(text), path);
        assert.ok(!text.includes("UNPUBLISHED"));
      }
      return text;
    }

    async function verify(title) {
      const [catalog, llms, index, html, text, explicit, sibling, verified] = await Promise.all([
        get("/snapshot.json", "application/json"),
        get("/llms.txt", "text/plain"),
        get("/", "text/html"),
        get(route, "text/html"),
        get(route, md),
        get(route + ".md", md),
        get(other, md),
        readPage(url, root, route),
      ]);
      assert.equal(text, body(title));
      assert.equal(explicit, text);
      assert.equal(verified.toString(), text);
      assert.equal(sibling, unchanged);
      assert.equal((await readPage(url, root)).toString(), llms);
      assert.deepEqual(JSON.parse(catalog).pages, {
        "/": sha(llms),
        [route]: sha(text),
        [other]: sha(unchanged),
      });
      assert.ok(llms.includes("[" + title + "]"));
      const prefix = new URL(url).pathname;
      assert.ok(index.includes('href="' + prefix + route + '">' + title + "</a>"));
      assert.ok(html.includes('href="' + prefix + route + '.md"'));
      assert.ok(html.includes("<h1>" + title + "</h1>"));
      assert.ok(
        html.includes("&lt;script&gt;example&lt;/script&gt;") && !html.includes("<script>"),
      );
      await get("/guide/private", md, 404);
    }

    await verify("Initial");
    writeFileSync(file + ".next", body("Updated"));
    renameSync(file + ".next", file);
    await verify("Updated");
    renameSync(file, file + ".missing");
    for (const path of [route, other, "/", "/llms.txt", "/snapshot.json"]) {
      assert.equal(await get(path, md, 503), "");
    }
    writeFileSync(file, body("Recovered"));
    await verify("Recovered");
    writeFileSync(file, body("Initial"));
    await verify("Initial");
    assert.ok(stages().every((dir) => !existsSync(dir)));
    assert.equal(stages().length, 1, "live edits must not relaunch Blood Web");

    // A fresh stage would fail with ENOTDIR. The launcher must still update
    // the existing URL even when it can no longer create temporary folders.
    const previous = process.env.TMPDIR;
    try {
      process.env.TMPDIR = file;
      writeFileSync(file, body("No staging"));
      await verify("No staging");
      assert.equal(stages().length, 1);
    } finally {
      if (previous === undefined) delete process.env.TMPDIR;
      else process.env.TMPDIR = previous;
    }
  },
);
