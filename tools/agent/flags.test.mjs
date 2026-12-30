// omp's flags for `chat` and `ask`: what each changes in what the model is sent.
import assert from "node:assert/strict";
import { execFile, execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BIN } from "./shop-bench.mjs";
import { PTY } from "./chat-bench.mjs";

async function lab(t) {
  const got = [];
  const thinks = { calls: [], reasoning: "", refuse: 0 };
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    got.push({ head: req.headers, body: JSON.parse(text) });
    if (thinks.refuse > 0) {
      thinks.refuse -= 1;
      res.statusCode = 429;
      return res.end(
        JSON.stringify({ error: { message: "insufficient_quota: the key is used up" } }),
      );
    }
    res.setHeader("content-type", "text/event-stream");
    const reply = thinks.calls.shift();
    const delta = typeof reply === "function" ? reply(got.at(-1).body) : reply;
    if (delta && !got.at(-1).body.stream) {
      res.setHeader("content-type", "application/json");
      return res.end(JSON.stringify({ choices: [{ message: delta, finish_reason: "stop" }] }));
    }
    if (delta)
      return res.end(
        `data: ${JSON.stringify({ choices: [{ delta, finish_reason: "tool_calls" }] })}\n\ndata: [DONE]\n\n`,
      );
    if (thinks.reasoning)
      res.write(
        `data: ${JSON.stringify({ choices: [{ delta: { reasoning_content: thinks.reasoning } }] })}\n\n`,
      );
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
    CODE_INDEX_BIN: process.env.CODE_INDEX_BIN,
    HOME: homedir(),
    AGENT_KEYCHAIN: process.env.AGENT_KEYCHAIN,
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
  return { got, root, work, env, run, chat, sent, tools, thinks };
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
  // A template is filled with what the chat has, and a wrong one is refused.
  const template = join(l.root, "template");
  writeFileSync(
    template,
    '{% if "bash" in tools %}\nHas {{ toolRefs.bash }}: {{ skills | length }} {{ missing }}\n{% endif %}\n{% for s in skills %}\n- {{ s.name }}: {{ s.description }}\n{% endfor %}',
  );
  await l.chat(["--system-prompt-template", template]);
  assert.match(
    l.got.at(-1).body.messages[0].content,
    /^Has bash: 2\n- alpha: does alpha\n- beta: does beta/,
  );
  const asked = l.got.length;
  writeFileSync(template, "one\n{{ cwd | shout }}");
  r = await l.run([
    "chat",
    "--model",
    "stand/m",
    "--say",
    "hello",
    "--system-prompt-template",
    template,
  ]);
  assert.notEqual(r.code, 0);
  assert.match(r.err, /Unknown filter `shout` \(line 2:\d+: \{\{ cwd \| shout \}\}\)/);
  writeFileSync(template, " \n");
  r = await l.run([
    "chat",
    "--model",
    "stand/m",
    "--say",
    "hello",
    "--system-prompt-template",
    template,
  ]);
  assert.match(r.err, /template is empty|is empty/);
  r = await l.run([
    "chat",
    "--model",
    "stand/m",
    "--say",
    "hello",
    "--system-prompt-template",
    join(l.root, "gone"),
  ]);
  assert.match(r.err, /gone cannot be read/);
  r = await l.run([
    "chat",
    "--model",
    "stand/m",
    "--say",
    "hello",
    "--system-prompt",
    "X",
    "--system-prompt-template",
    join(l.root, "template"),
  ]);
  assert.notEqual(r.code, 0);
  assert.equal(l.got.length, asked);
  // SYSTEM.md beats SYSTEM_TEMPLATE.md beside it, and a wrong template is
  // left aside with a word.
  mkdirSync(join(l.root, "work/.agent"), { recursive: true });
  writeFileSync(join(l.root, "work/.agent/SYSTEM_TEMPLATE.md"), "FOUND {{ tools | length > 0 }}");
  await l.chat([]);
  assert.match(l.got.at(-1).body.messages[0].content, /^FOUND true/);
  writeFileSync(join(l.root, "work/.agent/SYSTEM.md"), "LITERAL {{ cwd }}");
  await l.chat([]);
  assert.match(l.got.at(-1).body.messages[0].content, /^LITERAL \{\{ cwd \}\}/);
  rmSync(join(l.root, "work/.agent/SYSTEM.md"));
  writeFileSync(join(l.root, "work/.agent/SYSTEM_TEMPLATE.md"), "{% nonsense %}");
  r = await l.chat([]);
  assert.equal(r.code, 0, r.err);
  assert.match(r.err, /SYSTEM_TEMPLATE\.md is not used: .*Unknown tag/);
  assert.match(l.got.at(-1).body.messages[0].content, /^You are a coding agent/);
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

test("-p takes the question, --goal starts in goal mode, --no-judge changes nothing", async (t) => {
  const l = await lab(t);
  let r = await l.run([
    "chat",
    "--model",
    "stand/m",
    "-p",
    "why so?",
    "--no-judge",
    "--no-spotlight",
  ]);
  assert.equal(r.code, 0, r.err);
  assert.match(l.sent(), /why so\?/);
  assert.equal((await l.run(["chat", "--model", "stand/m", "-p"])).code, 2);
  await l.run(["chat", "--model", "stand/m", "--goal", "tests pass"]);
  assert.match(l.sent(), /Work until this is reached[^"]*tests pass/);
});

test("--smol titles the chat, --no-title does not, --profile picks settings", async (t) => {
  const l = await lab(t);
  const models = () => l.got.map((x) => x.body.model);
  const config = join(l.root, "config/config.json");
  const kept = JSON.parse(readFileSync(config, "utf8"));
  writeFileSync(config, JSON.stringify({ ...kept, chat: { titles: "true" } }));
  await l.chat(["--smol", "stand/small"]);
  assert.ok(models().includes("small"), String(models()));
  const before = l.got.length;
  await l.chat(["--smol", "stand/small", "--no-title"]);
  assert.ok(!models().slice(before).includes("small"));
  mkdirSync(join(l.root, "config/profiles"));
  writeFileSync(join(l.root, "config/profiles/p.json"), '{"think":"high"}');
  await l.chat(["--profile", "p"]);
  assert.match(l.sent(), /"reasoning_effort":"high"/);
});

test("--add-dir, --offline, --no-rules and --tools change what is sent", async (t) => {
  const l = await lab(t);
  mkdirSync(join(l.root, "more"));
  await l.chat(["--add-dir", join(l.root, "more")]);
  assert.ok(l.sent().includes(join(l.root, "more")));
  await l.chat(["--web"]);
  assert.ok(l.tools().includes("web_search"));
  await l.chat(["--web", "--offline"]);
  assert.ok(!l.tools().includes("web_search"));
  mkdirSync(join(l.work, ".agent"), { recursive: true });
  writeFileSync(join(l.work, ".agent/RULES.md"), "RULE-KEPT-IN-VIEW\n");
  await l.chat([]);
  assert.match(l.sent(), /RULE-KEPT-IN-VIEW/);
  await l.chat(["--no-rules"]);
  assert.doesNotMatch(l.sent(), /RULE-KEPT-IN-VIEW/);
});

test("a pack of --plugin-dir and --agent-name choose the rules", async (t) => {
  const l = await lab(t);
  mkdirSync(join(l.root, "pack/rules"), { recursive: true });
  const rule = (name, agents) =>
    writeFileSync(
      join(l.root, `pack/rules/${name}.md`),
      `---\nalwaysApply: true\n${agents}---\nRULE-${name}\n`,
    );
  rule("all", "");
  rule("scout", "agents: scout\n");
  await l.chat(["--plugin-dir", join(l.root, "pack")]);
  assert.match(l.sent(), /RULE-all/);
  assert.doesNotMatch(l.sent(), /RULE-scout/);
  await l.chat(["--plugin-dir", join(l.root, "pack"), "--agent-name", "scout"]);
  assert.match(l.sent(), /RULE-scout/);
});

test("--provider-session-id is the provider's cache key, --no-session keeps nothing", async (t) => {
  const l = await lab(t);
  await l.chat(["--provider-session-id", "abc", "--no-session"]);
  assert.equal(l.got[0].body.prompt_cache_key, "abc");
  assert.equal((await l.run(["sessions"])).out, "");
  await l.chat([]);
  assert.match((await l.run(["sessions"])).out, /chat-/);
});

test("a chat started at home goes to an empty folder unless --allow-home", async (t) => {
  const l = await lab(t);
  const at = (more) =>
    new Promise((done) => {
      const child = execFile(
        BIN,
        ["chat", "--model", "stand/m", "--say", "hi", ...more],
        { env: { ...l.env, HOME: l.work, TMPDIR: l.root }, cwd: l.work, timeout: 60_000 },
        (e, out, err) => done({ out, err }),
      );
      child.stdin.end();
    });
  await at([]);
  assert.ok(readdirSync(l.root).some((n) => n.startsWith("agent-home-")));
  assert.doesNotMatch(l.sent(), /RULE-OF-THE-PROJECT/);
  await at(["--allow-home"]);
  assert.match(l.sent(), /RULE-OF-THE-PROJECT/);
});

test("--hide-thinking hides what the model thought, --print-thoughts shows it", async (t) => {
  const l = await lab(t);
  l.thinks.reasoning = "A-PRIVATE-THOUGHT";
  assert.match((await l.chat([])).out, /A-PRIVATE-THOUGHT/);
  assert.doesNotMatch((await l.chat(["--hide-thinking"])).out, /A-PRIVATE-THOUGHT/);
  assert.match((await l.chat(["--print-thoughts"])).out, /A-PRIVATE-THOUGHT/);
});

test("--auto-approve writes without asking, always-ask does not", async (t) => {
  const l = await lab(t);
  const write = (path) => ({
    tool_calls: [
      {
        index: 0,
        id: "c1",
        type: "function",
        function: { name: "write", arguments: JSON.stringify({ path, content: "x" }) },
      },
    ],
  });
  l.thinks.calls.push(write("a.txt"));
  await l.chat(["--auto-approve"]);
  assert.ok(existsSync(join(l.work, "a.txt")));
  l.thinks.calls.push(write("b.txt"));
  await l.chat(["--approval-mode", "always-ask"]);
  assert.ok(!existsSync(join(l.work, "b.txt")));
});

test("--export writes a session as a page, --fork and --resume take a path or a start of the name", async (t) => {
  const l = await lab(t);
  await l.chat(["--session-id", "0b7c1f3e-0000-4000-8000-000000000002"]);
  const name = readdirSync(join(l.root, "state")).find((n) => n.startsWith("chat-"));
  const r = await l.run(["chat", "--export", name]);
  assert.equal(r.code, 0, r.err);
  assert.match(readFileSync(join(l.work, `${name}.html`), "utf8"), /<!doctype html>[^]*hello/i);
  rmSync(join(l.work, `${name}.html`));
  const by = await l.run(["chat", "--export", join(l.root, "state", name, "turns.jsonl")]);
  assert.equal(by.code, 0, by.err);
  assert.match(readFileSync(join(l.work, `${name}.html`), "utf8"), /hello/i);
  await l.chat(["--fork", name]);
  assert.equal(readdirSync(join(l.root, "state")).filter((n) => n.startsWith("chat-")).length, 2);
});

test("--from-claude imports, --no-pty starts commands without a terminal", async (t) => {
  const l = await lab(t);
  const r = await l.run(["chat", "--from-claude"], { HOME: l.root });
  assert.equal(r.code, 2);
  assert.match(r.err, /claude/i);
  const agy = await l.run(["chat", "--from-agy"], {
    HOME: l.root,
    ANTIGRAVITY_GEMINI_DIR: join(l.root, "none"),
  });
  assert.equal(agy.code, 2);
  assert.match(agy.err, /Antigravity|agy/i);
  const call = {
    tool_calls: [
      {
        index: 0,
        id: "c1",
        type: "function",
        function: {
          name: "bash",
          arguments: JSON.stringify({
            command: "test -t 1 && echo TTY || echo NOTTY",
            terminal: true,
          }),
        },
      },
    ],
  };
  l.thinks.calls.push(call);
  await l.chat(["--auto-approve"]);
  assert.match(l.sent(), /"content":"TTY/);
  l.thinks.calls.push(call);
  await l.chat(["--auto-approve", "--no-pty"]);
  assert.match(l.sent(), /"content":"NOTTY/);
});

test("commit asks the model to commit, with the context, and a dry run changes nothing", async (t) => {
  const l = await lab(t);
  const ran = await l.run(["commit", "--model", "stand/m", "-c", "the reason", "--no-changelog"]);
  assert.equal(ran.code, 1, ran.err + ran.out);
  assert.match(ran.err, /nothing was committed/);
  assert.match(l.sent(), /Commit what has changed here[^]*Leave CHANGELOG files[^]*the reason/);
  l.thinks.calls.push({
    tool_calls: [
      {
        index: 0,
        id: "c1",
        type: "function",
        function: { name: "write", arguments: '{"path":"made.txt","content":"x"}' },
      },
    ],
  });
  const dry = await l.run(["commit", "--model", "stand/m", "--dry-run"]);
  assert.equal(dry.code, 0, dry.err + dry.out);
  assert.match(l.sent(), /Commit nothing/);
  assert.ok(!existsSync(join(l.work, "made.txt")));
  assert.equal((await l.run(["commit", "--legacy"])).code, 2);
});

test("compress writes only a draft that lost nothing", async (t) => {
  const l = await lab(t);
  const file = join(l.work, "long.md");
  writeFileSync(file, "please, if you would be so kind, keep PORT 8080\n");
  const say = (content) => ({ content });
  l.thinks.calls.push(say("PORT 8080"), say("NOTHING"));
  const ran = await l.run(["compress", "long.md", "--model", "stand/m", "-i"]);
  assert.equal(ran.code, 0, ran.err);
  assert.equal(readFileSync(file, "utf8"), "PORT 8080\n");
  l.thinks.calls.push(say("PORT"), say("the number 8080"));
  const lost = await l.run(["compress", "long.md", "--model", "stand/m", "-i", "-r", "1"]);
  assert.equal(lost.code, 1);
  assert.match(lost.err, /not approved[^]*8080/);
  assert.equal(readFileSync(file, "utf8"), "PORT 8080\n");
});

test("find judges passages with the model", async (t) => {
  const l = await lab(t);
  execFileSync("git", ["init", "-q"], { cwd: l.work });
  writeFileSync(join(l.work, "retry.js"), "function retryRequest() {}\n");
  // Names and sketches are batched. Full passages arrive in parallel, in either order.
  const shortlist = { content: '{"1":0.9,"2":0.9}' };
  const judge = ({ messages }) => ({
    content: messages.at(-1).content.includes("function retryRequest") ? '{"1":0.9}' : '{"1":0}',
  });
  l.thinks.calls.push(shortlist, shortlist, judge, judge);
  const r = await l.run(["find", "retryRequest", "--model", "stand/m", "-q"]);
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /1 hit[^]*retry\.js/);
  assert.doesNotMatch(r.out, /AGENTS\.md/);
});

test("find --hidden, --json and -q", async (t) => {
  const l = await lab(t);
  execFileSync("git", ["init", "-q"], { cwd: l.work });
  writeFileSync(join(l.work, "retry.js"), "function retryRequest() {}\n");
  mkdirSync(join(l.work, ".conf"));
  writeFileSync(join(l.work, ".conf/again.js"), "function retryRequest() {}\n");
  const yes = {
    content: JSON.stringify(Object.fromEntries([1, 2, 3, 4, 5, 6].map((n) => [n, 0.9]))),
  };
  const ask = async (...more) => {
    l.thinks.calls.length = 0;
    l.thinks.calls.push(...Array(8).fill(yes));
    const r = await l.run(["find", "retryRequest", "--model", "stand/m", "--json", ...more]);
    assert.equal(r.code, 0, r.err);
    return r;
  };
  const seen = await ask();
  assert.match(seen.err, /asking the judge/);
  const found = JSON.parse(seen.out);
  const names = (x) => x.hits.map((h) => h.rel);
  assert.ok(names(found).includes("retry.js") && !names(found).includes(".conf/again.js"));
  assert.ok(found.hits[0].ranges[0].start === 1 && found.stats.requests > 0);
  const all = await ask("--hidden", "-q");
  assert.equal(all.err, "");
  assert.ok(names(JSON.parse(all.out)).includes(".conf/again.js"), all.out);
  // omp takes `omp://` for the folder: its manual, ours here.
  l.thinks.calls.push(...Array(8).fill(yes));
  const manual = await l.run([
    "find",
    "saved chats",
    "omp://",
    "--model",
    "stand/m",
    "--json",
    "-q",
  ]);
  assert.equal(manual.code, 0, manual.err);
  assert.ok(!names(JSON.parse(manual.out)).includes("retry.js"), manual.out);
});

test("--hook and --trusted-extension load an extension", async (t) => {
  const l = await lab(t);
  const file = join(l.work, "hi.js");
  writeFileSync(
    file,
    `export default (pi) => pi.registerTool({ name: "hi_there", description: "Says hi",
      parameters: { type: "object", properties: {} }, execute: async () => ({ content: [] }) });\n`,
  );
  await l.chat([]);
  assert.ok(!l.tools().includes("hi_there"));
  for (const flag of ["--hook", "--trusted-extension"]) {
    await l.chat([flag, file]);
    assert.ok(l.tools().includes("hi_there"), flag);
  }
});

test("a system prompt template is filled with rules, context files, URLs and MCP tools", async (t) => {
  const l = await lab(t);
  const at = join(l.root, "server.mjs");
  writeFileSync(
    at,
    `import { createInterface } from "node:readline";
createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method } = JSON.parse(line);
  if (id === undefined) return;
  const result = method === "tools/list" ? { tools: [{ name: "go", description: "GOES-FAR", inputSchema: { type: "object" } }] }
    : { protocolVersion: "2025-06-18", capabilities: { tools: {} }, serverInfo: { name: "s", version: "1" } };
  console.log(JSON.stringify({ jsonrpc: "2.0", id, result }));
});
`,
  );
  const mcp = join(l.root, "mcp.json");
  writeFileSync(
    mcp,
    JSON.stringify({ mcpServers: { one: { command: process.execPath, args: [at] } } }),
  );
  mkdirSync(join(l.root, "pack/rules"), { recursive: true });
  writeFileSync(join(l.root, "pack/rules/hello.md"), "---\nalwaysApply: true\n---\nSay hello.\n");
  writeFileSync(
    join(l.root, "pack/rules/style.md"),
    '---\ndescription: Style of tests\nglobs: ["*.test.ts", "*.spec.ts"]\n---\nTests are small.\n',
  );
  const template = join(l.root, "template");
  writeFileSync(
    template,
    [
      '{% for r in rules %}RULE {{ r.name }}|{{ r.description }}|{{ r.globs | join(",") }}|{{ r.content }}{% endfor %}',
      "{% for r in alwaysApplyRules %}ALWAYS {{ r.name }}|{{ r.content }}{% endfor %}",
      "{% for f in contextFiles %}FILE {{ f.path }}|{{ f.depth }}|{{ f.content | trim }}{% endfor %}",
      '{% if "one__go" in tools %}HAS-MCP{% endif %}',
      "{% for u in internalUrls %}{{ u }}\n{% endfor %}",
      "INVENTORY[{{ toolInventory }}]",
    ].join("\n"),
  );
  const args = [
    "--mcp",
    mcp,
    "--plugin-dir",
    join(l.root, "pack"),
    "--system-prompt-template",
    template,
  ];
  let r = await l.chat(args);
  assert.equal(r.code, 0, r.err);
  let said = l.got.at(-1).body.messages[0].content;
  assert.match(
    said,
    /RULE style\|Style of tests\|\*\.test\.ts,\*\.spec\.ts\|Tests are small\./,
    said,
  );
  assert.match(said, /ALWAYS hello\|Say hello\./, said);
  assert.match(said, /FILE \S*work\/AGENTS\.md\|0\|RULE-OF-THE-PROJECT/, said);
  assert.match(said, /HAS-MCP/, said);
  assert.match(said, /skill:\/\/<name>/, said);
  assert.match(said, /INVENTORY\[\]/, "inventory without the setting");
  // With the descriptions in the prompt, the template places them, once.
  r = await l.run(["config", "set", "inlineToolDescriptors", "on"]);
  assert.equal(r.code, 0, r.err);
  await l.chat(args);
  said = l.got.at(-1).body.messages[0].content;
  assert.match(said, /INVENTORY\[## bash\n/, said);
  const after = said.slice(said.indexOf("skill://<name>"));
  assert.equal(
    said.split("GOES-FAR").length,
    2,
    `${said.split("GOES-FAR").length} ${after.slice(-1500)}`,
  );
  // Only a tool the chat adds after the template is filled is told apart.
  const [, added = ""] = said.split("What the tools do:");
  assert.doesNotMatch(added, /## (bash|read|one__go)\n/);
});

test("--only-mcp offers only the servers named", async (t) => {
  const l = await lab(t);
  const at = join(l.root, "server.mjs");
  writeFileSync(
    at,
    `import { createInterface } from "node:readline";
createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method } = JSON.parse(line);
  if (id === undefined) return;
  const result = method === "tools/list" ? { tools: [{ name: "go", inputSchema: { type: "object" } }] }
    : { protocolVersion: "2025-06-18", capabilities: { tools: {} }, serverInfo: { name: "s", version: "1" } };
  console.log(JSON.stringify({ jsonrpc: "2.0", id, result }));
});
`,
  );
  const server = { command: process.execPath, args: [at] };
  const file = join(l.root, "mcp.json");
  writeFileSync(file, JSON.stringify({ mcpServers: { one: server, two: server } }));
  await l.chat(["--mcp", file]);
  assert.ok(l.tools().includes("one__go") && l.tools().includes("two__go"), l.tools().join());
  await l.chat(["--mcp", file, "--only-mcp", "two"]);
  assert.ok(!l.tools().includes("one__go") && l.tools().includes("two__go"), l.tools().join());
  const at2 = join(l.root, "config/config.json");
  const conf = JSON.parse(readFileSync(at2, "utf8"));
  writeFileSync(at2, JSON.stringify({ ...conf, mcp: { allowedServers: ["one"] } }));
  await l.chat(["--mcp", file]);
  assert.ok(l.tools().includes("one__go") && !l.tools().includes("two__go"), l.tools().join());
});

test("--plan names the planner, and --models what /model next goes round", async (t) => {
  const l = await lab(t);
  await l.run([
    "chat",
    "--model",
    "stand/m",
    "--plan",
    "stand/planner",
    "--say",
    "/plan look around",
  ]);
  assert.equal(l.got.at(-1).body.model, "planner");
  const r = await l.run([
    "chat",
    "--model",
    "stand/m",
    "--models",
    "stand/a,stand/b",
    "--say",
    "/model next",
  ]);
  assert.match(r.out + r.err, /stand\/a/);
});

test("--prewalk and --prewalk-into hand the work to another model at the first change", async (t) => {
  const l = await lab(t);
  const write = { name: "write", arguments: JSON.stringify({ path: "x.txt", content: "x" }) };
  // The handoff waits for a list of steps, then the first change.
  const todo = { name: "todo", arguments: JSON.stringify({ op: "init", items: ["write x"] }) };
  for (const [id, call] of [todo, write].entries())
    l.thinks.calls.push({
      tool_calls: [{ index: 0, id: `${id}`, type: "function", function: call }],
    });
  await l.chat(["--prewalk", "--prewalk-into", "stand/cheap", "--auto-approve"]);
  assert.equal(l.got.at(-1).body.model, "cheap", JSON.stringify(l.got.map((x) => x.body.model)));
});

test("--no-prewalk keeps the model, even where prewalk is set", async (t) => {
  const l = await lab(t);
  writeFileSync(
    join(l.root, "config/config.json"),
    JSON.stringify({
      providers: {
        stand: JSON.parse(readFileSync(join(l.root, "config/config.json"), "utf8")).providers.stand,
      },
      prewalk: { enabled: true, into: "stand/cheap" },
    }),
  );
  const write = { name: "write", arguments: JSON.stringify({ path: "x.txt", content: "x" }) };
  // The handoff waits for a list of steps, then the first change.
  const todo = { name: "todo", arguments: JSON.stringify({ op: "init", items: ["write x"] }) };
  for (const [id, call] of [todo, write].entries())
    l.thinks.calls.push({
      tool_calls: [{ index: 0, id: `${id}`, type: "function", function: call }],
    });
  await l.chat(["--no-prewalk", "--auto-approve"]);
  assert.equal(l.got.at(-1).body.model, "m");
});

test("commit adds the changelog line itself and pushes only a side branch unasked", async (t) => {
  const l = await lab(t);
  const git = (...a) =>
    execFileSync("git", a, { cwd: l.work, encoding: "utf8", stdio: "pipe" }).trim();
  const bare = join(l.root, "far.git");
  execFileSync("git", ["init", "-q", "--bare", "-b", "main", bare]);
  git("init", "-q", "-b", "main");
  git("config", "user.name", "a");
  git("config", "user.email", "a@b");
  writeFileSync(join(l.work, "CHANGELOG.md"), "# Changes\n\n## [Unreleased]\n\n- old\n");
  git("add", "CHANGELOG.md");
  git("commit", "-qm", "start");
  git("remote", "add", "origin", bare);
  git("push", "-q", "origin", "main");
  const commits = (name) => {
    const add = `echo x > ${name} && git add ${name} && git commit -qm "add ${name}"`;
    const call = { name: "bash", arguments: JSON.stringify({ command: add }) };
    l.thinks.calls.push({ tool_calls: [{ index: 0, id: name, type: "function", function: call }] });
  };
  git("checkout", "-q", "-b", "side");
  commits("one");
  let r = await l.run(["commit", "--model", "stand/m", "--push"]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(
    git("show", "HEAD:CHANGELOG.md"),
    "# Changes\n\n## [Unreleased]\n\n- add one\n- old",
  );
  assert.equal(git("rev-list", "--count", "main..HEAD"), "1");
  assert.equal(
    git("ls-remote", "origin", "refs/heads/side").split("\t")[0],
    git("rev-parse", "HEAD"),
  );
  git("checkout", "-q", "main");
  const far = git("ls-remote", "origin", "refs/heads/main");
  commits("two");
  r = await l.run(["commit", "--model", "stand/m", "--push", "--no-changelog"]);
  assert.equal(r.code, 1, r.err + r.out);
  assert.match(r.err, /default branch, so it was not pushed/);
  assert.equal(git("ls-remote", "origin", "refs/heads/main"), far);
  assert.equal(git("show", "HEAD:CHANGELOG.md"), "# Changes\n\n## [Unreleased]\n\n- old");
});

test("a used-up key passes to the next account, and /review goes to the slow model", async (t) => {
  const l = await lab(t);
  const at = join(l.root, "config/config.json");
  const conf = JSON.parse(readFileSync(at, "utf8"));
  conf.providers.stand.accounts = ["a", "b"];
  writeFileSync(at, JSON.stringify(conf));
  for (const name of ["a", "b"]) {
    const added = spawnSync(BIN, ["key", "add", "stand", name], {
      env: l.env,
      input: `sk-${name}\n`,
    });
    assert.equal(added.status, 0, `${added.stderr}`);
  }
  l.thinks.refuse = 1;
  const r = await l.chat([]);
  assert.match(r.out + r.err, /going on with the account [ab]/);
  assert.doesNotMatch(r.out + r.err, /sk-[ab]/);
  assert.notEqual(l.got.at(-1).head.authorization, l.got.at(-2).head.authorization);
  await l.run(["chat", "--model", "stand/m", "--slow", "stand/slow", "--say", "/review"]);
  assert.equal(l.got.at(-1).body.model, "slow");
});

// Settings under omp's names. Each is shown to change what is sent.
const configure = (l, settings) => {
  const at = join(l.root, "config/config.json");
  const conf = JSON.parse(readFileSync(at, "utf8"));
  const providers = { stand: conf.providers.stand, ...settings.providers };
  writeFileSync(at, JSON.stringify({ ...settings, providers }));
};
const skill = (folder, name) => {
  mkdirSync(join(folder, name), { recursive: true });
  writeFileSync(
    join(folder, name, "SKILL.md"),
    `---\nname: ${name}\ndescription: SKILL-${name}\n---\nDo ${name}.\n`,
  );
};

test("the skill settings choose which folders are read", async (t) => {
  const l = await lab(t);
  const home = join(l.root, "home");
  for (const [folder, name] of [
    [join(l.work, ".claude/skills"), "pclaude"],
    [join(l.work, ".agents/skills"), "pagents"],
    [join(l.work, ".omp/skills"), "pomp"],
    [join(home, ".agents/skills"), "uagents"],
    [join(home, ".omp/skills"), "uomp"],
    [join(l.root, "mine"), "custom"],
  ])
    skill(folder, name);
  const seen = async (skills) => {
    configure(l, { skills });
    // With AGENT_CONFIG set, nothing else of the person's is read.
    mkdirSync(join(home, ".config/agent"), { recursive: true });
    writeFileSync(
      join(home, ".config/agent/config.json"),
      readFileSync(join(l.root, "config/config.json")),
    );
    await l.chat([], { HOME: home, AGENT_CONFIG: undefined });
    return ["pclaude", "pagents", "pomp", "uagents", "uomp", "custom"].filter((n) =>
      l.sent().includes(`SKILL-${n}`),
    );
  };
  const all = ["pclaude", "pagents", "pomp", "uagents", "uomp"];
  const without = (n) => all.filter((x) => x !== n);
  assert.deepEqual(await seen({}), all);
  assert.deepEqual(await seen({ enableClaudeProject: false }), without("pclaude"));
  assert.deepEqual(await seen({ enableAgentsProject: false }), without("pagents"));
  assert.deepEqual(await seen({ enablePiProject: false }), without("pomp"));
  assert.deepEqual(await seen({ enableAgentsUser: false }), without("uagents"));
  assert.deepEqual(await seen({ enablePiUser: false }), without("uomp"));
  assert.deepEqual(await seen({ customDirectories: [join(l.root, "mine")] }), [...all, "custom"]);
  assert.deepEqual(await seen({ ignoredSkills: ["p*"] }), ["uagents", "uomp"]);
});

test("contextFiles.extra, web_search.enabled and images.blockImages", async (t) => {
  const l = await lab(t);
  writeFileSync(join(l.root, "extra.md"), "EXTRA-RULE\n");
  configure(l, { contextFiles: { extra: [join(l.root, "extra.md")] } });
  await l.chat([]);
  assert.match(l.sent(), /EXTRA-RULE/);
  configure(l, {});
  await l.chat(["--web"]);
  assert.ok(l.tools().includes("web_search"), l.tools().join());
  configure(l, { web_search: { enabled: false } });
  await l.chat(["--web"]);
  assert.ok(!l.tools().includes("web_search"), l.tools().join());
  const png =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
  writeFileSync(join(l.work, "dot.png"), Buffer.from(png, "base64"));
  const look = async (images) => {
    configure(l, { images, chat: { pictures: true } });
    const read = { name: "read", arguments: JSON.stringify({ path: "dot.png" }) };
    l.thinks.calls.push({ tool_calls: [{ index: 0, id: "r", type: "function", function: read }] });
    await l.chat([]);
    return l.sent().includes("data:image/");
  };
  assert.equal(await look({}), true);
  assert.equal(await look({ blockImages: true }), false);
});

test("cacheRetention, fireworksTier and omp entries under providers", async (t) => {
  const l = await lab(t);
  const at = join(l.root, "config/config.json");
  const url = JSON.parse(readFileSync(at, "utf8")).providers.stand.url;
  configure(l, {
    providers: {
      fireworks: { url, key_env: "AGENT_API_KEY" },
      fireworksTier: "priority",
      anthropic: { serverSideFallback: false },
      streamIdleTimeoutSeconds: 30,
    },
  });
  const env = { AGENT_API_KEY: "sk-x" };
  const r = await l.run(["chat", "--model", "fireworks/f", "--say", "hello"], env);
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.got.at(-1).body.service_tier, "priority");
  for (const [cacheRetention, want] of [
    ["long", { type: "ephemeral", ttl: "1h" }],
    ["none", undefined],
  ]) {
    configure(l, {
      providers: { it: { url, api: "anthropic", key_env: "AGENT_API_KEY" }, cacheRetention },
    });
    await l.run(["chat", "--model", "it/claude-x", "--say", "hello"], env);
    assert.deepEqual(l.got.at(-1).body.cache_control, want, cacheRetention);
  }
});

test("--resume takes the path of a session file or the start of its name, and asks without one", async (t) => {
  const l = await lab(t);
  await l.chat(["--session-id", "77aa0000-0000-4000-8000-000000000003"]);
  const name = readdirSync(join(l.root, "state")).find((n) => n.startsWith("chat-"));
  const file = join(l.root, "state", name, "turns.jsonl");
  const said = () => readFileSync(file, "utf8").trim().split("\n").length;
  await l.chat(["--resume", file]);
  assert.equal(said(), 2);
  await l.chat(["--session", name.slice(0, -4)]);
  assert.equal(said(), 3);
  await l.chat(["-r", "77aa0000"]);
  assert.equal(said(), 4);
  // Without a word it asks which; with nobody to ask it takes the last.
  await l.chat(["--resume"]);
  assert.equal(said(), 5);
  const wrong = await l.run(["chat", "--resume", join(l.root, "none.jsonl")]);
  assert.match(wrong.err, /there is no session file/);
});

test("a bare --resume in a terminal lists the chats to choose from", async (t) => {
  const l = await lab(t);
  for (const say of ["first question", "second question"])
    await l.run(["chat", "--model", "stand/m", "--say", say]);
  const out = await new Promise((done) => {
    const keys = JSON.stringify([
      ["Go to", "first"],
      ["first question", "\r"],
      ["› ", "/quit\r"],
    ]);
    const words = ["chat", "--model", "stand/m", "--resume"];
    const child = spawn("python3", ["-c", PTY, keys, BIN, ...words], {
      cwd: l.work,
      env: { ...l.env, TERM: "xterm" },
    });
    let text = "";
    for (const s of [child.stdout, child.stderr])
      s.setEncoding("utf8").on("data", (x) => (text += x));
    child.on("close", () => done(text));
  });
  assert.match(out, /Go to[^]*first question/);
});

test("--tools takes omp's names, and a bare --advisor turns the advisor on", async (t) => {
  const l = await lab(t);
  await l.chat(["--tools", "read,grep"]);
  assert.deepEqual(l.tools().sort(), ["code_grep", "read"]);
  writeFileSync(
    join(l.root, "config/config.json"),
    JSON.stringify({
      providers: {
        stand: JSON.parse(readFileSync(join(l.root, "config/config.json"))).providers.stand,
      },
      advisor: { model: "stand/advising" },
    }),
  );
  await l.chat([]);
  assert.ok(!l.got.some((x) => x.body.model === "advising"));
  await l.chat(["--advisor"]);
  assert.ok(l.got.some((x) => x.body.model === "advising"));
  // Offline asks no model that was named for work beside the chat.
  const before = l.got.length;
  await l.chat(["--advisor", "--offline"]);
  assert.ok(!l.got.slice(before).some((x) => x.body.model === "advising"));
});

test("--tools takes the built-in names omp lists", async (t) => {
  const l = await lab(t);
  const file = join(l.root, "config/config.json");
  const config = JSON.parse(readFileSync(file));
  const on = { enabled: true };
  writeFileSync(
    file,
    JSON.stringify({ ...config, checkpoint: on, autolearn: on, astGrep: on, todo: on }),
  );
  // Without `task`, which wants --helpers, and `ask`, which wants a person.
  const names = ["read", "edit", "write", "bash", "grep", "glob", "eval", "wait", "todo"];
  names.push("lsp", "ast_edit", "ast_grep", "checkpoint", "rewind", "learn", "manage_skill");
  await l.chat(["--tools", names.join(",")]);
  const got = l.tools();
  const missing = names.filter((n) => !got.includes(n === "grep" ? "code_grep" : n));
  assert.deepEqual([missing, got.length <= names.length], [[], true], got.join(" "));
});
