// omp's flags for `chat` and `ask`: what each changes in what the model is sent.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BIN } from "./shop-bench.mjs";

async function lab(t) {
  const got = [];
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    got.push({ head: req.headers, body: JSON.parse(text) });
    res.setHeader("content-type", "text/event-stream");
    res.end(
      `data: ${JSON.stringify({ choices: [{ delta: { content: "done" }, finish_reason: "stop" }] })}\n\ndata: [DONE]\n\n`,
    );
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-flags-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const work = join(root, "work");
  mkdirSync(join(work, ".agents/skills/alpha"), { recursive: true });
  mkdirSync(join(work, ".agents/skills/beta"), { recursive: true });
  for (const n of ["alpha", "beta"])
    writeFileSync(
      join(work, `.agents/skills/${n}/SKILL.md`),
      `---\nname: ${n}\ndescription: does ${n}\n---\nbody\n`,
    );
  writeFileSync(join(work, "AGENTS.md"), "RULE-OF-THE-PROJECT\n");
  mkdirSync(join(root, "config"));
  writeFileSync(
    join(root, "config/config.json"),
    JSON.stringify({
      providers: { stand: { url: `http://127.0.0.1:${server.address().port}/v1` } },
    }),
  );
  const env = {
    PATH: process.env.PATH,
    HOME: homedir(),
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
  };
  const run = (args, more = {}) =>
    new Promise((done) => {
      const child = execFile(
        BIN,
        args,
        { env: { ...env, ...more }, cwd: work, timeout: 60_000 },
        (e, out, err) => done({ code: e?.code ?? 0, out, err }),
      );
      child.stdin.end();
    });
  const chat = async (words, more) => {
    const r = await run(["chat", "--model", "stand/m", "--say", "hello", ...words], more);
    assert.equal(r.code, 0, `${words.join(" ")}: ${r.err}${r.out}`);
    return r;
  };
  const sent = () => JSON.stringify(got.at(-1).body);
  const tools = () => (got.at(-1).body.tools ?? []).map((x) => x.function.name);
  return { got, root, work, run, chat, sent, tools };
}

test("skills, context files and prompts are chosen for one run", async (t) => {
  const l = await lab(t);
  let r = await l.chat([]);
  assert.equal(r.code, 0, r.err);
  assert.match(l.sent(), /RULE-OF-THE-PROJECT/);
  assert.match(l.sent(), /does alpha.*does beta/);
  r = await l.chat(["--no-context-files", "--skills", "al*"]);
  assert.equal(r.code, 0, r.err);
  assert.doesNotMatch(l.sent(), /RULE-OF-THE-PROJECT|does beta/);
  assert.match(l.sent(), /does alpha/);
  await l.chat([
    "--no-skills",
    "--skill",
    ".agents/skills/beta",
    "--append-system-prompt",
    "ALSO-THIS",
    "--append-system-prompt=AND-THIS",
  ]);
  assert.doesNotMatch(l.sent(), /does alpha/);
  assert.match(l.sent(), /does beta/);
  assert.match(l.sent(), /ALSO-THIS\\n\\nAND-THIS/);
  writeFileSync(join(l.root, "template"), "Work in {folder} only.");
  await l.chat(["--system-prompt-template", join(l.root, "template")]);
  assert.match(l.got.at(-1).body.messages[0].content, /^Work in work only\./);
  await l.chat(["--system-prompt", "JUST-THIS"]);
  assert.match(l.got.at(-1).body.messages[0].content, /^JUST-THIS/);
});

test("tools are narrowed by --no-tools, --tools and --no-lsp", async (t) => {
  const l = await lab(t);
  await l.chat([]);
  assert.ok(l.tools().includes("lsp") && l.tools().includes("bash"));
  await l.chat(["--no-lsp"]);
  assert.ok(!l.tools().includes("lsp") && l.tools().includes("bash"));
  await l.chat(["--no-tools"]);
  assert.deepEqual(l.tools(), []);
  await l.chat(["--no-tools", "--tools", "read"]);
  assert.deepEqual(l.tools(), ["read"]);
});

test("an overlay file, a service tier and a cache key hold for one run", async (t) => {
  const l = await lab(t);
  const overlay = join(l.root, "over.json");
  writeFileSync(overlay, JSON.stringify({ "contextFiles.enabled": false }));
  let r = await l.chat([
    "--config",
    overlay,
    "--service-tier=flex",
    "--prompt-cache-key",
    "k1",
    "--thinking",
    "high",
  ]);
  assert.equal(r.code, 0, r.err);
  assert.doesNotMatch(l.sent(), /RULE-OF-THE-PROJECT/);
  assert.equal(l.got.at(-1).body.service_tier, "flex");
  assert.equal(l.got.at(-1).body.prompt_cache_key, "k1");
  assert.equal(l.got.at(-1).body.reasoning_effort, "high");
  await l.chat([]);
  assert.match(l.sent(), /RULE-OF-THE-PROJECT/);
  r = await l.run(["chat", "--model", "stand/m", "--config", join(l.root, "none.json")]);
  assert.equal(r.code, 2);
});

test("--api-key is used for its provider", async (t) => {
  const l = await lab(t);
  let r = await l.chat(["--api-key", "run-key"], { AGENT_API_KEY: "other" });
  assert.equal(r.code, 0, r.err);
  assert.equal(l.got.at(-1).head.authorization, "Bearer run-key");
  r = await l.run(["chat", "--model", "m", "--api-key", "k", "--say", "x"]);
  assert.match(r.err, /must not go to another/);
});

test("sessions: a folder, an id, and going on", async (t) => {
  const l = await lab(t);
  const dir = join(l.root, "mine");
  const id = "0b7c1f3e-0000-4000-8000-000000000001";
  await l.chat(["--session-dir", dir, "--session-id", id]);
  assert.deepEqual(readdirSync(dir).filter((n) => n.endsWith(`-${id}`)).length, 1);
  await l.chat(["--session-dir", dir, "--session-id", id]);
  assert.equal(l.got.at(-1).body.messages.filter((m) => m.role === "user").length, 2);
  await l.chat(["--session-dir", dir, "-c"]);
  assert.equal(l.got.at(-1).body.messages.filter((m) => m.role === "user").length, 3);
  await l.chat(["--session-dir", dir, "-r", "0b7c1f3e"]);
  assert.equal(l.got.at(-1).body.messages.filter((m) => m.role === "user").length, 4);
  await l.chat(["--session-dir", dir, "--no-session"]);
});

test("omp's names for the folder, the model and the limits", async (t) => {
  const l = await lab(t);
  const r = await l.run([
    "chat",
    "--cwd",
    l.work,
    "--provider",
    "stand",
    "--model",
    "m2",
    "--max-time",
    "10m",
    "--max-cost",
    "1",
    "--warn-cost",
    "0.5",
    "--approval-mode",
    "yolo",
    "--say",
    "hi",
  ]);
  assert.equal(r.code, 0, r.err);
  assert.equal(l.got.at(-1).body.model, "m2");
});
