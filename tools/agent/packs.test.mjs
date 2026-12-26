// Packs from npm, Git and linked folders, from a registry on this machine.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const files = (at, all) => {
  for (const [name, text] of Object.entries(all)) {
    mkdirSync(join(at, name, ".."), { recursive: true });
    writeFileSync(join(at, name), typeof text === "string" ? text : JSON.stringify(text));
  }
  return at;
};
const git = (at, ...words) => execFileSync("git", words, { cwd: at, encoding: "utf8" }).trim();

// The registry runs apart: the tests wait on the agent without giving up the loop.
const SERVER = `
import { createServer } from "node:http";
import { readFileSync } from "node:fs";
createServer((q, r) => {
  try {
    r.end(readFileSync(process.argv[1] + "/" + encodeURIComponent(q.url.slice(1))));
  } catch {
    r.statusCode = 404;
    r.end("no");
  }
}).listen(0, "127.0.0.1", function () { console.log(this.address().port); });
`;

async function bench(t, steps = [{ say: "ok" }]) {
  const l = await lab(t, steps);
  const shelf = join(l.root, "shelf");
  mkdirSync(shelf, { recursive: true });
  const server = spawn(process.execPath, ["--input-type=module", "-e", SERVER, shelf], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  t.after(() => server.kill());
  const port = await new Promise((done) =>
    server.stdout.once("data", (d) => done(String(d).trim())),
  );
  l.env.AGENT_NPM_REGISTRY = `http://127.0.0.1:${port}`;
  const hub = join(l.root, "hub");
  l.hub = (name) => join(hub, `${name}.git`);
  Object.assign(l.env, {
    GIT_CONFIG_COUNT: "1",
    GIT_CONFIG_KEY_0: `url.${hub}/.insteadOf`,
    GIT_CONFIG_VALUE_0: "https://github.com/",
  });
  const listed = {};
  /** Puts a version of a package on the shelf, as a registry has it. */
  l.publish = (name, version, all, { latest = true, spoil = false, more = {} } = {}) => {
    const stage = join(l.root, "stage", encodeURIComponent(name), version);
    files(join(stage, "package"), {
      "package.json": { name, version, type: "module", ...more },
      ...all,
    });
    const file = `${encodeURIComponent(name)}-${version}.tgz`;
    execFileSync("tar", ["-czf", join(shelf, encodeURIComponent(file)), "-C", stage, "package"]);
    const sum = createHash("sha512")
      .update(spoil ? "other" : readFileSync(join(shelf, encodeURIComponent(file))))
      .digest("base64");
    const entry = (listed[name] ??= { name, "dist-tags": {}, versions: {} });
    entry.versions[version] = {
      name,
      version,
      ...more,
      dist: {
        tarball: `http://127.0.0.1:${port}/${encodeURIComponent(file)}`,
        integrity: `sha512-${sum}`,
      },
    };
    if (latest) entry["dist-tags"].latest = version;
    // The server encodes what is asked, so a scope's `%2f` is encoded twice.
    writeFileSync(join(shelf, encodeURIComponent(name.replace("/", "%2f"))), JSON.stringify(entry));
  };
  l.pack = (...words) => {
    const r = spawnSync(BIN, ["pack", ...words], {
      cwd: l.src,
      env: l.env,
      encoding: "utf8",
      timeout: 120_000,
    });
    return { code: r.status, out: r.stdout, all: r.stdout + r.stderr };
  };
  l.packs = (...p) => join(l.env.AGENT_CONFIG, "packs", ...p);
  return l;
}
const offered = (l, n = 0) => l.asked.at(n).body.tools.map((x) => x.function.name);
const answers = (l, n = -1) =>
  l.asked
    .at(n)
    .body.messages.filter((m) => m.role === "tool")
    .map((m) => m.content);
const system = (l, n = 0) => l.asked.at(n).body.messages[0].content;

const tool = (name, say) =>
  `export default (pi) => ({ name: "${name}", description: "says", parameters: pi.zod.object({ who: pi.zod.string() }),
  async execute(id, params) { return { content: [{ type: "text", text: ${say} }] }; } });`;

const shout = (version) => ({
  "package.json": {
    name: "omp-shout",
    version,
    type: "module",
    dependencies: { "tiny-bang": "^1.0.0" },
    omp: {
      extensions: ["./main.js"],
      commands: ["./greet.js"],
      features: {
        loud: { description: "shouts", default: false, tools: ["./extra/loud.js"] },
        soft: { description: "whispers", default: true, tools: ["./extra/soft.js"] },
      },
      settings: {
        word: { type: "string", default: "hi", env: "SHOUT_WORD", description: "what is said" },
        times: { type: "number", default: 1, max: 3 },
        token: { type: "string", secret: true },
      },
    },
  },
  "main.js": `import bang from "tiny-bang";
import { getPluginSettings } from "@oh-my-pi/pi-coding-agent";
export default function (pi) {
  pi.registerTool({ name: "shout", description: "shouts", parameters: pi.zod.object({}),
    async execute() {
      const s = await getPluginSettings("omp-shout");
      return { content: [{ type: "text", text: bang(process.env.SHOUT_WORD) + " v${version} " + s.times + " " + s.token }] };
    } });
}`,
  "greet.js": `export default () => ({ name: "greet", description: "greets", execute: async (args) => "say hello to " + args.join(" and ") });`,
  "extra/loud.js": tool("loud", `params.who.toUpperCase()`),
  "extra/soft.js": tool("soft", `params.who.toLowerCase()`),
  "tools/plain.js": tool("plain", `"plain " + params.who`),
  "hooks/pre/guard.js": `export default function (pi) {
  pi.on("tool_call", (e) => { if (e.input.who === "Eve") return { block: true, reason: "not Eve" }; });
}`,
  "rules/always.md": "---\nalwaysApply: true\n---\nAlways write Acme in full.",
  "rules/sql.md": "---\ndescription: how SQL is written\nglobs: '*.sql'\n---\nLower case.",
  "prompts/tidy.md": "tidy up $1",
});
const bang = (l) =>
  l.publish(
    "tiny-bang",
    "1.0.0",
    { "index.js": `export default (s) => s + "!";` },
    { more: { main: "index.js" } },
  );
const publishShout = (l, version, change = {}, how = {}) => {
  const { "package.json": about, ...rest } = shout(version);
  const { name, version: _, type, ...more } = about;
  l.publish(name, version, { ...rest, ...change }, { ...how, more });
};

test("a package of npm brings tools, hooks, commands, rules and settings", async (t) => {
  const l = await bench(t, [
    {
      calls: [
        ["shout", {}],
        ["plain", { who: "Ada" }],
        ["soft", { who: "Ada" }],
        ["plain", { who: "Eve" }],
      ],
    },
    { say: "done" },
    { say: "greeted" },
  ]);
  bang(l);
  publishShout(l, "1.0.0");
  assert.match(l.pack("add", "npm:omp-shout[nope]").all, /no feature nope; it has: loud, soft/);
  const r = l.pack("add", "npm:omp-shout");
  assert.equal(r.code, 0, r.all);
  assert.match(r.all, /added omp-shout 1\.0\.0/);
  assert.match(l.pack().out, /^omp-shout 1\.0\.0 {2}npm/);
  assert.match(l.pack("config", "omp-shout", "set", "times", "9").all, /times is at most 3/);
  assert.equal(l.pack("config", "omp-shout", "set", "times", "2").code, 0);
  assert.equal(l.pack("config", "omp-shout", "set", "token", "s3cret").code, 0);
  const kept = join(l.env.AGENT_CONFIG, "pack-settings.json");
  assert.equal(statSync(kept).mode & 0o777, 0o600);
  const shown = l.pack("config", "omp-shout").out;
  assert.match(
    shown,
    /word = hi \(default\) {2}what is said\ntimes = 2 .*\ntoken = \(secret, set\)/,
  );
  assert.ok(!shown.includes("s3cret"));
  assert.equal(l.pack("config", "omp-shout", "get", "times").out, "2\n");

  const said = await l.pipe("go\n/greet Ann Bo\n");
  assert.equal(said.code, 0, said.err);
  for (const name of ["shout", "plain", "soft"])
    assert.ok(offered(l).includes(name), said.out + said.err);
  assert.ok(!offered(l).includes("loud"));
  const [shouted, plain, soft, eve] = answers(l, 1);
  assert.equal(shouted, "hi! v1.0.0 2 s3cret", said.out);
  assert.equal(plain, "plain Ada");
  assert.equal(soft, "ada");
  assert.match(eve, /not Eve/);
  assert.match(system(l), /Always write Acme in full/);
  assert.match(system(l), /rules\/sql\.md \(\*\.sql\): how SQL is written/);
  assert.ok(!system(l).includes("Lower case"));
  assert.ok(
    JSON.stringify(l.asked.at(-1).body.messages).includes("say hello to Ann and Bo"),
    said.out + said.err,
  );
});

test("a project's plugin-overrides.json sets a pack's features and settings there", async (t) => {
  const l = await bench(t, [
    {
      calls: [
        ["shout", {}],
        ["loud", { who: "Ada" }],
      ],
    },
    { say: "done" },
  ]);
  bang(l);
  publishShout(l, "1.0.0");
  assert.equal(l.pack("add", "npm:omp-shout").code, 0);
  assert.equal(l.pack("config", "omp-shout", "set", "times", "2").code, 0);
  files(join(l.src, ".omp"), {
    "plugin-overrides.json": {
      features: { "omp-shout": ["loud"] },
      settings: { "omp-shout": { times: 3, word: "yo" } },
    },
  });

  // Where nobody can be asked, what a project turns on does not count.
  const unasked = await l.pipe("go\n");
  assert.equal(unasked.code, 0, unasked.err);
  assert.ok(!offered(l).includes("loud") && offered(l).includes("soft"), unasked.out);
  l.asked.length = 0;
  const said = await l.type([
    ["apply them", "1\r"],
    ["› ", "go\r"],
    ["done", "\x04"],
  ]);
  assert.equal(said.code, 0, said.err + said.out);
  assert.ok(offered(l).includes("loud"), said.out + said.err);
  assert.ok(!offered(l).includes("soft"));
  assert.deepEqual(answers(l, 1), ["yo! v1.0.0 3 undefined", "ADA"]);
});

test("features change, an upgrade that does not load is taken back, a good one stays", async (t) => {
  const l = await bench(t);
  bang(l);
  publishShout(l, "1.0.0");
  publishShout(l, "0.9.0", {}, { latest: false });
  assert.match(l.pack("add", "npm:omp-shout@^0.9.0[loud]").all, /added omp-shout 0\.9\.0/);
  assert.match(l.pack("features", "omp-shout").out, /^on {3}loud {2}shouts\noff {2}soft/);
  assert.match(
    l.pack("features", "omp-shout", "--enable", "soft", "--disable", "loud").all,
    /on: soft/,
  );
  assert.match(l.pack("add", "npm:omp-shout").all, /there is a pack omp-shout already/);
  publishShout(l, "2.0.0", {
    "main.js": "export default function () { throw new Error('no good'); }",
  });
  const bad = l.pack("upgrade", "omp-shout");
  assert.notEqual(bad.code, 0, bad.all);
  assert.match(bad.all, /did not load[\s\S]*no good/);
  assert.match(l.pack().out, /^omp-shout 0\.9\.0 /);
  publishShout(l, "2.0.1", {}, { spoil: true });
  assert.match(l.pack("upgrade", "omp-shout").all, /does not have the sum/);
  assert.match(l.pack().out, /^omp-shout 0\.9\.0 /);
  publishShout(l, "2.1.0");
  const good = l.pack("upgrade", "omp-shout");
  assert.equal(good.code, 0, good.all);
  assert.match(l.pack().out, /^omp-shout 2\.1\.0 /);
  assert.match(l.pack("features", "omp-shout").out, /^off {2}loud.*\non {3}soft/);
  assert.equal(l.pack("remove", "omp-shout").code, 0);
  assert.equal(l.pack().out, "");
});

test("a linked folder is used as it is, and doctor mends what it can", async (t) => {
  const l = await bench(t, [{ calls: [["near", { who: "Ada" }]] }, { say: "done" }]);
  const dir = files(join(l.root, "mine"), {
    "package.json": {
      name: "@me/near",
      version: "0.1.0",
      type: "module",
      omp: { features: { a: { default: true } } },
    },
    "tools/near.js": tool("near", `"near " + params.who`),
  });
  const r = l.pack("link", dir);
  assert.equal(r.code, 0, r.all);
  assert.match(l.pack().out, /^@me\/near 0\.1\.0 {2}link/);
  files(dir, { "tools/near.js": tool("near", `"nearer " + params.who`) });
  const said = await l.pipe("go\n");
  assert.equal(answers(l)[0], "nearer Ada", said.out + said.err);
  assert.match(l.pack("upgrade", "@me/near").all, /nothing to upgrade/);
  assert.match(l.pack("doctor").all, /all is well/);
  files(dir, {
    "package.json": { name: "@me/near", version: "0.1.0", omp: { tools: ["./gone.js"] } },
  });
  writeFileSync(join(l.env.AGENT_CONFIG, "pack-settings.json"), `{"left":{"a":1}}`);
  const sick = l.pack("doctor");
  assert.equal(sick.code, 1, sick.all);
  assert.match(sick.all, /tools names \.\/gone\.js/);
  assert.match(sick.all, /settings are kept for a pack that is not there\n/);
  const mended = l.pack("doctor", "--fix");
  assert.match(mended.all, /not there \(fixed\)/);
  assert.equal(l.pack("remove", "@me/near").code, 0);
  assert.ok(existsSync(join(dir, "tools/near.js")), "the linked folder stays");
  assert.equal(l.pack().out, "");
});

test("a package comes from Git without its password, and upgrades with the branch", async (t) => {
  const l = await bench(t);
  const at = files(l.hub("ann/gadget"), {
    "package.json": { name: "gadget", version: "1.0.0", type: "module" },
    "tools/gadget.js": tool("gadget", `"one"`),
  });
  git(at, "init", "-q", "-b", "main");
  git(at, "add", ".");
  git(at, "commit", "-qm", "one");
  const r = l.pack("add", "git+https://ann:hunter2@github.com/ann/gadget.git#main");
  assert.equal(r.code, 0, r.all);
  const state = readFileSync(l.packs(".state-gadget.json"), "utf8");
  assert.ok(!state.includes("hunter2"), state);
  assert.match(state, /https:\/\/github\.com\/ann\/gadget\.git#main/);
  const before = JSON.parse(state).commit;
  files(at, { "tools/gadget.js": tool("gadget", `"two"`) });
  git(at, "commit", "-qam", "two");
  const up = l.pack("upgrade", "gadget");
  assert.equal(up.code, 0, up.all);
  assert.notEqual(JSON.parse(readFileSync(l.packs(".state-gadget.json"), "utf8")).commit, before);
  assert.match(readFileSync(l.packs("gadget", "tools", "gadget.js"), "utf8"), /two/);
  rmSync(l.packs("gadget"), { recursive: true });
  rmSync(l.packs(".state-gadget.json"));
  assert.equal(l.pack("add", "github:ann/gadget").code, 0);
  assert.match(l.pack("add", "git+http://github.com/ann/gadget").all, /only https and ssh/);
});

const SPEAK = `import sys,json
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

test("language servers and debuggers are set in YAML too, the nearer place winning", async (t) => {
  const l = await bench(t, [
    { calls: [["lsp", { action: "hover", path: "a.zz", symbol: "word" }]] },
    { calls: [["debug", { action: "start", program: "a.zz" }]] },
    { say: "ok" },
    { calls: [["lsp", { action: "hover", path: "a.zz", symbol: "word" }]] },
    { say: "ok" },
  ]);
  files(l.src, { "a.zz": "word\n", "speak.py": SPEAK });
  const dir = files(join(l.root, "mine"), {
    "package.json": { name: "zz", version: "1.0.0", omp: {} },
    "lsp.yaml": [
      "# the pack's own",
      "servers:",
      "  zzls:",
      "    command: python3   # found on the PATH",
      "    args: [speak.py, pack]",
      "    fileTypes: ['.zz']",
      "    initOptions:",
      "      deep: 1",
      "      words:",
      '      - "a: b"',
      "      - {n: 2, on: true}",
    ].join("\n"),
    "dap.yml": [
      "adapters:",
      "  zzdb:",
      "    command: python3",
      "    args:",
      "      - speak.py",
      "      - packdb",
      "    fileTypes: [zz]",
    ].join("\n"),
  });
  assert.equal(l.pack("link", dir).code, 0);
  files(l.env.AGENT_CONFIG, { "lsp.json": { zzls: { args: ["speak.py", "ours"] } } });
  files(l.src, {
    ".omp/lsp.yml": "zzls:\n  args: [speak.py, dotdir]\n",
    "lsp.yaml": "servers:\n  zzls:\n    args: [speak.py, root]\n",
    "dap.yaml": "zzdb:\n  launchDefaults:\n    extra: 'yes'\n",
  });
  const r = await l.pipe("go\n");
  const [hover, run] = [l.asked[1], l.asked[2]].map((a) => a?.body.messages.at(-1).content);
  assert.match(
    hover,
    /zz \{"deep": 1, "words": \["a: b", \{"n": 2, "on": true\}\]\} root/,
    r.out + r.err,
  );
  assert.match(run, /ran by packdb/, r.out);
  files(l.src, { "lsp.yaml": "zzls: &x\n  args: [1]\n" });
  await l.pipe("again\n");
  assert.match(
    l.asked[4].body.messages.at(-1).content,
    /lsp\.yaml: line 1: `&` starts something that is not read/,
  );
});

test("tools and hooks in our folder are there, a project's only when trusted", async (t) => {
  const l = await bench(t, [{ calls: [["ours", { who: "Ada" }]] }, { say: "done" }]);
  files(l.env.AGENT_CONFIG, { "tools/ours.mjs": "", "tools/ours.js": `module.exports = 0;` });
  files(l.env.AGENT_CONFIG, {
    "tools/ours.js": tool("ours", `"ours " + params.who`),
    "package.json": { type: "module" },
  });
  rmSync(join(l.env.AGENT_CONFIG, "tools/ours.mjs"));
  files(l.src, {
    ".omp/tools/theirs.js": tool("theirs", `"x"`),
    "package.json": { type: "module" },
  });
  const said = await l.pipe("go\n");
  assert.equal(answers(l)[0], "ours Ada", said.out + said.err);
  assert.ok(!offered(l).includes("theirs"), "nobody said yes to the project's");
});
