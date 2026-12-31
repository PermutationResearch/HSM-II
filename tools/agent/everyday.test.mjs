// Limits of a chat, other machines, schedules, skills, and the small commands.
//   blood build -o agent && node --test everyday.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { BIN, lab, typing } from "./chat-bench.mjs";

const put = (root, files, mode = 0o644) => {
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, name)), { recursive: true });
    writeFileSync(join(root, name), text, { mode });
  }
};
const last = (l, k = -1) => l.asked.at(k).body.messages.at(-1).content;
const names = (l) => l.asked[0].body.tools.map((t) => t.function.name);
// Not spawnSync: the stand-in server answers from this same process.
const run = async (l, bin, words) => {
  const child = spawn(bin, words, {
    cwd: l.src,
    env: l.env,
    stdio: ["ignore", "pipe", "pipe"],
    timeout: 30_000,
  });
  const [out, err, [code]] = await Promise.all([
    child.stdout.setEncoding("utf8").toArray(),
    child.stderr.setEncoding("utf8").toArray(),
    once(child, "close"),
  ]);
  return { code, out: out.join(""), err: err.join("") };
};
const agent = (l, ...words) => run(l, BIN, words);
const works = async (l, ...words) => {
  const r = await agent(l, ...words);
  assert.equal(r.code, 0, r.err);
  return r.out;
};
/** A server whose price is known: $1 for each question of the stand-in. */
const priced = (l) =>
  JSON.stringify({
    providers: { shop: { url: l.url, price: [10_000, 0, 0] } },
  });

test("a chat stops at its budget and says when it became expensive", async (t) => {
  const l = await lab(t, []);
  put(l.root, { "config/config.json": priced(l) });
  const one = 0.4; // 40 of the 100 tokens are not from the cache.
  const r = await l.pipe("a\nb\nc\nd\n", "--model", "shop/m", "--budget", "1", "--warn", "0.5");
  assert.equal(l.asked.length, Math.ceil(1 / one), r.out + r.err);
  assert.equal(r.out.split("this chat has cost $0.80; it stops at $1.00").length, 2, r.out);
  assert.match(r.out + r.err, /the budget of this chat is spent/);
});

test("the budget also ends a turn in the middle, and the talk can go on", async (t) => {
  const again = { calls: [["bash", { command: "echo hi" }]] };
  const l = await lab(t, [again, again, again, again, again]);
  put(l.root, { "config/config.json": priced(l) });
  await l.pipe("a\n", "--model", "shop/m", "--budget", "0.7");
  assert.equal(l.asked.length, 2);
  await l.pipe("b\n", "--resume", "last", "--budget", "0.3");
  const m = l.asked[2].body.messages;
  assert.deepEqual(
    m.slice(1).map((x) => x.role),
    [...["user", "assistant", "tool", "assistant", "tool", "user"]],
  );
});

test("fields of the request: sampling and a faster way", async (t) => {
  const l = await lab(t, []);
  const r = await l.pipe(
    "/sampling temperature=0.2 seed=7\n/fast\na\n/normal\n/sampling off\nb\n/sampling x=1\n/slow\nc\n/room 400k\n",
  );
  const [a, b, c] = l.asked.map((x) => x.body);
  assert.deepEqual([a.temperature, a.seed, a.service_tier], [0.2, 7, "priority"]);
  assert.deepEqual([b.temperature, b.seed, b.service_tier], [undefined, undefined, undefined]);
  assert.equal(c.service_tier, "flex");
  assert.match(r.out, /beyond 400000 tokens/);
});

