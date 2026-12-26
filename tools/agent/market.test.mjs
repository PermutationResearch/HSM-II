// Plugins from marketplaces, in the format of Claude Code and omp.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const files = (at, all) => {
  for (const [name, text] of Object.entries(all)) {
    mkdirSync(join(at, name, ".."), { recursive: true });
    writeFileSync(join(at, name), typeof text === "string" ? text : JSON.stringify(text));
  }
};
const skill = (about, more = "") => `---\ndescription: ${about}\n---\n${more}`;
const git = (at, ...words) => execFileSync("git", words, { cwd: at, encoding: "utf8" }).trim();
const repo = (at, all) => {
  files(at, all);
  git(at, "init", "-q");
  git(at, "add", ".");
  git(at, "commit", "-qm", "x");
  return git(at, "rev-parse", "HEAD");
};

/** A chat bench whose GitHub is a folder. */
async function bench(t, steps = [{ say: "ok" }]) {
  const l = await lab(t, steps);
  const hub = join(l.root, "hub");
  l.hub = (name) => join(hub, `${name}.git`);
  Object.assign(l.env, {
    GIT_CONFIG_COUNT: "1",
    GIT_CONFIG_KEY_0: `url.${hub}/.insteadOf`,
    GIT_CONFIG_VALUE_0: "https://github.com/",
  });
  l.pack = (...words) => {
    const r = spawnSync(BIN, ["pack", ...words], { cwd: l.src, env: l.env, encoding: "utf8" });
    return { code: r.status, out: r.stdout, all: r.stdout + r.stderr };
  };
  l.at = (...p) => join(l.env.AGENT_CONFIG, ...p);
  return l;
}
const list = (plugins, more = {}) => ({ name: "shop", owner: { name: "Ann" }, plugins, ...more });

test("a plugin of a GitHub marketplace brings skill, command, helper and server", async (t) => {
  const l = await bench(t);
  repo(l.hub("ann/shop"), {
    ".claude-plugin/marketplace.json": list([
      {
        name: "tidy",
        source: "./plugins/tidy",
        description: "Tidies up",
        version: "1.0.0",
        category: "work",
      },
      { name: "Tidy", source: "./plugins/tidy" },
      { name: "bad name", source: "./x" },
      { name: "out", source: "./../../.." },
    ]),
    "plugins/tidy/.claude-plugin/plugin.json": { name: "tidy", mcpServers: "./servers.json" },
    "plugins/tidy/servers.json": {
      far: { command: "${CLAUDE_PLUGIN_ROOT}/bin/serve", args: ["--x"], disabled: true },
    },
    "plugins/tidy/skills/sweep/SKILL.md": skill("how to sweep"),
    "plugins/tidy/commands/sweep-all.md": "run ${CLAUDE_PLUGIN_ROOT}/bin/sweep on $1",
    "plugins/tidy/agents/sweeper.md": skill("sweeps for you"),
    "plugins/tidy/hooks/hooks.json": {},
  });
  assert.match(l.pack("market", "add", "ann/shop").all, /added shop, with 2 plugins/);
  assert.match(l.pack("market").out, /^shop {2}ann\/shop\n$/);
  assert.match(l.pack("market", "add", "ann/shop").all, /there is a marketplace shop already/);
  assert.equal(l.pack("find", "tidies", "WORK").out, "tidy@shop  Tidies up (work)\n");
  assert.match(l.pack("add", "tidy@shop", "--dry-run").all, /would add tidy@shop/);
  assert.ok(!existsSync(l.at("packs")));
  const r = l.pack("add", "tidy@shop");
  assert.equal(r.code, 0, r.all);
  assert.match(r.all, /MCP server far is: \/\S+\/packs\/tidy\/bin\/serve --x/);
  assert.match(r.all, /not used: hooks\/hooks\.json/);
  assert.match(l.pack().out, /^tidy@shop 1\.0\.0 {2}skills, commands, agents, mcp\.json\n$/);
  const said = await l.pipe("/sweep-all here\n");
  assert.equal(said.code, 0, said.err);
  const { messages } = l.asked[0].body;
  assert.match(messages[0].content, /sweep: how to sweep/);
  assert.match(messages.at(-1).content, /run \/\S+\/packs\/tidy\/bin\/sweep on here/);
  assert.match(l.pack("add", "tidy@shop").all, /there is a pack tidy already; --force/);
  assert.match(l.pack("add", "out@shop").all, /leads out of the marketplace/);
  assert.match(l.pack("add", "none@shop").all, /has no plugin none/);
  assert.match(l.pack("add", "tidy@none").all, /no marketplace none/);
  assert.equal(l.pack("market", "remove", "shop").code, 0);
  assert.match(l.pack().out, /tidy@shop/);
  assert.equal(l.pack("remove", "tidy@shop").code, 0);
  assert.equal(l.pack().out, "");
});

