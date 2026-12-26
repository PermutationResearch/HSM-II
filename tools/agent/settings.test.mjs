// omp's settings that a chat starts with: model roles and presets, folders,
// tools and commands turned off.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BIN } from "./shop-bench.mjs";

async function lab(t) {
  const got = [];
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    got.push(JSON.parse(text));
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
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-set-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const work = join(root, "work");
  for (const h of [".claude", ".opencode", ".agents/skills/alpha"])
    mkdirSync(join(work, h.includes("skills") ? h : `${h}/commands`), { recursive: true });
  writeFileSync(join(work, ".claude/commands/one.md"), "FROM-CLAUDE\n");
  writeFileSync(join(work, ".opencode/commands/two.md"), "FROM-OPENCODE\n");
  writeFileSync(join(work, ".agents/skills/alpha/SKILL.md"), "---\ndescription: d\n---\nb\n");
  mkdirSync(join(root, "config"));
  mkdirSync(join(root, "extra"));
  const settings = (more = {}) =>
    writeFileSync(
      join(root, "config/config.json"),
      JSON.stringify({
        providers: { stand: { url: `http://127.0.0.1:${server.address().port}/v1` } },
        ...more,
      }),
    );
  settings();
  const env = {
    PATH: process.env.PATH,
    HOME: homedir(),
    AGENT_KEYCHAIN: process.env.AGENT_KEYCHAIN,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
  };
  const chat = async (input = "hello\n", words = [], model = ["--model", "stand/m"], more = {}) => {
    const r = await new Promise((done) => {
      const child = execFile(
        BIN,
        ["chat", work, ...model, ...words],
        { env: { ...env, ...more }, timeout: 60_000 },
        (e, out, err) => done({ code: e?.code ?? 0, out, err }),
      );
      child.stdin.end(input);
    });
    return r;
  };
  const tools = () => (got.at(-1).tools ?? []).map((x) => x.function.name);
  return { got, root, work, settings, chat, tools };
}

test("a role names the model: preset over modelRoles, flags over both", async (t) => {
  const l = await lab(t);
  l.settings({
    modelRoles: { default: "stand/plain" },
    modelPresets: {
      deep: { modelRoles: { default: "stand/deep" }, defaultThinkingLevel: "high" },
    },
  });
  await l.chat("a\n", [], []);
  assert.equal(l.got.at(-1).model, "plain");
  await l.chat("a\n", ["--preset", "deep"], []);
  assert.equal(l.got.at(-1).model, "deep");
  assert.equal(l.got.at(-1).reasoning_effort, "high");
  await l.chat("a\n", ["--preset", "deep", "--model", "stand/named"], []);
  assert.equal(l.got.at(-1).model, "named");
  const none = await l.chat("a\n", ["--preset", "nowhere"], []);
  assert.match(none.err, /no model preset nowhere/);
});

test("tools, pictures and the banner are turned off", async (t) => {
  const l = await lab(t);
  const first = await l.chat();
  assert.match(first.out, /\/help/);
  assert.ok(l.tools().includes("make_speech") && l.tools().includes("lsp"));
  l.settings({
    speechgen: { enabled: false },
    startup: { quiet: true },
  });
  const r = await l.chat();
  assert.doesNotMatch(r.out, /\/help/);
  assert.ok(!l.tools().includes("make_speech") && l.tools().includes("lsp"));
});

test("command folders and skill commands can be left out", async (t) => {
  const l = await lab(t);
  await l.chat("/one\n/two\n/alpha\n");
  assert.equal(l.got.length, 3);
  assert.match(JSON.stringify(l.got[1].messages.at(-1)), /FROM-OPENCODE/);
  l.settings({
    commands: { enableClaudeProject: false, enableOpencodeProject: false },
    skills: { enableSkillCommands: false },
  });
  const r = await l.chat("/one\n/two\n/alpha\n");
  assert.equal(l.got.length, 3, r.out);
  assert.match(r.out, /there is no \/one[^]*there is no \/two[^]*there is no \/alpha/);
});

test("folders, the budget and going on come from the settings", async (t) => {
  const l = await lab(t);
  l.settings({
    workspace: { additionalDirectories: [join(l.root, "extra")] },
    autoResume: true,
  });
  await l.chat("first\n");
  const r = await l.chat("second\n");
  assert.equal(r.code, 0, r.err);
  assert.equal(l.got.at(-1).messages.filter((m) => m.role === "user").length, 2);
  l.settings({ workspace: { additionalDirectories: [join(l.root, "gone")] } });
  assert.match((await l.chat()).err, /there is no folder/);
});