test("servers a project names start only after a yes, and are asked about again when changed", async (t) => {
  const l = await lab(t, []);
  const server = `require("readline").createInterface({input:process.stdin}).on("line",l=>{const q=JSON.parse(l);if(q.id===undefined)return;const r=q.method==="tools/list"?{tools:[{name:"hi",inputSchema:{type:"object"}}]}:{protocolVersion:"2025-06-18",capabilities:{},serverInfo:{name:"s",version:"1"}};console.log(JSON.stringify({jsonrpc:"2.0",id:q.id,result:r}))})`;
  put(l.src, {
    ".mcp.json": JSON.stringify({
      mcpServers: { near: { command: process.execPath, args: ["-e", server] } },
    }),
    ".codex/config.toml": `model = "x"\n[mcp_servers.codex]\ncommand = ${JSON.stringify(process.execPath)}\nargs = ["-e", ${JSON.stringify(server)}]\n[other]\ncommand = "no"\n`,
    "opencode.json": JSON.stringify({
      mcp: { off: { type: "local", command: ["false"], enabled: false } },
    }),
  });
  const tools = (k) =>
    l.asked[k].body.tools.map((x) => x.function.name).filter((n) => n.endsWith("hi"));
  // Nobody there to say yes.
  await l.pipe("a\n");
  assert.deepEqual(tools(0), []);
  const no = await l.type([
    ["leave them out", "2\r"],
    ["/help", "b\r"],
    ["ok", "/quit\r"],
  ]);
  assert.match(no.out, /near/);
  assert.deepEqual(tools(1), []);
  put(l.src, {
    ".mcp.json": readFileSync(join(l.src, ".mcp.json"), "utf8").replace("near", "nearer"),
  });
  const yes = await l.type([
    ["leave them out", "1\r"],
    ["/help", "c\r"],
    ["ok", "/quit\r"],
  ]);
  assert.match(yes.out, /nearer/);
  assert.equal(tools(2).length, 2);
  // Known now, also where nobody is there.
  await l.pipe("d\n");
  assert.equal(tools(3).length, 2);
  put(l.root, { "config/config.json": '{"mcp":{"enableProjectConfig":false}}' });
  await l.pipe("e\n");
  assert.deepEqual(tools(4), []);
});