test("plugins from other places: a commit, a branch, a part, a shared folder", async (t) => {
  const l = await bench(t);
  const one = l.hub("bob/one");
  const first = repo(one, {
    "skills/a/SKILL.md": skill("first"),
    "package.json": { version: "3.1.0" },
  });
  git(one, "checkout", "-qb", "next");
  files(one, { "skills/a/SKILL.md": skill("second") });
  git(one, "commit", "-qam", "y");
  repo(l.hub("bob/many"), { "parts/two/skills/b/SKILL.md": skill("two"), "secret.txt": "x" });
  const own = join(l.root, "own");
  files(own, {
    ".omp-plugin/marketplace.json": list(
      [
        { name: "pinned", source: { source: "github", repo: "bob/one", sha: first } },
        {
          name: "branch",
          source: { source: "url", url: "https://github.com/bob/one.git", ref: "next" },
        },
        {
          name: "part",
          source: {
            source: "git-subdir",
            url: "https://github.com/bob/many.git",
            path: "parts/two",
          },
        },
        { name: "bare", source: "bare" },
        { name: "picked", source: "./", skills: ["./all/x"], strict: false },
        { name: "npm", source: { source: "npm", package: "x" } },
        { name: "linked", source: "./linked" },
      ],
      { metadata: { pluginRoot: "./plugins" } },
    ),
    "plugins/bare/commands/hi.md": "hi",
    "all/x/SKILL.md": skill("x"),
    "all/y/SKILL.md": skill("y"),
    "skills/z/SKILL.md": skill("z"),
    "linked/skills/s/SKILL.md": skill("s"),
  });
  symlinkSync("/etc/passwd", join(own, "linked", "skills", "s", "more.md"));
  assert.match(l.pack("market", "add", own).all, /with 7 plugins/);
  for (const n of ["pinned", "branch", "part", "bare", "picked"]) {
    const r = l.pack("add", `${n}@shop`);
    assert.equal(r.code, 0, r.all);
  }
  const has = (...p) => readFileSync(l.at("packs", ...p), "utf8");
  assert.match(has("pinned", "skills/a/SKILL.md"), /first/);
  assert.match(l.pack().out, /pinned@shop 3\.1\.0/);
  assert.match(has("branch", "skills/a/SKILL.md"), /second/);
  assert.match(has("part", "skills/b/SKILL.md"), /two/);
  assert.ok(!existsSync(l.at("packs", "part", "secret.txt")));
  assert.equal(has("bare", "commands/hi.md"), "hi");
  assert.ok(existsSync(l.at("packs", "picked", "skills/x/SKILL.md")));
  assert.ok(!existsSync(l.at("packs", "picked", "skills/z")));
  assert.match(l.pack("add", "npm@shop").all, /package of npm/);
  assert.match(l.pack("add", "linked@shop").all, /left out skills\/s\/more\.md/);
  assert.ok(existsSync(l.at("packs", "linked", "skills/s/SKILL.md")));
});

