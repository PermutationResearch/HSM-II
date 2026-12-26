// The kinds of memory: a bank to search, a Hindsight server, summaries of
// earlier chats, and decisions. The model answers by what it is asked.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  statSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { once } from "node:events";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

/** A chat whose model answers `route(system, question, body)`; "ok" if that says nothing. */
async function mind(t, config, route = () => undefined) {
  let l;
  const steps = new Proxy(
    {},
    {
      get: (_, k) => {
        const { body } = l.asked[Number(k)];
        const system = body.messages.find((m) => m.role === "system")?.content ?? "";
        const said = route(system, body.messages.at(-1).content, body);
        return typeof said === "string" ? { say: said } : (said ?? { say: "ok" });
      },
    },
  );
  l = await lab(t, steps);
  mkdirSync(join(l.root, "config"));
  l.set = (c) => writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(c));
  l.set(config);
  l.chats = () => l.asked.filter((a) => /You are a coding agent/u.test(a.body.messages[0].content));
  l.first = (n) => l.chats()[n].body.messages.findLast((m) => m.role === "user").content;
  return l;
}

/** Until `look` gives something, as the work goes on beside the chat. */
async function until(look, what) {
  for (let k = 0; k < 400; k += 1) {
    const got = look();
    if (got) return got;
    await new Promise((r) => {
      setTimeout(r, 25);
    });
  }
  assert.fail(`waited in vain for ${what}`);
}

/** A server that answers JSON, and what it was asked. */
async function far(t, answer) {
  const asked = [];
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    const ask = {
      method: req.method,
      path: req.url,
      auth: req.headers.authorization,
      body: text ? JSON.parse(text) : null,
    };
    asked.push(ask);
    const said = answer(ask);
    res.writeHead(said?.status ?? 200, { "content-type": "application/json" });
    res.end(JSON.stringify(said?.body ?? said ?? {}));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return { asked, url: `http://127.0.0.1:${server.address().port}` };
}

const banks = (l) => {
  const at = join(l.root, "config", "memory", "banks");
  return existsSync(at) ? readdirSync(at).filter((n) => n.endsWith(".db")) : [];
};
const rows = (l, sql, bank = banks(l)[0]) => {
  const file = join(l.root, "config", "memory", "banks", bank);
  const out = execFileSync("sqlite3", ["-json", "-cmd", ".timeout 5000", file, sql]).toString();
  return out.trim() ? JSON.parse(out) : [];
};
const answers = (l) => {
  const all = l
    .chats()
    .at(-1)
    .body.messages.filter((m) => m.role === "tool");
  return all.map((m) => m.content);
};
const offered = (l, n = 0) => l.chats()[n].body.tools.map((x) => x.function.name);
const calling = (calls) => {
  const left = [...calls];
  return (system, _q, body) => {
    if (!/You are a coding agent/u.test(system)) return undefined;
    if (body.messages.at(-1).role === "user" || body.messages.at(-1).role === "tool") {
      const next = left.shift();
      if (next) return { calls: [typeof next === "function" ? next(body) : next] };
    }
    return undefined;
  };
};