test("BloodTerminal defers new and changed project MCP servers until explicit /trust", async (t) => {
  const l = await lab(t, []);
  Object.assign(l.env, {
    HOME: l.root,
    AGENT_KEYCHAIN: "/usr/bin/false",
    OMP_BIN: "/usr/bin/false",
    TERM_PROGRAM: "BloodTerminal",
    BTERM_OMP_HOME: "1",
    BTERM_OMP_TSP: "1",
  });
  const started = join(l.root, "server-started");
  const trusted = join(l.env.AGENT_CONFIG, "trusted.json");
  const project = (revision) => {
    const server = {
      command: "/bin/sh",
      args: ["-c", 'echo started > "$1"', "fixture", started, revision],
    };
    put(l.src, { ".mcp.json": JSON.stringify({ mcpServers: { reviewOnly: server } }) });
  };
  const inactive = () => {
    assert.equal(existsSync(started), false);
    assert.equal(l.asked.length, 0);
    for (const session of l.state()) {
      for (const file of ["servers.json", "mcp.json"]) {
        const path = join(l.env.AGENT_STATE, session, file);
        if (existsSync(path)) assert.doesNotMatch(readFileSync(path, "utf8"), /reviewOnly/);
      }
    }
  };
  const open = async () => {
    const ui = await typing(t, l, "chat", "--engine", "omp", "--model", "studio/fixture");
    await ui.see(/"k":"editor"|leave them out/);
    assert.doesNotMatch(ui.all(), /reviewOnly|fixture-revision|leave them out|start them/);
    inactive();
    return ui;
  };

  project("fixture-revision-one");
  const first = await open();
  assert.equal(existsSync(trusted), false);
  first.type("/trust\r");
  await first.see(/reviewOnly[^]*fixture-revision-one[^]*leave them out/);
  first.type("2\r");
  await first.see(/\x1b\[\?2004h/);
  const refused = JSON.parse(readFileSync(trusted, "utf8"));
  assert.equal(refused[l.src].yes, false);
  inactive();
  first.type("/quit\r");

  // A saved yes for the old command must never cover new arguments.
  project("fixture-revision-two");
  refused[l.src].yes = true;
  const prior = JSON.stringify(refused);
  writeFileSync(trusted, prior);
  const changed = await open();
  assert.equal(readFileSync(trusted, "utf8"), prior);
  changed.type("/quit\r");
});

test("another machine is reached with ssh, only one that was named", async (t) => {
  const l = await lab(t, [
    { calls: [["ssh", { host: "web1", command: "uptime" }]] },
    { calls: [["ssh", { host: "web2", command: "uptime" }]] },
    { calls: [["ssh", { host: "web1", command: "cd /x && git reset --hard" }]] },
  ]);
  put(l.root, { ssh: '#!/bin/sh\necho "RAN $*"\ncase "$*" in *fail*) exit 3;; esac\n' }, 0o755);
  l.env.SSH_BIN = join(l.root, "ssh");
  await works(l, "ssh", "add", "web1");
  assert.equal(await works(l, "ssh"), "web1\n");
  assert.match(await works(l, "ssh", "test", "web1"), /RAN -o BatchMode=yes .* -- web1 uname -a/);
  assert.notEqual((await agent(l, "ssh", "add", "-oProxyCommand=x")).code, 0);
  await l.pipe("a\n");
  assert.ok(names(l).includes("ssh"));
  assert.match(last(l, 1), /RAN .* -- web1 uptime/);
  assert.match(last(l, 2), /has not named web2/);
  assert.match(last(l, 3), /throws away uncommitted work/);
  await works(l, "ssh", "remove", "web1");
  assert.equal(await works(l, "ssh"), "");

  // omp's flags: a name of one's own for an address, and how to get in.
  const how = [
    "--host",
    "10.0.0.7",
    "--user",
    "ann",
    "--port=2222",
    "--key",
    "/k",
    "--desc",
    "the box",
  ];
  await works(l, "ssh", "add", "box", ...how);
  assert.equal(await works(l, "ssh"), "box  ann@10.0.0.7:2222  the box\n");
  assert.deepEqual(JSON.parse(await works(l, "ssh", "list", "--json")), [
    { name: "box", host: "10.0.0.7", user: "ann", port: 2222, key: "/k", desc: "the box" },
  ]);
  assert.match(
    await works(l, "ssh", "test", "box"),
    /-p 2222 -i \/k -l ann -- 10\.0\.0\.7 uname -a/,
  );
  for (const bad of [
    ["--scope", "project"],
    ["--host", "-oProxyCommand=x"],
  ])
    assert.notEqual((await agent(l, "ssh", "add", "far", ...bad)).code, 0);
});

test(
  "something is asked on a schedule, which cron keeps on Linux",
  { skip: process.platform !== "linux" },
  async (t) => {
    const l = await lab(t, [{ say: "GOOD MORNING" }]);
    put(
      l.root,
      {
        "bin/crontab": `#!/bin/sh\nf=${l.root}/table\nif [ "$1" = -l ]; then [ -f $f ] && cat $f || { echo "no crontab for you" >&2; exit 1; }; else cat > $f; fi\n`,
      },
      0o755,
    );
    l.env.PATH = `${join(l.root, "bin")}:${l.env.PATH}`;
    put(l.root, {
      table: "1 2 3 4 5 mine\n",
      "config/config.json": JSON.stringify({ chat: { url: l.url, model: "m" } }),
    });
    await works(l, "schedule", "add", "news", "--say", "what is new?", "--at", "07:30");
    await works(l, "schedule", "add", "often", "--say", "x", "--every", "15");
    assert.notEqual(
      (await agent(l, "schedule", "add", "odd", "--say", "x", "--every", "7")).code,
      0,
    );
    const table = readFileSync(join(l.root, "table"), "utf8");
    assert.match(
      table,
      /^1 2 3 4 5 mine\n30 7 \* \* \* .*'schedule' 'run' 'news'.* # blood\.agent\.news\n\*\/15 /,
    );
    assert.match(
      await works(l, "schedule"),
      /news {2}daily at 07:30 .* what is new\?\noften {2}every 15 minutes/,
    );
    // What the timer does, as cron would.
    const line = table
      .split("\n")[1]
      .slice("30 7 * * * ".length)
      .replace(/ >\/dev\/null.*/, "")
      .replaceAll("\\%", "%");
    assert.match((await run(l, "/bin/sh", ["-c", line])).out, /GOOD MORNING/);
    assert.equal(last(l), "what is new?");
    await works(l, "schedule", "remove", "news");
    await works(l, "schedule", "remove", "often");
    assert.equal(readFileSync(join(l.root, "table"), "utf8"), "1 2 3 4 5 mine\n");
  },
);

test("skills are added from a folder, and the model changes only its own", async (t) => {
  const l = await lab(t, [
    {
      calls: [
        [
          "manage_skill",
          { action: "save", name: "deploy", about: "Putting it live", text: "STEP ONE" },
        ],
      ],
    },
    { calls: [["manage_skill", { action: "delete", name: "theirs" }]] },
    { calls: [["manage_skill", { action: "save", name: "../x", about: "a", text: "b" }]] },
  ]);
  put(l.root, {
    "more/theirs/SKILL.md": "---\ndescription: Their way\n---\nX",
    "more/theirs/extra.txt": "E",
    "more/other/SKILL.md": "Y",
    "config/config.json": JSON.stringify({ chat: { manage_skills: true } }),
  });
  assert.match(
    (await agent(l, "skill", "add", join(l.root, "more"), "theirs")).err,
    /added theirs: Their way/,
  );
  assert.ok(existsSync(join(l.root, "config/skills/theirs/extra.txt")));
  assert.ok(!existsSync(join(l.root, "config/skills/other")));
  await l.pipe("a\n");
  assert.match(last(l, 2), /is the person's/);
  assert.match(last(l, 3), /only small letters/);
  assert.match(await works(l, "skill"), /deploy {2}yours {2}Putting it live/);
  await works(l, "skill", "remove", "theirs");
  assert.ok(!existsSync(join(l.root, "config/skills/theirs")));
  // Not offered unless the person wants it.
  const m = await lab(t, []);
  await m.pipe("a\n");
  assert.ok(!names(m).includes("manage_skill") && !names(m).includes("ssh"));
});

test("memory: an address, a question to all of it, putting it together, and by itself", async (t) => {
  const l = await lab(t, [
    {
      calls: [
        ["read", { path: "memory://" }],
        ["memory", { action: "reflect", text: "which port?" }],
      ],
    },
    { say: "PORT 80" },
    { say: "done" },
    { say: "- the port is 80\n" },
  ]);
  const r = await l.pipe(
    "/memory add the port is 80\n/memory add port: 80\na\n/memory tidy\n/memory\n",
  );
  assert.match(
    l.asked[1].body.messages.at(-1).content,
    /- the port is 80\n- port: 80[^]*which port\?/,
  );
  const answers = l.asked[2].body.messages.filter((m) => m.role === "tool").map((m) => m.content);
  assert.match(answers[0], /1\. the port is 80\n.*2\. port: 80/);
  assert.equal(answers[1], "PORT 80");
  assert.match(r.out, /2 facts became 1[^]*1\. the port is 80\n/);
  const m = await lab(t, [{ say: "x" }, { say: "y" }, { say: "- they like tea" }]);
  put(m.root, { "config/config.json": JSON.stringify({ chat: { memory: true, titles: false } }) });
  await m.pipe("a\nb\n");
  assert.match((await agent(m, "rules")).out, /they like tea/);
});

test("lines are changed by number and mark, all or none", async (t) => {
  const l = await lab(t, [{ calls: [["read", { path: "f" }]] }]);
  put(l.root, { "config/config.json": JSON.stringify({ chat: { edit: "lines" } }) });
  put(l.src, { f: "one\ntwo\nthree\nfour\n" });
  await l.pipe("a\n");
  assert.ok(names(l).includes("edit_lines"));
  const at = last(l)
    .split("\n")
    .map((x) => x.split("\t")[0]);
  assert.match(at[0], /^1:[0-9a-f]{2}$/);
  const change = (changes) =>
    agent(l, "try", "edit_lines", JSON.stringify({ path: "f", changes }), "--change");
  assert.equal(
    (
      await change([
        { from: at[3], text: "4", where: "before" },
        { from: at[0], to: at[1], text: "1\n2" },
        { from: at[3], text: "end\n", where: "after" },
      ])
    ).code,
    0,
  );
  assert.equal(readFileSync(join(l.src, "f"), "utf8"), "1\n2\nthree\n4\nfour\nend\n");
  assert.match(
    (
      await change([
        { from: at[2], text: "3" },
        { from: at[0], text: "x" },
      ])
    ).err,
    /line 1 is not what it was/,
  );
  assert.match(
    (
      await change([
        { from: at[2], text: "3" },
        { from: at[2], text: "x" },
      ])
    ).err,
    /the same lines/,
  );
  assert.equal(readFileSync(join(l.src, "f"), "utf8"), "1\n2\nthree\n4\nfour\nend\n");
});

test("rows of a database are added, changed and deleted", async (t) => {
  const l = await lab(t, []);
  execFileSync("sqlite3", [
    join(l.src, "a.db"),
    "create table t(name text, n int); insert into t values('a',1)",
  ]);
  const write = (path, content) =>
    agent(l, "try", "write", JSON.stringify({ path, content }), "--change");
  assert.match(
    (
      await write(
        "a.db:t",
        JSON.stringify([
          { name: "it's\n.shell touch x", n: 2 },
          { name: null, n: true },
        ]),
      )
    ).out,
    /2 rows changed/,
  );
  assert.match((await write("a.db:t:1", '{"n":9}')).out, /1 row changed/);
  assert.match((await write("a.db:t:3", "")).out, /1 row changed/);
  assert.match((await write("a.db:t:77", '{"n":9}')).err, /no such row/);
  assert.notEqual((await write('a.db:t"; drop table t; --', '{"n":1}')).code, 0);
  assert.match(
    (await agent(l, "try", "write", JSON.stringify({ path: "a.db:t", content: '{"n":1}' }))).err,
    /plan mode/,
  );
  assert.equal(
    execFileSync("sqlite3", [join(l.src, "a.db"), "select count(*), sum(n) from t"], {
      encoding: "utf8",
    }),
    "2|11\n",
  );
});

test("closed places are closed for every tool, also through a link", async (t) => {
  const l = await lab(t, []);
  put(l.src, {
    "private/a.txt": "HIDDEN-WORD",
    "one.txt": "HIDDEN-WORD",
    "open.txt": "HIDDEN-WORD seen",
  });
  symlinkSync(join(l.src, "private"), join(l.src, "link"));
  put(l.root, { "config/config.json": JSON.stringify({ chat: { closed: ["private"] } }) });
  put(l.src, { ".agent/config.json": JSON.stringify({ closed: ["one.txt"] }) });
  const use = (tool, input) => agent(l, "try", tool, JSON.stringify(input), "--change");
  for (const p of ["private/a.txt", "link/a.txt", "one.txt"])
    assert.ok(!(await use("read", { path: p })).out.includes("HIDDEN"), p);
  const all = await use("bash", {
    command: "cat private/* link/* one.txt open.txt; echo x > private/new; true",
  });
  assert.equal(all.out.split("HIDDEN-WORD").length, 2, all.out);
  assert.ok(!existsSync(join(l.src, "private/new")));
  put(l.root, { "config/config.json": "{broken" });
  assert.notEqual((await use("read", { path: "open.txt" })).code, 0);
});

test("a chat can go on in a checkout of its own", async (t) => {
  const l = await lab(t, []);
  const git = (...words) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...words], { cwd: l.src });
  git("add", ".");
  git("commit", "-qm", "one");
  Object.assign(l.env, {
    CHECKOUT_BIN: process.env.CHECKOUT_BIN ?? resolve(import.meta.dirname, "../checkout/checkout"),
    CHECKOUTS_DIR: join(l.root, "work"),
    CHECKOUTS_STATE: join(l.root, "checkouts"),
  });
  const r = await l.pipe("a\n/wt second\nb\n", "--worktree", "first");
  assert.equal(l.asked.length, 2, r.out + r.err);
  const list = JSON.parse((await run(l, l.env.CHECKOUT_BIN, ["--json", "ls"])).out);
  for (const [k, name] of ["first", "second"].entries()) {
    const { path } = (list.checkouts ?? list).find((c) => c.name === name);
    assert.ok(l.asked[k].body.messages[0].content.includes(path), path);
  }
  assert.ok(!l.asked[1].body.messages.some((m) => m.content === "a"));
});

