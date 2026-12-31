import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { cpSync, existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { lab, fixtureGit } from "./fixtures/chat-bench.mjs";

const opts = { skip: !process.env.TEST_MANAGED_BLOOD, timeout: 60000 };
function file(l) {
  return join(l.env.AGENT_STATE, l.state()[0], "site", "index.html");
}
function check(l) {
  const path = file(l);
  const html = readFileSync(path, "utf8");
  assert.match(html, /Content-Security-Policy/);
  assert.match(html, /default-src .*none/);
  assert.doesNotMatch(
    html,
    /<(script|img|iframe|form|object|embed)\b|src=|href="(?:https?:|\/\/)/i,
  );
  assert.equal(statSync(join(path, "..")).mode & 0o077, 0);
  const [sheet, digest] = html.match(/reader-([a-f0-9]{64})\.css/);
  const css = join(path, "..", sheet);
  assert.equal(createHash("sha256").update(readFileSync(css)).digest("hex"), digest);
  assert.doesNotMatch(readFileSync(css, "utf8"), /url\(|@import/i);
  return {
    html,
    page: statSync(path, { bigint: true }).mtimeNs,
    css: statSync(css, { bigint: true }).mtimeNs,
  };
}
async function pipe(l, text, ...args) {
  const p = await l.pipe(text + "\n", ...args);
  assert.equal(p.code, 0, p.err);
  return p.out;
}
test(
  "site reuses unchanged assets, replaces changed text and clears the private preview",
  opts,
  async (t) => {
    const l = await lab(t, [
      { say: "First <script>alert(1)</script> & é" },
      { say: "Second answer" },
    ]);
    const resume = (...lines) => pipe(l, lines.join("\n"), "--resume", "last");
    const first = await pipe(l, "/roam\n/plan\nmy question\n/site last\n/roam off");
    assert.match(first, /Pi Roam on/);
    assert.match(first, /Latest answer/);
    const a = check(l);
    assert.match(a.html, /First &lt;script&gt;/);
    assert.doesNotMatch(a.html, /my question/);
    assert.match(a.html, /Plan mode/);
    await resume("/site last");
    const b = check(l);
    await resume("/site last");
    assert.deepEqual(check(l), b);
    await resume("another question", "/site last");
    const c = check(l);
    assert.equal(c.css, a.css);
    assert.notEqual(c.page, b.page);
    assert.match(c.html, /Second answer/);
    assert.doesNotMatch(c.html, /First/);
    await resume("/site chat");
    assert.match(check(l).html, /my question[\s\S]*First[\s\S]*another question[\s\S]*Second/);
    if (process.env.PREVIEW_OUT)
      cpSync(join(file(l), ".."), process.env.PREVIEW_OUT, { recursive: true });
    await resume("/site project");
    assert.match(check(l).html, /Project report/);
    await resume("/site");
    assert.match(check(l).html, /Pi Roam/);
    await resume("/site clear");
    assert.equal(existsSync(file(l)), false);
    assert.equal(l.asked.length, 2);
    assert.doesNotMatch(JSON.stringify(l.asked), /\/site|\/roam|reader-[a-f0-9]{64}/);
  },
);

test(
  "SlashML and Anomaly read only the selected Knowledge page in the same Agent chat",
  opts,
  async (t) => {
    const l = await lab(t, []);
    fixtureGit(l.src, "commit", "--allow-empty", "-qm", "sample");
    const docs = join(l.root, "public");
    mkdirSync(join(docs, "llm"), { recursive: true });
    writeFileSync(
      join(docs, "route-to-llm.json"),
      JSON.stringify({ "/guide/sample": "/llm/sample.md", "/guide/other": "/llm/other.md" }),
    );
    writeFileSync(join(docs, "llm/sample.md"), "# Local note\n\nVerified BW742.\n");
    writeFileSync(join(docs, "llm/other.md"), "Unselected note");
    const server = spawn(
      process.env.KNOWLEDGE_BIN,
      [
        "serve",
        "--root",
        l.src,
        "--docs-root",
        docs,
        "--doc",
        "/guide/sample",
        "--web-bin",
        process.env.SLASHML_BIN,
      ],
      { cwd: l.src, env: l.env, stdio: ["ignore", "pipe", "inherit"] },
    );
    t.after(async () => {
      if (server.exitCode === null && server.signalCode === null) {
        const stopped = once(server, "exit");
        server.kill();
        await stopped;
      }
    });
    const line = (await createInterface({ input: server.stdout })[Symbol.asyncIterator]().next())
      .value;
    assert.ok(line?.startsWith("BLOOD_KNOWLEDGE_URL="));
    const url = new URL(line.slice(line.indexOf("=") + 1));
    assert.equal(url.hostname, "127.0.0.1");
    l.env.BLOOD_KNOWLEDGE_URL = url.href;
    for (const accept of ["text/markdown", "text/html"]) {
      const res = await fetch(new URL("guide/sample", url), {
        headers: { accept },
        redirect: "error",
      });
      assert.equal(res.status, 200);
      assert.match(await res.text(), /BW742/);
    }
    assert.equal((await fetch(new URL("guide/other", url), { redirect: "error" })).status, 404);
    // Agent deletes empty chats on exit. Confirm ephemeral and saved lifetimes separately.
    const empty = await pipe(l, "/knowledge /guide/sample\n/site knowledge /guide/sample");
    assert.match(empty, /Knowledge saved locally/);
    assert.equal(l.asked.length, 0);
    assert.deepEqual(l.state(), []);
    const out = await pipe(
      l,
      "keep this test chat\n/knowledge /guide/sample\n/site knowledge /guide/sample",
    );
    assert.match(out, /BW742/);
    const before = check(l);
    assert.match(before.html, /BW742/);
    assert.ok(!before.html.includes(url.pathname));
    const denied = await pipe(l, "/site knowledge /guide/other", "--resume", "last");
    assert.doesNotMatch(denied, /Unselected note/);
    assert.deepEqual(check(l), before);
    assert.equal(l.asked.length, 1);
    assert.doesNotMatch(JSON.stringify(l.asked), /BW742|Unselected note/);
  },
);