test("a bank keeps, finds, changes and forgets, and shows all of a memory", async (t) => {
  const long = `The gate opens at dawn. ${"filler words here. ".repeat(60)}The password store is called Juniper.`;
  let id;
  const grab = (body) => {
    [, id] = /\(id: (m[0-9a-f]+)\)/u.exec(body.messages.at(-1).content);
    return id;
  };
  const l = await mind(
    t,
    { memory: { kind: "bank" } },
    calling([
      [
        "retain",
        {
          items: [{ content: long, context: "said at lunch" }, { content: "Tests run with bun." }],
        },
      ],
      ["recall", { query: "what is Juniper" }],
      (b) => ["read", { path: `memory://${grab(b)}` }],
      () => [
        "memory_edit",
        { op: "update", id, content: "The password store is called Cedar.", importance: 7 },
      ],
      () => ["recall", { query: "password store" }],
      () => ["memory_edit", { op: "invalidate", id, replacement_id: "mnothing" }],
      () => ["memory_edit", { op: "invalidate", id }],
      () => ["recall", { query: "Cedar password" }],
      () => ["memory_edit", { op: "forget", id }],
      () => ["memory_edit", { op: "forget", id }],
      ["retain", { items: [{ content: "for all", scope: "global" }] }],
    ]),
  );
  const r = await l.pipe("go\n");
  assert.equal(r.code, 0, r.err);
  const a = answers(l);
  assert.deepEqual(
    ["recall", "retain", "reflect", "memory_edit", "memory"].map((n) => offered(l).includes(n)),
    [true, true, true, true, false],
  );
  assert.equal(a[0], "2 memories stored.");
  assert.match(
    a[1],
    /^Found 1 relevant memory .*\n\n- ….*Juniper\. \(id: m[0-9a-f]{12}\) \[retain\]/su,
  );
  assert.ok(a[1].length < 800, "a preview, not all of it");
  assert.match(a[2], /context: said at lunch/);
  assert.match(a[2], /veracity: tool/);
  assert.ok(a[2].includes(long));
  assert.match(a[3], /updated in bank src-[0-9a-f]{12} \(working\)/);
  assert.match(a[4], /Cedar/);
  assert.match(a[5], /there is no memory mnothing/);
  assert.match(a[6], /invalidated/);
  assert.equal(a[7], "No relevant memories found.");
  assert.match(a[8], /deleted/);
  assert.match(a[9], /was not found/);
  assert.match(a[10], /keep each project's memory to itself; nothing was kept/);
  assert.equal(rows(l, "SELECT count(*) n FROM memo WHERE kind='fact'")[0].n, 1);
});

test("a new chat begins with what fits, and one that goes on is not told again", async (t) => {
  const l = await mind(t, { memory: { kind: "bank" } });
  const one = await l.pipe("/memory add The person wants tabs, never spaces\nhello there\n");
  assert.equal(one.code, 0, one.err);
  assert.ok(!l.first(0).includes("<memories>"), "nothing fits a greeting");
  await l.pipe("should I use tabs or spaces?\nand now?\n");
  assert.match(
    l.first(1),
    /^<memories>\n[^]*never spaces[^]*<\/memories>\n\n[^]*tabs or spaces\?/u,
  );
  assert.equal(l.chats()[2].body.messages.filter((m) => /<memories>/u.test(m.content)).length, 1);
  const last = l.state().at(-1);
  await l.pipe("tabs?\n", "--resume", last);
  const again = l.chats()[3].body.messages;
  assert.equal(again.filter((m) => /<memories>/u.test(m.content)).length, 1, "the same words");
  l.set({ memory: { kind: "bank" }, bank: { auto_recall: false } });
  await l.pipe("tabs or spaces?\n");
  assert.ok(!l.first(4).includes("<memories>"));
  // Another project knows nothing of it.
  l.set({ memory: { kind: "bank" } });
  const other = join(l.root, "other");
  mkdirSync(other);
  const out = execFileSync(BIN, ["chat", other, "--url", l.url, "--model", "m"], {
    env: l.env,
    input: "/memory find tabs\n",
  }).toString();
  assert.match(out, /No relevant memories found/);
});

test("omp's words for a bank's scope are taken", async (t) => {
  const retain = [["retain", { items: [{ content: "Deploy from the harbour branch." }] }]];
  for (const [scope, bank] of [
    ["global", "default.db"],
    ["per-project-tagged", undefined],
  ]) {
    const l = await mind(t, { memory: { kind: "bank" }, bank: { scope } }, calling(retain));
    await l.pipe("go\n");
    if (bank) assert.deepEqual(banks(l), [bank], scope);
    else assert.ok(!banks(l).includes("default.db"), banks(l).join());
  }
});

test("omp's `on` has the judge look at what a bank found", async (t) => {
  const judged = await mind(t, { memory: { kind: "bank" }, bank: { judge: "on" } }, (system) =>
    system.startsWith("You judge whether") ? "1: irrelevant\n2: relevant" : undefined,
  );
  await judged.pipe("/memory add The importer is old\n/memory add The importer is new\n");
  await judged.pipe("what about the importer?\n");
  assert.equal(judged.first(0).match(/\(id: m/gu).length, 1, judged.first(0));
});

test("both scopes write to the project and find in the shared bank too", async (t) => {
  const l = await mind(
    t,
    { memory: { kind: "bank" }, bank: { scope: "both" } },
    calling([
      [
        "retain",
        {
          items: [
            { content: "Answers are in French.", scope: "global" },
            { content: "Deploy from the harbour branch." },
          ],
        },
      ],
    ]),
  );
  await l.pipe("go\n");
  assert.equal(banks(l).length, 2);
  assert.equal(
    rows(l, "SELECT content FROM memo", "default.db")[0].content,
    "Answers are in French.",
  );
  const r = await l.pipe("/memory find french answers\n/memory find harbour\n/memory stats\n");
  assert.match(r.out, /Answers are in French/);
  assert.match(r.out, /harbour branch/);
  assert.match(r.out, /default: 1 working/);
});

test("what was said is kept beside the chat, facts are drawn from it, and old talks are put together", async (t) => {
  const l = await mind(t, { memory: { kind: "bank" }, bank: { every: 2 } }, (system, question) => {
    if (system.startsWith("You draw lasting facts")) {
      assert.match(question, /\[user\]\nuse the blue engine/u);
      return "Here:\n- The blue engine was chosen because it is quiet.\n";
    }
    if (question.startsWith("These are notes")) return undefined;
    if (system.startsWith("These are notes")) return "The blue engine it is.";
    if (system.startsWith("You answer from notes")) return "It is quiet, the notes say.";
    return undefined;
  });
  const r = await l.pipe("use the blue engine\nyes\n");
  assert.equal(r.code, 0, r.err);
  await until(
    () => banks(l).length && rows(l, "SELECT 1 FROM memo WHERE store='fact'").length,
    "a fact",
  );
  const talk = rows(l, "SELECT * FROM memo WHERE kind='talk'");
  assert.equal(talk.length, 1);
  assert.equal(talk[0].veracity, "unknown");
  assert.match(talk[0].content, /\[assistant\]\nok/);
  assert.ok(!talk[0].look.includes("[assistant]"), "searched without the marks");
  const fact = rows(l, "SELECT * FROM memo WHERE store='fact'")[0];
  assert.equal(fact.source, talk[0].id);
  const more = await l.pipe(
    `/memory drop ${fact.id}\n/memory about why blue?\n/memory queue\n/memory sync\n/memory queue\n/memory diagnose\n`,
  );
  assert.match(more.out, /read-only fact/);
  assert.match(more.out, /It is quiet, the notes say/);
  assert.match(more.out, /1 talk not put together yet/);
  assert.match(more.out, /1 talk put together/);
  assert.match(more.out, /0 talks not put together yet/);
  assert.match(more.out, /quick_check|: ok/);
  const sum = rows(l, "SELECT * FROM memo WHERE store='episodic'")[0];
  assert.equal(sum.content, "The blue engine it is.");
  assert.equal(rows(l, `SELECT part_of FROM memo WHERE id='${talk[0].id}'`)[0].part_of, sum.id);
  const no = await l.pipe("/memory clear\n/memory clear yes\n/memory stats\n");
  assert.match(no.out, /Say \/memory clear yes/);
  assert.match(no.out, /is gone/);
  assert.equal(banks(l).length, 0);
});

test("a bank searches by meaning, and by words alone when the server fails", async (t) => {
  let broken = false;
  const e = await far(t, ({ body }) =>
    broken
      ? { status: 500, body: { error: "out of order" } }
      : {
          data: body.input.map((x, index) => ({
            index,
            embedding: /cat|feline/iu.test(x) ? [1, 0.1, 0] : [0, 0.2, 1],
          })),
        },
  );
  const config = (more = {}) => ({
    memory: { kind: "bank" },
    bank: { embed: "mine/small", embed_prefix: "query: ", embed_kind: true, ...more },
    providers: { mine: { url: `${e.url}/v1` } },
  });
  const l = await mind(t, config());
  const r = await l.pipe(
    "/memory add The cat sleeps\n/memory add Rockets are loud\n/memory find feline\n/memory diagnose\n",
  );
  assert.match(r.out, /The cat sleeps/);
  assert.ok(!/Found[^]*Rockets/u.test(r.out));
  assert.match(r.out, /mine\/small answers, 3 numbers/);
  const ask = e.asked.find((a) => a.body.input[0].startsWith("query: "));
  assert.equal(ask.body.input_type, "query");
  assert.equal(e.asked[0].body.input_type, "passage");
  // Another model: all are made anew, or none.
  l.set(config({ embed: "mine/other" }));
  broken = true;
  const bad = await l.pipe(
    "/memory sync\n/memory find rockets\n/memory find feline\n/memory diagnose\n",
  );
  assert.match(bad.out, /Rockets are loud/);
  assert.match(bad.out, /No relevant memories found/);
  assert.match(bad.out, /searching by words only/);
  assert.equal(rows(l, "SELECT count(*) n FROM memo WHERE vec_by='mine/small'")[0].n, 2);
  broken = false;
  await l.pipe("/memory sync\n");
  assert.equal(rows(l, "SELECT count(*) n FROM memo WHERE vec_by='mine/other'")[0].n, 2);
});

test("ties, voices, the cache and the judge change what a bank finds", async (t) => {
  const l = await mind(
    t,
    { memory: { kind: "bank" }, bank: { ties: true, voices: true, cache: true } },
    (system) => (system.startsWith("You judge whether") ? "1: irrelevant\n2: relevant" : undefined),
  );
  const r = await l.pipe(
    "/memory add The importer lives in `src/load.ts`\n/memory add Never change `src/load.ts` on Fridays\n/memory add Bananas are yellow\n/memory find importer\n",
  );
  assert.equal(rows(l, "SELECT why FROM tie")[0]?.why, "src/load.ts", r.out + r.err);
  assert.match(r.out, /importer lives[^]*on Fridays/u, "a tie brings the other along");
  assert.ok(!/Found[^]*Bananas/u.test(r.out));
  assert.equal(rows(l, "SELECT count(*) n FROM answer")[0].n, 1);
  const again = await l.pipe("/memory find importer\n/memory add Importer two\n");
  assert.match(again.out, /importer lives/);
  assert.equal(rows(l, "SELECT count(*) n FROM answer")[0].n, 0, "a new memory empties the cache");
  l.set({ memory: { kind: "bank" }, bank: { judge: true } });
  await l.pipe("what about the importer?\n");
  assert.equal(l.first(0).match(/\(id: m/gu).length, 1, "only what was judged of use");
});

test("a Hindsight server is asked and told, with the project's tag", async (t) => {
  let down = false;
  const h = await far(t, ({ method, path }) => {
    if (down) return { status: 503, body: { detail: "asleep" } };
    if (path.endsWith("/recall"))
      return {
        results: [{ text: "Use the green door", type: "world", mentioned_at: "2026-12-01" }],
      };
    if (path.endsWith("/reflect")) return { text: " Green, because it opens. " };
    if (path.endsWith("/mental-models") && method === "GET")
      return {
        items: [
          { id: "x", name: "Doors", content: "All doors are green.", tags: ["project:src"] },
          { id: "y", name: "Not ours", content: "secret of others", tags: ["project:else"] },
        ],
      };
    return {};
  });
  const l = await mind(
    t,
    {
      memory: { kind: "hindsight" },
      hindsight: {
        server: h.url,
        token: "tok-1234567",
        every: 1,
        chat_tags: ["from:chat"],
        share: true,
      },
    },
    calling([
      [
        "retain",
        {
          items: [
            { content: "Paint it green. tok-1234567", context: "yard" },
            { content: "Be brief", scope: "global" },
          ],
        },
      ],
      ["recall", { query: "door" }],
      ["reflect", { query: "why green", context: "for the report" }],
    ]),
  );
  const r = await l.pipe("which door?\n");
  assert.equal(r.code, 0, r.err);
  assert.match(l.first(0), /<memories>[^]*- Use the green door \[world\] \(2026-12-01\)/u);
  const system = l.chats()[0].body.messages[0].content;
  assert.match(system, /## Doors\nAll doors are green/);
  assert.ok(!system.includes("secret of others"));
  const a = answers(l);
  assert.equal(a[0], "2 memories queued.");
  assert.match(a[1], /^Found 1 relevant memory/);
  assert.equal(a[2], "Green, because it opens.");
  const recall = h.asked.find((x) => x.path.endsWith("/recall"));
  assert.equal(recall.path, "/v1/default/banks/agent/memories/recall");
  assert.equal(recall.auth, "Bearer tok-1234567");
  assert.deepEqual(recall.body, {
    query: "which door?",
    budget: "mid",
    max_tokens: 1024,
    types: ["world", "experience"],
    tags: ["project:src"],
    tags_match: "any",
  });
  const kept = () => h.asked.filter((x) => x.method === "POST" && x.path.endsWith("/memories"));
  await until(() => kept().length >= 3, "the server to be told");
  const items = kept().flatMap((x) => x.body.items);
  const green = items.find((x) => x.content.startsWith("Paint"));
  assert.ok(!JSON.stringify(green).includes("tok-1234567"));
  assert.deepEqual(
    [green.context, green.tags, green.update_mode],
    ["yard", ["project:src"], "replace"],
  );
  assert.equal(items.find((x) => x.content === "Be brief").tags, undefined);
  const talk = items.find((x) => x.content.startsWith("[role: user]"));
  assert.deepEqual(talk.tags, ["project:src", "from:chat"]);
  assert.ok(
    h.asked.some((x) => x.method === "PUT"),
    "the bank was made",
  );
  // While it is down nothing is lost.
  down = true;
  const away = await l.pipe("/memory add Remember the well\n/memory queue\n/memory find x\n");
  assert.match(away.out, /1 waiting for/);
  assert.match(away.out, /asleep/);
  down = false;
  const back = await l.pipe(
    "/memory sync\n/memory queue\n/memory models seed\n/memory models list\n/memory stats\n",
  );
  assert.match(back.out, /0 waiting/);
  assert.ok(
    kept()
      .flatMap((x) => x.body.items)
      .some((x) => x.content === "Remember the well"),
  );
  assert.match(back.out, /made person, conventions-src, decisions-src/);
  assert.match(back.out, /x: Doors/);
});

test("the names of a Hindsight bank, what it is told of itself, and what is written down", async (t) => {
  const h = await far(t, ({ method, path }) =>
    path.endsWith("/mental-models") && method === "GET"
      ? { items: [{ id: "x", name: "Doors", content: "door ".repeat(400) }] }
      : {},
  );
  const l = await mind(
    t,
    {
      memory: { kind: "hindsight" },
      hindsight: {
        server: h.url,
        every: 1,
        bank_prefix: "team",
        retain_context: "workshop",
        retain_mission: "keep colours",
        auto_seed: true,
        model_chars: 600,
        debug: true,
      },
    },
    calling([]),
  );
  const r = await l.pipe("which door?\n");
  assert.equal(r.code, 0, r.err);
  const system = l.chats()[0].body.messages[0].content;
  assert.match(system, /## Doors/);
  assert.ok(system.length - system.indexOf("## Doors") < 900, "the models are cut short");
  const kept = () => h.asked.find((x) => x.method === "POST" && x.path.endsWith("/memories"));
  await until(kept, "the server to be told");
  assert.equal(kept().path, "/v1/default/banks/team-agent/memories");
  assert.equal(kept().body.items[0].context, "workshop");
  assert.equal(h.asked.find((x) => x.method === "PUT").body.retain_mission, "keep colours");
  await until(
    () => h.asked.some((x) => x.method === "POST" && x.path.endsWith("/mental-models")),
    "the models to be made",
  );
  const log = readFileSync(join(l.root, "state", "shared", "memory", "hindsight.log"), "utf8");
  assert.match(log, /POST \/memories/);
});

test("how Hindsight is searched and told follows its settings", async (t) => {
  const h = await far(t, ({ path }) =>
    path.endsWith("/recall") ? { results: [{ text: "Use the green door" }] } : {},
  );
  const hindsight = {
    server: h.url,
    bank: "yard",
    scope: "project",
    mission: "doors",
    budget: "high",
    tokens: 333,
    types: ["opinion"],
    every: 2,
    keep: "last-turn",
    overlap: 0,
    turns: 2,
    longest: 40,
  };
  const l = await mind(t, { memory: { kind: "hindsight" }, hindsight }, calling([]));
  await l.pipe("first door\nsecond door\n");
  const told = () => h.asked.filter((x) => x.method === "POST" && x.path.endsWith("/memories"));
  await until(() => told().length >= 1, "the server to be told");
  const recall = h.asked.find((x) => x.path.endsWith("/recall"));
  assert.equal(recall.path, "/v1/default/banks/yard-src/memories/recall");
  assert.deepEqual(
    [recall.body.budget, recall.body.max_tokens, recall.body.types, recall.body.tags],
    ["high", 333, ["opinion"], undefined],
  );
  assert.ok(recall.body.query.length <= 40);
  assert.equal(h.asked.find((x) => x.method === "PUT").body.mission, "doors");
  assert.match(told()[0].body.items[0].content, /first door[^]*second door/);
  assert.match(told()[0].body.items[0].document_id, /-2$/);

  const quiet = await mind(
    t,
    {
      memory: { kind: "hindsight" },
      hindsight: { server: h.url, bank: "hush", every: 1, auto_recall: false, auto_retain: false },
    },
    calling([]),
  );
  await quiet.pipe("a door\n");
  assert.ok(!h.asked.some((x) => x.path.includes("/hush/") && x.path.endsWith("/recall")));
  assert.ok(!h.asked.some((x) => x.path.includes("/hush/") && x.path.endsWith("/memories")));
});

/** Makes a chat look as old as so many hours. */
const age = (l, name, hours) => {
  const when = Date.now() / 1000 - hours * 3600;
  utimesSync(join(l.root, "state", name, "turns.jsonl"), when, when);
};

test("a digest reads the chats that rest, once, and new chats begin with it", async (t) => {
  let bad = false;
  const l = await mind(t, { memory: { kind: "digest" } }, (system, question) => {
    if (system.startsWith("You read a finished talk"))
      return question.includes("about nothing")
        ? "NONE"
        : `Building the ${/boat|house/u.exec(question)}\n\n- Oak was chosen.`;
    if (!system.startsWith("You keep the long memory")) return undefined;
    if (bad) return "sorry";
    return JSON.stringify({
      memory: "# All\nOak.",
      summary: "Everything is built of oak.",
      skills: [
        { name: "sawing", about: "when sawing", text: "Measure twice." },
        { name: "../evil", text: "x" },
      ],
    });
  });
  for (const q of ["a boat", "a house", "about nothing", "too fresh"]) await l.pipe(`${q}\n`);
  const names = l.state().sort();
  for (const n of names.slice(0, 3)) age(l, n, 13);
  const folder = () => {
    const at = join(l.root, "config", "memory", "digest");
    return existsSync(at) ? join(at, readdirSync(at)[0]) : "";
  };
  const reads = () =>
    l.asked.filter((a) => /You read a finished/u.test(a.body.messages[0].content));
  await l.pipe("start\n");
  await until(
    () => folder() && existsSync(join(folder(), "skills", "sawing", "SKILL.md")),
    "the digest",
  );
  assert.equal(reads().length, 3, "the fresh one is left alone");
  await l.pipe("next\n/memory add By hand\n/memory stats\n");
  const system = l.chats().at(-1).body.messages[0].content;
  assert.match(system, /Everything is built of oak/);
  assert.match(system, /memory:\/\/root\/skills\/NAME\/SKILL\.md`: sawing/);
  assert.ok(!existsSync(join(folder(), "evil")));
  assert.equal(reads().length, 3, "none is read twice");
  // A bad answer leaves the old memory as it was, and it is tried again.
  bad = true;
  const no = await l.pipe("/memory sync\n");
  assert.match(no.out, /not JSON; the old memory stays/);
  assert.equal(readFileSync(join(folder(), "MEMORY.md"), "utf8"), "# All\nOak.\n");
  assert.ok(existsSync(join(folder(), "owed")));
  bad = false;
  const yes = await l.pipe("/memory sync\n/memory clear yes\n");
  assert.match(yes.out, /the memory is written from/);
  assert.match(yes.out, /forgotten; the facts are now in/);
});

test("which chats a digest reads, how much of them, and how much is told", async (t) => {
  let bad = true;
  const reader = (system, question) => {
    if (system.startsWith("You read a finished talk"))
      return `Building\n\n- ${/door \d/u.exec(question)}`;
    if (!system.startsWith("You keep the long memory")) return undefined;
    return bad
      ? "sorry"
      : JSON.stringify({ memory: "# All", summary: "Sixteen bytes on, then more." });
  };
  for (const [scan, read] of [
    [6, ["door 5", "hello"]],
    [3, ["hello"]],
  ]) {
    bad = true;
    const digest = { rest_hours: 3, most_days: 3, scan, most_chats: 2, chat_tokens: 20 };
    const l = await mind(
      t,
      {
        memory: { kind: "digest" },
        digest: { ...digest, most_notes: 1, summary_tokens: 4, write_retry_seconds: 0 },
      },
      reader,
    );
    for (let k = 1; k <= 6; k += 1) await l.pipe(`door ${k} ${"long ".repeat(100)}end\n`);
    // One is too old, one not at rest even by the others' measure.
    l.state()
      .sort()
      .forEach((n, k) => age(l, n, k === 5 ? 200 : 2));
    const reads = () =>
      l.asked.filter((a) => /You read a finished/u.test(a.body.messages[0].content));
    await l.pipe("hello\n");
    assert.equal(reads().length, 0, "none has rested for three hours");
    await l.pipe("/memory sync\n");
    const talks = reads().map((a) => a.body.messages[1].content);
    assert.deepEqual(talks.map((x) => /door \d|hello/u.exec(x)[0]).sort(), read);
    assert.ok(talks.every((x) => x.length < 200));
    const writes = l.asked.filter((a) =>
      /You keep the long memory/u.test(a.body.messages[0].content),
    );
    assert.equal(writes[0].body.messages[1].content.match(/^## /gmu).length, 1);
    bad = false;
    await l.pipe("/memory sync\n");
    await l.pipe("again\n");
    const system = l.chats().at(-1).body.messages[0].content;
    assert.match(system, /Sixteen bytes on/);
    assert.ok(!system.includes("then more"));
  }
});

test("a bank's name and folder, how much it tells and whether it keeps talk", async (t) => {
  const bank = { scope: "all", name: "yard", most: 1, tokens: 500, auto_retain: false, every: 1 };
  const l = await mind(t, { memory: { kind: "bank" } });
  const folder = join(l.root, "elsewhere");
  l.set({ memory: { kind: "bank" }, bank: { ...bank, folder } });
  const added = await l.pipe(
    "/memory add Green doors open inward\n/memory add Green doors have brass knobs\n",
  );
  assert.equal(added.out.match(/kept/g)?.length, 2, added.out + added.err);
  assert.ok(existsSync(join(folder, "yard.db")), readdirSync(folder).join());
  await l.pipe("how do the green doors open?\nand then?\n");
  assert.equal(l.first(0).match(/Green doors/gu).length, 1, l.first(0));
  const count = execFileSync("sqlite3", [join(folder, "yard.db"), "SELECT count(*) FROM memo"]);
  assert.equal(count.toString().trim(), "2", "no talk was kept");
});

test("one program at a time writes a digest; the lease is renewed, and runs out", async (t) => {
  const l = await mind(
    t,
    { memory: { kind: "digest" }, digest: { write_lease_seconds: 2, heartbeat_seconds: 0.3 } },
    (system) => {
      if (system.startsWith("You read a finished talk")) return "Doors\n\n- Oak.";
      if (!system.startsWith("You keep the long memory")) return undefined;
      return {
        say: JSON.stringify({ memory: "# All", summary: "Oak." }),
        meanwhile: () => new Promise((r) => setTimeout(r, 5000)),
      };
    },
  );
  await l.pipe("a door\n");
  age(l, l.state()[0], 13);
  const first = l.pipe("/memory sync\n");
  const writes = () =>
    l.asked.filter((a) => /You keep the long memory/u.test(a.body.messages[0].content));
  await until(() => writes().length, "the write");
  // Past the lease of two seconds: it was renewed.
  await new Promise((r) => setTimeout(r, 3000));
  const second = await l.pipe("/memory sync\n");
  assert.match(second.out, /another program is writing the memory/);
  assert.match((await first).out, /the memory is written from/);
  assert.equal(writes().length, 1);
  // One left by a program that is gone is taken.
  const at = join(l.root, "config", "memory", "digest");
  const folder = join(at, readdirSync(at)[0]);
  writeFileSync(join(folder, "lease"), `999999999 ${BigInt(Date.now()) * 1_000_000n * 2n}`);
  const third = await l.pipe("/memory sync\n");
  assert.doesNotMatch(third.out, /another program/);
});

test("omp's names for the memory backend, the embedding variant and the payload share", async (t) => {
  const e = await far(t, ({ body }) => ({
    data: (body.input ?? []).map((_, index) => ({ index, embedding: [1, 0, 0] })),
  }));
  const l = await mind(t, {
    memory: { backend: "mnemopi" },
    bank: { embed_variant: "multilingual" },
    providers: { ollama: { url: e.url } },
  });
  await l.pipe("/memory add Green doors open inward\n");
  assert.equal(e.asked[0].body.model, "intfloat/multilingual-e5-large");

  const small = await mind(
    t,
    { memory: { backend: "local" }, chat: { context: 1000 }, digest: { payload_percent: 0.02 } },
    (system) => (system.startsWith("You read a finished talk") ? "NONE" : undefined),
  );
  await small.pipe(`a ${"long ".repeat(200)}door\n`);
  age(small, small.state()[0], 13);
  await small.pipe("/memory sync\n");
  const [read] = small.asked.filter((a) => /You read a finished/u.test(a.body.messages[0].content));
  assert.ok(read.body.messages[1].content.length < 200, read.body.messages[1].content);
});

test("decisions are heard in what the person says and worked into three files", async (t) => {
  const l = await mind(
    t,
    { memory: { kind: "decisions" }, decisions: { minutes: 0 } },
    (system, question) => {
      if (system.startsWith("You read one message"))
        return question.includes("Postgres")
          ? '{"found":[{"kind":"architecture","text":"Postgres, not MySQL"},{"kind":"gossip","text":"x"}]}'
          : '{"found":[]}';
      if (system.startsWith("You keep three")) {
        assert.match(question, /- \[architecture\] Postgres, not MySQL/);
        return '{"architecture":"- Postgres, not MySQL","product":"","style":""}';
      }
      return undefined;
    },
  );
  const r = await l.pipe("short\nfrom now on we use Postgres and never MySQL\n");
  assert.equal(r.code, 0, r.err);
  const at = () => {
    const f = join(l.root, "config", "memory", "decisions");
    return existsSync(f) ? join(f, readdirSync(f)[0]) : "";
  };
  await until(() => at() && existsSync(join(at(), "architecture.md")), "the file");
  assert.equal(
    l.asked.filter((a) => /You read one message/u.test(a.body.messages[0].content)).length,
    1,
  );
  assert.ok(!existsSync(join(at(), "product.md")));
  await until(() => readdirSync(join(at(), "queue")).length === 0, "the queue to be empty");
  const next = await l.pipe("go\n/memory queue\n/memory view\n");
  assert.match(l.chats().at(-1).body.messages[0].content, /## architecture\n- Postgres, not MySQL/);
  assert.match(next.out, /nothing waits/);
  assert.ok(!offered(l, 0).includes("memory"));
  assert.ok(statSync(join(at(), "last")).isFile());
});

test("memory can be off", async (t) => {
  const l = await mind(t, { memory: { kind: "off" } });
  const r = await l.pipe("hi\n/memory add x\n");
  assert.ok(!offered(l).includes("memory"));
  assert.match(r.out, /keeps only what it hears/);
});

test("a digest's limits: at once, how long to wait, when to try again, how much to put together", async (t) => {
  const run = async (digest, reader, chats = 2) => {
    const l = await mind(t, { memory: { kind: "digest" }, digest }, (system, question) => {
      if (system.startsWith("You read a finished talk")) return reader(question);
      if (system.startsWith("You keep the long memory"))
        return JSON.stringify({ memory: "# All", summary: "Oak." });
      return undefined;
    });
    for (let k = 1; k <= chats; k += 1) await l.pipe(`door ${k}\n`);
    for (const n of l.state()) age(l, n, 13);
    const asked = (what) =>
      l.asked.filter((a) => String(a.body.messages[0].content).startsWith(what));
    l.reads = () => asked("You read a finished talk");
    l.writes = () => asked("You keep the long memory");
    return l;
  };
  for (const [at_once, most] of [
    [1, 1],
    [3, 3],
  ]) {
    let open = 0;
    let seen = 0;
    const slow = () => ({
      say: "Doors\n\n- Oak.",
      meanwhile: async () => {
        seen = Math.max(seen, (open += 1));
        await new Promise((r) => setTimeout(r, 700));
        open -= 1;
      },
    });
    const l = await run({ at_once }, slow, 3);
    await l.pipe("/memory sync\n");
    assert.equal(seen, most, `at_once ${at_once}`);
  }
  const late = await run({ lease_seconds: 1 }, () => ({
    say: "Doors\n\n- Oak.",
    meanwhile: () => new Promise((r) => setTimeout(r, 4000)),
  }));
  assert.match((await late.pipe("/memory sync\n")).out, /0 chats read/);
  for (const [retry_seconds, reads] of [
    [600, 1],
    [0, 2],
  ]) {
    const l = await run({ retry_seconds, write_retry_seconds: 600 }, () => ({ status: 400 }), 1);
    for (let k = 1; k <= 2; k += 1) {
      await l.pipe("hello\n");
      await until(() => l.reads().length >= Math.min(k, reads), "the read");
      await new Promise((r) => setTimeout(r, 1000));
    }
    assert.equal(l.reads().length, reads, `retry_seconds ${retry_seconds}`);
  }
  const few = await run({ all_tokens: 10 }, () => "Doors\n\n- Oak.");
  await few.pipe("/memory sync\n");
  assert.equal(few.writes()[0].body.messages[1].content.match(/^## /gmu).length, 1);
});

test("a bank is asked about the last turns, cut short, and tells as much as fits", async (t) => {
  const e = await far(t, ({ body }) => ({
    data: (body.input ?? []).map((text, index) => ({
      index,
      embedding: /window/u.test(text) ? [0, 1, 0] : [1, 0, 0],
    })),
  }));
  const config = (bank) => ({
    memory: { kind: "bank" },
    bank: { embed: "ollama/m", auto_retain: false, ...bank },
    providers: { ollama: { url: e.url } },
  });
  const l = await mind(t, config({ turns: 2, longest: 30 }));
  await l.pipe("/memory add Green doors open inward\n/memory add Green doors have brass knobs\n");
  const before = e.asked.length;
  await l.pipe(`green doors ${"long ".repeat(50)}end\n`);
  const query = e.asked.slice(before).find((a) => a.body.input[0].includes("long"));
  assert.ok(query.body.input[0].length <= 100, query.body.input[0]);
  assert.equal(l.first(0).match(/Green doors/gu).length >= 2, true, l.first(0));
  l.set(config({ tokens: 20 }));
  await l.pipe("green doors?\n");
  assert.equal(l.first(1).match(/brass|inward/gu).length, 1, l.first(1));
  for (const [min_match, found] of [
    [0.5, true],
    [1.5, false],
  ]) {
    l.set(config({ min_match }));
    await l.pipe("an entirely unrelated matter\n");
    assert.equal(/Green doors/u.test(l.chats().at(-1).body.messages.at(-1).content), found);
  }
});

test("llm_mode none asks no model about what is kept, and sharpshooter names the decisions", async (t) => {
  const asks = (l) =>
    l.asked.filter((a) => /You draw lasting facts/u.test(a.body.messages[0].content));
  for (const [llm_mode, drawn] of [
    ["online", 1],
    ["none", 0],
  ]) {
    const l = await mind(t, { memory: { kind: "bank" }, bank: { every: 1, llm_mode } });
    await l.pipe("use the blue engine\n");
    await until(
      () => banks(l).length && rows(l, "SELECT 1 FROM memo WHERE kind='talk'").length,
      "the talk",
    );
    await new Promise((r) => setTimeout(r, 1000));
    assert.equal(asks(l).length, drawn, llm_mode);
    const sync = await l.pipe("/memory sync\n");
    assert.match(sync.out, drawn ? /put together/ : /llm_mode is none/);
  }
  const l = await mind(t, { memory: { backend: "sharpshooter" }, decisions: { minutes: 0 } });
  await l.pipe("we will use Postgres for all of it\n");
  await until(
    () => l.asked.some((a) => /You read one message/u.test(a.body.messages[0].content)),
    "the hearing",
  );
});

test("Hindsight is not waited for longer than each request is given", async (t) => {
  const waited = {};
  const h = createServer((req, res) => {
    req.resume();
    const said = () => res.writeHead(200, { "content-type": "application/json" }).end("{}");
    const slow = /\/(recall|reflect|stats)$|POST .*\/memories$/u.exec(`${req.method} ${req.url}`);
    if (!slow) return said();
    const from = Date.now();
    const timer = setTimeout(said, 8000);
    res.on("close", () => {
      clearTimeout(timer);
      waited[req.url.split("/").at(-1)] ??= Math.round((Date.now() - from) / 1000);
    });
  }).listen(0, "127.0.0.1");
  await once(h, "listening");
  t.after(() => {
    h.closeAllConnections();
    h.close();
  });
  const hindsight = {
    server: `http://127.0.0.1:${h.address().port}`,
    every: 1,
    recall_ms: 1000,
    request_ms: 2000,
    retain_ms: 3000,
    reflect_ms: 4000,
  };
  const l = await mind(t, { memory: { kind: "hindsight" }, hindsight }, calling([]));
  const r = await l.pipe("which door?\n/memory about doors\n/memory stats\n");
  assert.match(r.out, /nothing remembered/, r.out);
  await until(() => Object.keys(waited).length === 4, "the four");
  assert.deepEqual(waited, { recall: 1, stats: 2, memories: 3, reflect: 4 });
  const seeded = await far(t, () => ({ items: [] }));
  l.set({ memory: { kind: "hindsight" }, hindsight: { server: seeded.url, model_tokens: 999 } });
  await l.pipe("/memory models seed\n");
  const made = seeded.asked.filter((x) => x.method === "POST" && x.path.endsWith("/mental-models"));
  assert.ok(made.length > 0);
  assert.equal(made[0].body.max_tokens, 999);
});

test("after summing up, what is searched for takes as many turns as set", async (t) => {
  const h = await far(t, ({ path, body }) => {
    if (path.endsWith("/embeddings"))
      return { data: body.input.map((_, index) => ({ index, embedding: [1, 0, 0] })) };
    return {};
  });
  const compaction = { keep_recent_tokens: 1, method_order: ["soft"] };
  for (const kind of ["hindsight", "bank"]) {
    for (const turns of [0, 2]) {
      const l = await mind(t, {
        compaction,
        memory: { kind },
        hindsight: { server: h.url, turns, auto_retain: false },
        bank: { turns, embed: "ollama/m", auto_retain: false },
        providers: { ollama: { url: h.url } },
      });
      if (kind === "bank") await l.pipe("/memory add doors\n");
      const before = h.asked.length;
      await l.pipe("alpha door\nbeta door\n/compact\ngamma door\n");
      const asked = h.asked
        .slice(before)
        .map((a) => a.body?.query ?? a.body?.input?.[0])
        .filter((q) => q?.includes("gamma"));
      assert.equal(asked[0]?.includes("beta door"), turns === 2, `${kind} ${turns} ${asked}`);
    }
  }
});

test("a server of one's own with a key does the memory's words and its meanings", async (t) => {
  const e = await far(t, ({ path, body }) => {
    if (path.endsWith("/embeddings"))
      return { data: body.input.map((_, index) => ({ index, embedding: [1, 0, 0] })) };
    return { choices: [{ message: { role: "assistant", content: "- Oak was chosen." } }] };
  });
  const l = await mind(t, {
    memory: { kind: "bank", worker: "own/words" },
    bank: { every: 1, embed: "own/meanings" },
    providers: { own: { url: e.url, key_env: "AGENT_API_KEY" } },
  });
  await l.pipe("use oak\n");
  await until(
    () => banks(l).length && rows(l, "SELECT 1 FROM memo WHERE store='fact'").length,
    "a fact",
  );
  const models = e.asked.map((a) => a.body.model);
  assert.ok(models.includes("words") && models.includes("meanings"), models.join());
  assert.ok(e.asked.every((a) => /^Bearer .+/u.test(a.auth)));
});

test("a memory that could not be written is left for write_retry_seconds", async (t) => {
  for (const [write_retry_seconds, writes] of [
    [600, 1],
    [0, 2],
  ]) {
    const l = await mind(
      t,
      { memory: { kind: "digest" }, digest: { write_retry_seconds } },
      (s) => {
        if (s.startsWith("You read a finished talk")) return "Doors\n\n- Oak.";
        return s.startsWith("You keep the long memory") ? "sorry" : undefined;
      },
    );
    await l.pipe("a door\n");
    age(l, l.state()[0], 13);
    const asked = () =>
      l.asked.filter((a) => /You keep the long memory/u.test(a.body.messages[0].content));
    for (let k = 1; k <= 2; k += 1) {
      await l.pipe("hello\n");
      await until(() => asked().length >= Math.min(k, writes), "the write");
      await new Promise((r) => setTimeout(r, 1500));
    }
    assert.equal(asked().length, writes, `write_retry_seconds ${write_retry_seconds}`);
  }
});