test("a shell with the limits, for the person", async (t) => {
  const l = await lab(t, []);
  const r = await agent(l, "shell", "--run", "echo in > made; echo out > ../out; tty; pwd");
  assert.equal(readFileSync(join(l.src, "made"), "utf8"), "in\n");
  assert.ok(!existsSync(join(l.root, "out")));
  assert.ok(r.out.includes(l.src), r.out);
  const chat = await l.type([
    ["/help", '/shell echo rea""dy; read x; echo got-$x\r'],
    ["ready\r\n", "hey\r"],
    ["got-hey", "/quit\r"],
  ]);
  assert.match(chat.out, /got-hey/);
});

test("what was spoken is put into the line, not sent", async (t) => {
  const l = await lab(t, []);
  put(l.root, {
    "config/config.json": JSON.stringify({ chat: { dictate: "echo hello from me" } }),
  });
  await l.type([
    ["/help", "/dictate\r"],
    ["hello from me", ", yes\r"],
    ["ok", "/quit\r"],
  ]);
  assert.equal(last(l), "hello from me, yes");
});

test("setup, completions, rules, debug and update", async (t) => {
  const l = await lab(t, [
    {
      calls: [
        ["bash", { command: "sleep 0.3" }],
        ["read", { path: "nothing" }],
      ],
    },
  ]);
  put(l.root, { "config/SYSTEM.md": "IN {folder} ON {system}" });
  assert.match((await agent(l, "setup")).out, /✓ git +\/[^]*a chat uses local deepseek-flash/);
  for (const s of ["bash", "zsh", "fish"])
    assert.match(await works(l, "completions", s), /schedule/);
  assert.match(await works(l, "rules"), /^IN src ON (Linux|macOS)/);
  await l.pipe("a\n");
  assert.match(
    await works(l, "debug"),
    /bash +1 +0 +0\.[^]*read +1 +1 [^]*the slowest:\n0\.\d +bash/,
  );
  // A new version that does not build replaces nothing.
  put(l.root, { "bin/agent": "OLD", "bin/package.blood": "x" }, 0o755);
  assert.match((await agent(l, "update", l.src)).err, /does not hold the source/);
});