test("later versions are found and put in place, on or off, here or everywhere", async (t) => {
  const l = await bench(t);
  const at = join(l.root, "own");
  const write = (a, b, about) =>
    files(at, {
      ".claude-plugin/marketplace.json": list([
        { name: "a", source: "./a", version: a },
        { name: "b", source: "./b", version: b },
        { name: "c", source: "./c" },
      ]),
      "a/skills/a/SKILL.md": skill(about),
      "b/skills/b/SKILL.md": skill(about),
      "c/skills/c/SKILL.md": skill(about),
    });
  write("1.9.0", "2.0.0-beta.2", "old");
  l.pack("market", "add", at);
  for (const w of [["a"], ["b"], ["c"], ["a", "--scope", "project"]])
    assert.equal(l.pack("add", `${w[0]}@shop`, ...w.slice(1)).code, 0);
  assert.equal(l.pack("off", "b").code, 0);
  assert.match(l.pack("off", "a").all, /say --scope user or --scope project/);
  write("1.10.0", "2.0.0", "new");
  assert.equal(l.pack("upgrade", "--dry-run").out, "");
  assert.equal(l.pack("market", "update").code, 0);
  assert.deepEqual(l.pack("upgrade", "--dry-run").out.trim().split("\n"), [
    "a@shop (this project)  1.9.0 -> 1.10.0",
    "a@shop  1.9.0 -> 1.10.0",
    "b@shop  2.0.0-beta.2 -> 2.0.0",
  ]);
  const shown = await l.type([["later version", "/quit\r"]]);
  assert.match(shown.out, /3 packs have a later version/);
  assert.equal(l.pack("upgrade").code, 0);
  assert.equal(l.pack("upgrade", "--dry-run").out, "");
  assert.match(l.pack().out, /b@shop 2\.0\.0 .* off/);
  assert.match(readFileSync(l.at("packs", "c", "skills/c/SKILL.md"), "utf8"), /old/);
  assert.equal(l.pack("upgrade", "c@shop").code, 0);
  assert.match(readFileSync(l.at("packs", "c", "skills/c/SKILL.md"), "utf8"), /new/);
  // What is for one project is not there for others.
  assert.equal(l.pack("remove", "a", "--scope", "user").code, 0);
  const other = join(l.root, "other");
  mkdirSync(join(other, ".git"), { recursive: true });
  assert.ok(!l.pack("list", "--dir", other).out.includes("a@shop"));
  await l.pipe("hello\n");
  assert.match(l.asked.at(-1).body.messages[0].content, /a: new/);
});

test("a list at an address, and lists that are not taken", async (t) => {
  const l = await bench(t);
  let body = list([
    { name: "one", source: { source: "github", repo: "bob/one" } },
    { name: "rel", source: "./x" },
  ]);
  const s = createServer((q, r) => r.end(JSON.stringify(body))).listen(0, "127.0.0.1");
  await new Promise((r) => s.once("listening", r));
  t.after(() => s.close());
  repo(l.hub("bob/one"), { "commands/hey.md": "hey" });
  const url = `http://127.0.0.1:${s.address().port}/marketplace.json`;
  const run = async (...words) => {
    const { spawn } = await import("node:child_process");
    const c = spawn(BIN, ["pack", ...words], { cwd: l.src, env: l.env });
    let out = "";
    c.stdout.on("data", (x) => (out += x));
    c.stderr.on("data", (x) => (out += x));
    await new Promise((r) => c.on("close", r));
    return out;
  };
  assert.match(await run("market", "add", url), /with 2 plugins/);
  assert.match(await run("add", "one@shop"), /added one@shop 0\.0\.0/);
  assert.match(await run("add", "rel@shop"), /has no folder/);
  body = { ...body, name: "other" };
  assert.match(await run("market", "update"), /it is called other now/);
  assert.match(await run("find"), /one@shop/);
  body = { name: "../up", owner: { name: "x" }, plugins: [] };
  assert.match(await run("market", "add", url), /its name is not one of/);
  body = { name: "x", plugins: [] };
  assert.match(await run("market", "add", url), /needs `owner.name`/);
  assert.match(await run("market", "add", "http://example.com/x.json"), /only https/);
  assert.match(await run("market", "add", "ext::sh -c id"), /no https or ssh address/);
});

