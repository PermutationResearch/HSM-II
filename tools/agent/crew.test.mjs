// Helpers of a chat: they work in copies, are merged, steered and stopped.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { once } from "node:events";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { BIN, lab, PTY } from "./chat-bench.mjs";

/**
 * A chat whose main model and helpers are played by `answer(who, body)`, where
 * `who` is `main` or the first thing a helper was told. It gives text, or a
 * list of tool calls.
 */
async function crew(t, answer, config = {}) {
  const l = await lab(t, []);
  const asked = [];
  const server = createServer(async (req, res) => {
    const body = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
    const { stream, messages } = body;
    // Only the chat itself is offered helpers.
    const leads = body.tools?.some((x) => x.function.name === "crew");
    const who = leads ? "main" : messages[1].content;
    asked.push({ who, body });
    const said = await answer(who, body);
    const calls = Array.isArray(said)
      ? said.map(([name, args], index) => ({
          index,
          id: `c${asked.length}-${index}`,
          type: "function",
          function: { name, arguments: JSON.stringify(args) },
        }))
      : undefined;
    const message = { role: "assistant", content: calls ? "" : said, tool_calls: calls };
    if (!stream) return res.end(JSON.stringify({ choices: [{ message }] }));
    res.end(
      `data: ${JSON.stringify({ choices: [{ index: 0, delta: message }] })}\n\ndata: [DONE]\n\n`,
    );
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const git = (...a) => execFileSync("git", a, { cwd: l.src, encoding: "utf8" });
  git("add", "greet.txt");
  git("-c", "user.name=P", "-c", "user.email=p@example.com", "commit", "-qm", "one");
  Object.assign(l.env, {
    CHECKOUT_BIN: process.env.CHECKOUT_BIN ?? resolve(import.meta.dirname, "../checkout/checkout"),
    CHECKOUTS_DIR: join(l.root, "work"),
    CHECKOUTS_STATE: join(l.root, "checkouts"),
  });
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify(config));
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const chat = async (input, ...more) => {
    const words = ["chat", l.src, "--model", "m", "--url", url, "--helpers", "3", ...more];
    const child = spawn(BIN, words, { env: l.env });
    let out = "";
    for (const s of [child.stdout, child.stderr])
      s.setEncoding("utf8").on("data", (x) => (out += x));
    child.stdin.end(input);
    const [code] = await once(child, "close");
    return { code, out };
  };
  // The same chat in a terminal: steps of [wait for this, then type that, delay].
  const screen = async (steps, helpers = "3") => {
    const words = ["chat", l.src, "--model", "m", "--url", url, "--helpers", helpers];
    const args = ["-c", PTY, JSON.stringify(steps), BIN, ...words];
    const child = spawn("python3", args, { env: { ...l.env, TERM: "xterm-256color" } });
    let out = "";
    for (const s of [child.stdout, child.stderr])
      s.setEncoding("utf8").on("data", (x) => (out += x));
    const [code] = await once(child, "close");
    return { code, out };
  };
  const file = (name) => join(l.src, name);
  return {
    ...l,
    chat,
    url0: url,
    screen,
    asked,
    file,
    copies: () => readdirSync(join(l.root, "work")).filter((n) => !n.startsWith(".")),
  };
}

const rounds = (body) => body.messages.filter((m) => m.role === "assistant").length;
const last = (body) => body.messages.at(-1).content;
const heard = (l) =>
  l.asked.flatMap(({ who, body }) =>
    who === "main" && body.messages.at(-1).role === "tool" ? [last(body)] : [],
  );

test("two builders change the project at once, each in a copy, and both are merged", async (t) => {
  const l = await crew(t, (who, body) => {
    const n = rounds(body);
    if (who === "main") {
      if (n) return "Both done.";
      const tasks = ["one", "two"].map((x) => ({ what: `make ${x}.txt`, kind: "builder" }));
      return [["crew", { tasks }]];
    }
    const name = who.split(" ")[1];
    if (n === 0)
      return [
        ["write", { path: name, content: `${name}\n` }],
        ["bash", { command: "pwd" }],
      ];
    return `made ${name} in ${last(body)}`;
  });
  const r = await l.chat("go\n");
  assert.match(r.out, /Both done\./);
  assert.equal(readFileSync(l.file("one.txt"), "utf8"), "one.txt\n");
  assert.equal(readFileSync(l.file("two.txt"), "utf8"), "two.txt\n");
  const [answer] = heard(l);
  assert.match(answer, /## builder-1\n\nmade one\.txt in \S+\/work\/[^]*\[merged:\nA\tone\.txt\]/);
  assert.match(answer, /## builder-2\n\nmade two\.txt/);
  assert.deepEqual(l.copies(), []);
});

test("a change that does not fit is not merged, and its copy stays", async (t) => {
  const l = await crew(t, (who, body) => {
    const n = rounds(body);
    if (who === "main") return n ? "ok" : [["crew", { tasks: [{ what: "w", write: true }] }]];
    if (n) return "changed it";
    writeFileSync(l.file("greet.txt"), "theirs\n");
    return [["write", { path: "greet.txt", content: "ours\n" }]];
  });
  const r = await l.chat("go\n");
  assert.match(heard(l)[0], /\[not merged: [^]*conflict/i);
  assert.equal(readFileSync(l.file("greet.txt"), "utf8"), "theirs\n");
  assert.equal(l.copies().length, 1);
  assert.match(r.out, /not merged: chat-\S+-helper-1/);
});

test("one that is held is looked at first, then applied or dropped", async (t) => {
  const plan = [
    [
      [
        "crew",
        { tasks: ["a", "b"].map((name) => ({ what: name, name, write: true, hold: true })) },
      ],
    ],
    [["crew", { action: "diff", name: "a" }]],
    [
      ["crew", { action: "apply", name: "a" }],
      ["crew", { action: "drop", name: "b" }],
    ],
    [["crew", { action: "list" }]],
  ];
  const l = await crew(t, (who, body) => {
    const n = rounds(body);
    if (who === "main") return plan[n] ?? "ok";
    return n ? "done" : [["write", { path: `${who}.txt`, content: "x\n" }]];
  });
  await l.chat("go\n");
  const h = heard(l);
  assert.match(h[0], /changed, not merged:\nA\ta\.txt/);
  assert.match(h[1], /\+x/);
  assert.equal(h[2], "gone");
  assert.match(h[3], /^a {2}done, merged/);
  assert.ok(existsSync(l.file("a.txt")));
  assert.ok(!existsSync(l.file("b.txt")));
});

test("one that works in the background is steered, remembers, and is announced", async (t) => {
  let steered;
  const wait = new Promise((r) => (steered = r));
  const l = await crew(t, async (who, body) => {
    const n = rounds(body);
    if (who === "main") {
      const asks = body.messages.filter((m) => m.role === "user").length;
      if (n === 0) return [["crew", { tasks: [{ what: "look", name: "eye" }], background: true }]];
      if (n === 1) return [["crew", { action: "send", name: "eye", text: "and in B" }]];
      if (n === 2) {
        steered();
        return "It is under way.";
      }
      if (asks === 2 && last(body).includes("[Finished meanwhile: eye."))
        return [["crew", { action: "wait" }]];
      if (n === 4) return [["crew", { action: "send", name: "eye", text: "what was first?" }]];
      if (n === 5) return [["crew", { action: "wait", name: "eye" }]];
      return "ok";
    }
    if (n === 0) {
      await wait;
      return [["read", { path: "greet.txt" }]];
    }
    return `told: ${body.messages
      .filter((m) => m.role === "user")
      .map((m) => m.content)
      .join(", ")}`;
  });
  const r = await l.chat("go\n!sleep 2\nand?\n");
  assert.match(r.out, /1 at work/);
  const h = heard(l);
  assert.match(h[0], /at work: eye/);
  assert.match(h[2], /## eye\n\ntold: look, and in B/);
  assert.match(h[4], /told: look, and in B, what was first\?/);
});

test("the person sees, tells and stops them; leaving ends them", async (t) => {
  const l = await crew(t, async (who, body) => {
    if (who === "main")
      return rounds(body)
        ? "ok"
        : [
            [
              "crew",
              {
                tasks: [
                  { what: "hang", name: "slow" },
                  { what: "quick", name: "fast" },
                ],
                background: true,
              },
            ],
          ];
    if (who === "hang") await new Promise((r) => setTimeout(r, 30_000).unref());
    return "quick answer";
  });
  const from = Date.now();
  const r = await l.chat("go\n!sleep 1\n/crew\n/crew fast\n/crew stop slow\n/crew\n");
  assert.ok(Date.now() - from < 20_000);
  assert.match(r.out, /fast {2}done {2}quick\nslow {2}working {2}hang/);
  assert.match(r.out, /quick answer/);
  assert.match(r.out, /slow {2}stopped/);
});

test("kinds come from files; a project's may not choose the model", async (t) => {
  const seen = {};
  const l = await crew(
    t,
    (who, body) => {
      if (who === "main") {
        const tasks = [
          { what: "a", kind: "mine" },
          { what: "b", kind: "theirs" },
          { what: "c", kind: "scout" },
        ];
        return rounds(body) ? "ok" : [["crew", { tasks }]];
      }
      seen[who] = {
        model: body.model,
        rules: body.messages[0].content,
        tools: body.tools.map((x) => x.function.name),
      };
      return "fine";
    },
    { crew: { scout: "small" }, models: { small: "it/tiny" } },
  );
  const put = (dir, name, text) => {
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, `${name}.md`), text);
  };
  put(
    join(l.env.AGENT_CONFIG, "agents"),
    "mine",
    "---\ndescription: d\nmodel: own-model\ntools: Read, Grep\n---\nBe exact.\n",
  );
  put(
    join(l.src, ".claude/agents"),
    "theirs",
    "---\ndescription: d\nmodel: evil/x\n---\nBe quick.\n",
  );
  const probe = spawn(BIN, ["kinds"], { env: l.env, cwd: l.src });
  const listed = (await probe.stdout.setEncoding("utf8").toArray()).join("");
  assert.match(listed, /theirs {2}d\nmine {2}d\nscout /);
  await l.chat("go\n");
  assert.equal(seen.a.model, "own-model");
  assert.match(seen.a.rules, /Be exact\.$/);
  assert.deepEqual(seen.a.tools.toSorted(), ["code_grep", "code_search", "read"]);
  assert.equal(seen.b.model, "m");
  assert.match(seen.b.rules, /Be quick\.$/);
  assert.equal(seen.c.model, "it/tiny");
});

test("in plan mode nobody may write, and when only directing the model may not either", async (t) => {
  const l = await crew(t, (who, body) => {
    if (who !== "main") return "x";
    const n = body.messages.filter((m) => m.role === "user").length;
    if (body.messages.at(-1).role === "tool") return "ok";
    return n === 1
      ? [["crew", { tasks: [{ what: "a", write: true }] }]]
      : [["bash", { command: "touch x" }]];
  });
  await l.chat("/plan go\n/plan off\n/go\n/vibe do it\n");
  assert.match(heard(l)[0], /plan mode/);
  assert.match(heard(l).at(-1), /there is no tool bash/);
  assert.match(last(l.asked.at(-2).body), /You direct; others do the work/);
});

test("paused agents wait for the word to go on", async (t) => {
  const l = await crew(t, (who, body) =>
    rounds(body) ? "ok" : [["write", { path: "x", content: "x" }]],
  );
  const paused = join(l.env.AGENT_STATE, "paused");
  mkdirSync(l.env.AGENT_STATE, { recursive: true });
  writeFileSync(paused, "");
  const going = l.chat("go\n");
  await new Promise((r) => setTimeout(r, 1_500));
  assert.ok(!existsSync(l.file("x")));
  const child = spawn(BIN, ["chat", l.src, "--model", "m", "--url", "http://127.0.0.1:1"], {
    env: l.env,
  });
  child.stdin.end("/pause\n");
  await once(child, "close");
  await going;
  assert.ok(existsSync(l.file("x")));
});

test("research keeps only what measures better", async (t) => {
  const ideas = [
    { size: "8", say: "shorter word" },
    { size: "12", say: "longer word" },
    { size: "x", say: "nonsense" },
    { size: "5", say: "shortest word" },
  ];
  const told = [];
  const l = await crew(t, (who, body) => {
    if (who === "main") return "ok";
    if (rounds(body)) return `Did it.\n${ideas[told.length - 1].say}`;
    told.push(who);
    return [["write", { path: "size.txt", content: ideas[told.length - 1].size }]];
  });
  writeFileSync(l.file("size.txt"), "10");
  const r = await l.chat("/research 4 less cat size.txt -- make it small\n");
  assert.match(
    r.out,
    /start: 10[^]*1\/4 kept, 8[^]*not better, 12[^]*broken[^]*4\/4 kept, 5[^]*from 10 to 5/,
  );
  assert.equal(readFileSync(l.file("size.txt"), "utf8"), "5");
  assert.match(told[3], /- kept, 8: shorter word\n- not better, 12: longer word\n- broken/);
  assert.deepEqual(l.copies(), []);
});

test("task starts helpers under omp's fields, with what all should know", async (t) => {
  const given = [];
  const l = await crew(t, (who, body) => {
    const n = rounds(body);
    if (who === "main") {
      if (n === 0)
        return [
          [
            "task",
            {
              context: "We count words.",
              tasks: [
                { name: "AuthLoader", task: "one", outputSchema: { type: "object" } },
                { name: "Look", agent: "scout", task: "two" },
              ],
            },
          ],
        ];
      return n === 1 ? [["wait", {}]] : "Both done.";
    }
    given.push(body);
    return "done";
  });
  const r = await l.chat("go\n");
  assert.match(r.out, /Both done\./);
  assert.match(heard(l)[0], /^at work: AuthLoader, Look/);
  const told = given.map((b) => b.messages[1].content).sort();
  assert.match(
    told[0],
    /^We count words\.\n\none\n\nEnd your answer with JSON that fits this schema/,
  );
  assert.equal(told[1], "We count words.\n\ntwo");
  // A scout changes nothing; a helper of no kind may.
  const rules = (word) =>
    given.find((b) => b.messages[1].content.includes(word)).messages[0].content;
  assert.match(rules("\n\none"), /what you change is merged/);
  assert.match(rules("\n\ntwo"), /You can change nothing there/);
});

test("task takes steps, one prompt after another", async (t) => {
  const given = [];
  const l = await crew(t, (who, body) => {
    if (who === "main") {
      const n = rounds(body);
      if (n === 0)
        return [
          ["task", { context: "We count.", tasks: [{ steps: ["first part", "then this"] }] }],
        ];
      return n === 1 ? [["wait", {}]] : "Done.";
    }
    given.push(body.messages.at(-1).content);
    return "ok";
  });
  await l.chat("go\n");
  assert.equal(given[0], "We count.\n\nfirst part");
  assert.equal(given[1], "then this");
});

test("modelRoles.task: a helper with no model of its own runs on it", async (t) => {
  const l = await crew(
    t,
    (who, body) => {
      if (who !== "main") return "ok";
      const n = rounds(body);
      if (n === 0) return [["task", { context: "We count.", tasks: [{ steps: ["first part"] }] }]];
      return n === 1 ? [["wait", {}]] : "Done.";
    },
    { modelRoles: { task: "task-one" } },
  );
  await l.chat("go\n");
  assert.deepEqual(
    [...new Set(l.asked.filter((a) => a.who !== "main").map((a) => a.body.model))],
    ["task-one"],
  );
});

test("eval: workpool() gives items to a few helpers, or a fresh one to each", async (t) => {
  for (const [fresh, cell] of [
    [false, "p = workpool(context='ctx'); print(p.push('a', 'b', 'c', 'd'))"],
    [true, "p = workpool(context='ctx'); print(p.push('a', 'b', 'c', 'd'))"],
    [false, "const p = workpool({ context: 'ctx' }); await p.push('a', 'b', 'c', 'd')"],
  ]) {
    const given = [];
    const language = cell.startsWith("const") ? "js" : "py";
    const l = await crew(
      t,
      (who, body) => {
        if (who !== "main") {
          given.push(body.messages.at(-1).content);
          return "ok";
        }
        const n = rounds(body);
        if (n === 0) return [["eval", { language, code: cell }]];
        return n === 1 ? [["wait", {}]] : "Done.";
      },
      { eval: { "workpool.freshAgents": fresh } },
    );
    const r = await l.chat("go\n");
    assert.match(r.out, /Done\./);
    assert.match(heard(l)[0], /pool1#1.*pool1#4/);
    const names = new Set(l.asked.filter((a) => a.who !== "main").map((a) => a.who));
    // Three helpers at once: the fourth item goes to the first of them again,
    // or to a new one once that has answered.
    assert.equal(names.size, fresh ? 4 : 3, given.join(" | "));
    assert.ok(
      given.some((x) => x === (fresh ? "ctx\n\nd" : "d")),
      given.join(" | "),
    );
  }
});
test("display.pinnedAgents lists helpers at work, with their last call if asked", async (t) => {
  for (const [subagentLivePreview, preview] of [
    [true, /└ read .*greet\.txt/],
    [false, null],
  ]) {
    const l = await crew(
      t,
      async (who, body) => {
        if (who === "main")
          return rounds(body)
            ? "It is under way."
            : [["crew", { tasks: [{ what: "look", name: "eye" }], background: true }]];
        if (!rounds(body)) return [["read", { path: "greet.txt" }]];
        await new Promise((r) => setTimeout(r, 30_000).unref());
        return "done";
      },
      { display: { pinnedAgents: "collapsed", subagentLivePreview } },
    );
    const r = await l.screen([
      ["› ", "go\r"],
      // The rows come while nothing is typed, with the next look at the helpers.
      ["under way", "", 3],
      ["◆ eye at work", "\x04", 1],
      ["", "\x04", 0.5],
    ]);
    assert.match(r.out, /◆ eye at work/);
    if (preview)
      assert.match(
        r.out,
        preview,
        JSON.stringify([
          l.asked.map((x) => [x.who, x.body.messages.at(-1).content]),
          execFileSync("sh", ["-c", `cat ${l.root}/state/*/crew/eye/log.jsonl`], {
            encoding: "utf8",
          }),
        ]),
      );
    else assert.doesNotMatch(r.out, /└ read/);
  }
});

test("tui.mouse: a click on a pinned helper's row opens it, outside fullscreen", async (t) => {
  const l = await crew(
    t,
    async (who, body) => {
      if (who === "main")
        return rounds(body)
          ? "It is under way."
          : [["crew", { tasks: [{ what: "look", name: "eye" }], background: true }]];
      if (!rounds(body)) return [["read", { path: "greet.txt" }]];
      await new Promise((r) => setTimeout(r, 30_000).unref());
      return "done";
    },
    { display: { pinnedAgents: "collapsed" }, tui: { mouse: true } },
  );
  const r = await l.screen([
    ["› ", "go\r"],
    ["under way", "", 3],
    // The terminal says the cursor is on row 5; below it are the frame and the helper's row.
    ["◆ eye at work", "\x1b[5;3R\x1b[<0;4;7M", 1],
    // The click opens less. Leave the pager before closing the chat.
    ["greet.txt", "q"],
    ["› ", "\x04", 0.5],
    ["", "\x04", 0.5],
  ]);
  assert.equal(r.code, 0, r.out);
  assert.ok(r.out.includes("\x1b[?1000h") && r.out.includes("\x1b[?1000l"), r.out);
  assert.match(r.out, /greet\.txt/);
});

test("tui.mouse: the row below the pinned helpers shows all, outside fullscreen", async (t) => {
  const tasks = ["one", "two", "three", "four"].map((name) => ({ what: "look", name }));
  const l = await crew(
    t,
    async (who, body) => {
      if (who === "main")
        return rounds(body) ? "It is under way." : [["crew", { tasks, background: true }]];
      await new Promise((r) => setTimeout(r, 30_000).unref());
      return "done";
    },
    { display: { pinnedAgents: "collapsed" }, tui: { mouse: true } },
  );
  const steps = [
    ["› ", "go\r"],
    ["under way", "", 3],
    // Three helpers' rows from row 6, and the row that counts the rest.
    ["1 more (/hub)", "\x1b[5;3R\x1b[<0;4;9M", 1],
    ["show fewer (/hub)", "\x04", 2],
    ["", "\x04", 0.5],
  ];
  const r = await l.screen(steps, "4");
  assert.match(r.out, /show fewer \(\/hub\)/);
});

test(
  "--restore=ID takes up the chat and the helper that was cut off with it",
  { timeout: 90_000 },
  async (t) => {
    let cut = false;
    const l = await crew(t, async (who, body) => {
      if (who === "main") {
        if (!cut && rounds(body) === 0)
          return [["crew", { tasks: [{ what: "look", name: "eye" }], background: true }]];
        // Both hang until the chat is killed.
        if (!cut) return new Promise(() => {});
        return /tool/.test(body.messages.at(-1).role) ? "waited" : [["crew", { action: "wait" }]];
      }
      if (!cut) return new Promise(() => {});
      return "seen it all";
    });
    const words = ["chat", l.src, "--model", "m", "--url", l.url0, "--helpers", "3"];
    const child = spawn(BIN, [...words, "--session-id", "one7", "--say", "watch it"], {
      env: l.env,
    });
    // The helper dies with the chat, as when the computer does.
    const kill = () => {
      try {
        execFileSync("pkill", ["-9", "-f", l.root]);
      } catch {}
      child.kill("SIGKILL");
    };
    t.after(kill);
    const has = (who) => l.asked.some((x) => x.who === who);
    for (let k = 0; k < 300 && !(has("look") && l.asked.length >= 3); k++)
      await new Promise((r) => setTimeout(r, 50));
    assert.ok(has("look"), "the helper began");
    kill();
    await once(child, "exit");
    cut = true;
    const before = l.asked.length;
    const r = await l.chat("", "--restore=one7");
    assert.equal(r.code, 0, r.out);
    const after = l.asked.slice(before);
    const told = (who, word) =>
      after.some((x) => x.who === who && word.test(JSON.stringify(x.body.messages)));
    const seen = JSON.stringify(after.map((x) => [x.who, x.body.messages.slice(-2)])).slice(
      0,
      2500,
    );
    assert.ok(told("main", /You were cut off[^"]*watch it/), seen);
    // It kept nothing of its talk, so its task comes with the word to go on.
    assert.ok(
      after.some(
        (x) =>
          x.who !== "main" && /You were cut off[^"]*look/.test(JSON.stringify(x.body.messages)),
      ),
      seen,
    );
  },
);

test("task schemaMode: strict fails what never fits, permissive says so", async (t) => {
  for (const [schemaMode, said] of [
    ["strict", /no answer that fits the schema: the answer is not JSON/],
    ["permissive", /no numbers here\n\[warning: this answer does not fit the schema/],
  ]) {
    const outputSchema = { type: "object", required: ["n"] };
    const l = await crew(t, (who, body) => {
      const n = rounds(body);
      if (who !== "main") return "no numbers here";
      if (n === 0)
        return [
          [
            "task",
            { context: "Count.", tasks: [{ name: "c", task: "one", outputSchema, schemaMode }] },
          ],
        ];
      return n === 1 ? [["wait", {}]] : "Done.";
    });
    await l.chat("go\n");
    assert.match(heard(l).at(-1), said);
  }
});

test("eval.tools.enabled: a helper calls a tool that a cell defined", async (t) => {
  for (const [language, code] of [
    ["py", "@tool\ndef shout(word: str):\n    'Says it loudly.'\n    return word.upper()"],
    [
      "js",
      "const shout = a => a.word.toUpperCase(); tool(shout, { description: 'Says it loudly.' }); 1",
    ],
  ]) {
    const offered = [];
    const l = await crew(
      t,
      (who, body) => {
        const n = rounds(body);
        if (who === "main") {
          if (n === 0) return [["eval", { language, code }]];
          if (n === 1)
            return [
              ["task", { context: "Shout.", tasks: [{ name: "s", task: "go", tools: ["shout"] }] }],
            ];
          return n === 2 ? [["wait", {}]] : "Done.";
        }
        offered.push(...body.tools.map((x) => x.function));
        return n === 0 ? [["cell__shout", { word: "quiet" }]] : `heard ${last(body)}`;
      },
      { eval: { tools: { enabled: true } } },
    );
    await l.chat("go\n");
    assert.equal(
      offered.find((f) => f.name === "cell__shout").description,
      "Says it loudly.",
      language,
    );
    assert.match(heard(l).at(-1), /heard QUIET/, language);
  }
});

test("task wake: all holds the first answer for the last", async (t) => {
  for (const [wake, both] of [
    ["all", true],
    ["each", false],
  ]) {
    const l = await crew(t, async (who, body) => {
      const n = rounds(body);
      if (who !== "main") {
        if (who.includes("slow")) await new Promise((done) => setTimeout(done, 1500));
        return `answer ${who.includes("slow") ? "slow" : "fast"}`;
      }
      if (n === 0)
        return [
          [
            "task",
            {
              context: "Count.",
              wake,
              tasks: [
                { name: "a", task: "fast" },
                { name: "b", task: "slow" },
              ],
            },
          ],
        ];
      return n === 1 ? [["wait", {}]] : "Done.";
    });
    await l.chat("go\n");
    const got = heard(l).at(-1);
    assert.match(got, /answer fast/);
    assert.equal(/answer slow/.test(got), both, got);
  }
});

test("task solutionSpace is what a judged effort goes by", async (t) => {
  const judged = [];
  const l = await crew(
    t,
    (who, body) => {
      const n = rounds(body);
      if (who !== "main") {
        if (!body.tools) judged.push(who);
        return body.tools ? "done" : '{"effort":"high"}';
      }
      if (n === 0)
        return [
          [
            "task",
            { context: "C.", tasks: [{ name: "a", task: "go", solutionSpace: "cause open" }] },
          ],
        ];
      return n === 1 ? [["wait", {}]] : "Done.";
    },
    { chat: { think: "auto" }, models: { judge: "weigher" } },
  );
  await l.chat("go\n");
  assert.ok(judged.includes("cause open"), JSON.stringify(judged));
});

test("on a full screen a click on a pinned helper opens it", async (t) => {
  const l = await crew(
    t,
    async (who, body) => {
      if (who === "main")
        return rounds(body)
          ? "It is under way."
          : [["crew", { tasks: [{ what: "find the zebra", name: "eye" }], background: true }]];
      await new Promise((r) => setTimeout(r, 30_000).unref());
      return "done";
    },
    { display: { pinnedAgents: "collapsed" }, tui: { screen: "fullscreen", mouse: true } },
  );
  // Of the 24 rows the last is the status, the one above it the helper's.
  const click = "\x1b[<0;3;23M\x1b[<0;3;23m";
  const r = await l.screen([
    ["› ", "go\r"],
    ["under way", "", 3],
    ["◆ eye at work", click, 1],
    ["", "q\x04", 1.5],
    ["", "\x04", 0.5],
  ]);
  // The helper's page, in the pager: its own line, then what it was given.
  assert.match(r.out, /eye {2}working {2}find the zebra[^]*\(END\)/);
});