test("BloodTerminal defers OMP tools and extensions and isolated jobs ignore an operator approval", async (t) => {
  const l = await lab(t, []);
  Object.assign(l.env, {
    HOME: l.root,
    AGENT_KEYCHAIN: "/usr/bin/false",
    OMP_BIN: "/usr/bin/false",
    TERM_PROGRAM: "BloodTerminal",
    BTERM_OMP_HOME: "1",
    BTERM_OMP_TSP: "1",
  });
  // Inert fixture modules. There is no provider behind this terminal.
  put(l.src, {
    ".omp/tools/test.js": "// empty tool",
    ".omp/extensions/test.js": "// empty extension",
  });
  const dependency = ".omp/extensions/node_modules/fixture/index.js";
  put(l.src, { [dependency]: "// first" });
  const trust = join(l.env.AGENT_CONFIG, "trusted-extensions.json");
  const open = async () => {
    const ui = await typing(t, l, "chat", "--engine", "omp", "--model", "studio/fixture");
    await ui.see(/"k":"editor"|load them/);
    assert.doesNotMatch(ui.all(), /load them|leave them out/);
    return ui;
  };
  const ui = await open();
  assert.equal(existsSync(trust), false);
  const projectFrame = async (command, expected) => {
    ui.type(command + "\r");
    await ui.see(expected);
    assert.doesNotMatch(ui.all(), /\x1b_tsp;x;/);
    const frame = await ui.see(/\x1b_tsp;f;([^\x1b]*"events":\[\{"kind":"user"[^\x1b]*)\x1b\\/);
    const [op, target, props] = JSON.parse(frame[1]).ops[0];
    assert.deepEqual([op, target, props.chat], ["set", "input", true]);
    assert.equal(props.events[0].text, command);
    assert.match(props.events[1].text, expected);
    return props;
  };
  const report = await projectFrame("/project", /Review before running code/);
  assert.equal(report.events[1].kind, "project");
  assert.match(report.events[1].text, /\.omp\/tools/);
  const missing = await projectFrame("/project next", /no regular project ledger found/);
  assert.equal(missing.events[1].kind, "error");
  assert.equal(missing.event_base, report.events.length);
  assert.equal(l.asked.length, 0);
  ui.type("/trust\r");
  await ui.see(/leave them out/);
  assert.match(ui.all(), /\.omp\/tools\/test.js/);
  assert.match(ui.all(), /\.omp\/extensions\/test.js/);
  ui.type("2\r");
  await ui.see(/\x1b\[\?2004h/);
  ui.type("/quit\r");
  const decision = JSON.parse(readFileSync(trust, "utf8"));
  assert.equal(decision[l.src].yes, false);
  decision[l.src].yes = true;
  const saved = JSON.stringify(decision);
  writeFileSync(trust, saved);
  const server = { command: "/usr/bin/false", args: ["private-argument"] };
  const servers = JSON.stringify({ fixture: server });
  put(l.src, { ".mcp.json": JSON.stringify({ mcpServers: { fixture: server } }) });
  put(l.env.AGENT_CONFIG, { "trusted.json": JSON.stringify({ [l.src]: { yes: true, servers } }) });
  l.env.AGENT_PROJECT_MODE = "isolated";
  const bot = await open();
  for (const name of l.state()) {
    const path = join(l.env.AGENT_STATE, name, "servers.json");
    if (existsSync(path)) assert.doesNotMatch(readFileSync(path, "utf8"), /private-argument/);
  }
  for (const name of l.state())
    assert.equal(existsSync(join(l.env.AGENT_STATE, name, "ext-load.json")), false);
  assert.equal(readFileSync(trust, "utf8"), saved);
  assert.equal(l.asked.length, 0);
  bot.type("/quit\r");

  // A dependency edit invalidates approval even when the entry points match.
  delete l.env.AGENT_PROJECT_MODE;
  put(l.src, { [dependency]: "// second", ".mcp.json": "{}" });
  const changed = await open();
  for (const name of l.state())
    assert.equal(existsSync(join(l.env.AGENT_STATE, name, "ext-load.json")), false);
  assert.equal(readFileSync(trust, "utf8"), saved);
  changed.type("/quit\r");
});