test("in a chat a plugin is chosen from a list, and is there at once", async (t) => {
  const l = await bench(t);
  const at = join(l.root, "own");
  files(at, {
    ".claude-plugin/marketplace.json": list([
      { name: "a", source: "./a", description: "one thing" },
      { name: "zeta", source: "./z", description: "another" },
    ]),
    "z/skills/zed/SKILL.md": skill("the last letter"),
  });
  l.pack("market", "add", at);
  const shown = await l.type([
    ["/help", "/pack\r"],
    ["zeta@shop", "zeta"],
    ["[0m zeta", "\r"],
    ["added zeta@shop", ""],
    ["/help", "hello\r"],
    ["tokens in", "/quit\r"],
  ]);
  assert.ok(existsSync(l.at("packs", "zeta")), shown.err + shown.out.slice(-1500));
  assert.ok(l.asked[0], shown.err + shown.out.slice(-1500));
  assert.match(l.asked[0].body.messages[0].content, /zed: the last letter/);
});

test("a plugin brings a language server and a debugger", async (t) => {
  const steps = [
    { calls: [["lsp", { action: "hover", path: "a.zz", symbol: "word" }]] },
    { calls: [["debug", { action: "start", program: "a.zz" }]] },
    { say: "ok" },
  ];
  const l = await bench(t, steps);
  writeFileSync(join(l.src, "a.zz"), "word\n");
  const at = join(l.root, "own");
  const speak = `import sys,json
def send(m):
    b=json.dumps(m); sys.stdout.write("Content-Length: %d\\r\\n\\r\\n%s"%(len(b),b)); sys.stdout.flush()
seen=[]
while True:
    n=0
    while True:
        h=sys.stdin.readline()
        if not h: sys.exit()
        if h.strip()=="" : break
        if h.lower().startswith("content-length:"): n=int(h[15:])
    m=json.loads(sys.stdin.read(n)); what=m.get("method") or m.get("command"); seen.append(what)
    p=m.get("params") or m.get("arguments") or {}
    if m.get("type")=="request":
        if what=="launch" and p.get("extra")!="yes":
            send({"type":"response","request_seq":m["seq"],"success":False,"message":"no extra"}); continue
        send({"type":"response","request_seq":m["seq"],"success":True,"body":{"supportsConfigurationDoneRequest":True} if what=="initialize" else {}})
        if what=="launch": send({"type":"event","event":"initialized"})
        if what=="configurationDone":
            send({"type":"event","event":"output","body":{"category":"stdout","output":"ran by "+sys.argv[1]}}); send({"type":"event","event":"terminated"})
    elif "id" in m:
        if what=="initialize": init=p.get("initializationOptions"); r={"capabilities":{}}
        elif what=="textDocument/hover": r={"contents":"%s %s %s"%(lang,json.dumps(init),sys.argv[1])}
        else: r=None
        send({"jsonrpc":"2.0","id":m["id"],"result":r})
    elif what=="textDocument/didOpen": lang=p["textDocument"]["languageId"]
`;
  const command = "python3";
  files(at, {
    ".claude-plugin/marketplace.json": list([
      {
        name: "zz",
        source: "./zz",
        lspServers: {
          zzls: {
            command,
            args: ["${CLAUDE_PLUGIN_ROOT}/speak.py", "asked"],
            extensionToLanguage: { ".zz": "zedzed" },
            initializationOptions: { deep: 1 },
          },
        },
        dapAdapters: "./dap.json",
      },
    ]),
    "zz/speak.py": speak,
    "zz/dap.json": {
      adapters: {
        zzdb: {
          command,
          args: ["${CLAUDE_PLUGIN_ROOT}/speak.py", "zzdb"],
          fileTypes: ["zz"],
          launchDefaults: { extra: "yes", program: "not this" },
        },
      },
    },
  });
  l.pack("market", "add", at);
  const r = l.pack("add", "zz@shop");
  assert.match(r.all, /language server zzls is: python3 \/\S+speak\.py asked/);
  assert.match(r.all, /debugger zzdb is: python3/);
  await l.pipe("go\n");
  assert.match(l.asked[1].body.messages.at(-1).content, /zedzed \{"deep": 1\} asked/);
  assert.match(l.asked[2].body.messages.at(-1).content, /ran by zzdb/);
});
