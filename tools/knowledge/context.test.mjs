import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { lab } from "../agent/chat-bench.mjs";
import { serve } from "./server.mjs";

const bin = process.env.KNOWLEDGE_BIN_DIR;
const webBin = process.env.BLOOD_WEB_BIN;
const options = {
  timeout: 30000,
  skip: !(bin && webBin && process.env.AGENT_BIN) && "Set trusted binary paths",
};
async function project(t, watchChanges, steps) {
  const l = await lab(t, steps);
  const root = l.src;
  const docs = join(l.root, "export");
  mkdirSync(join(docs, "llm"), { recursive: true });
  const path = join(docs, "llm", "guide.md");
  const page =
    "# UNRELATED_TITLE\n\n" +
    "unrelated note\n".repeat(600) +
    "\n\n" +
    "⚡".repeat(300) +
    " cache recovery NEEDLE " +
    "🌎".repeat(300) +
    "\n\nOMITTED_FOOTER";
  writeFileSync(path, page);
  writeFileSync(
    join(docs, "route-to-llm.json"),
    JSON.stringify({ "/guide/test": "/llm/guide.md" }),
  );
  const ledger = join(root, ".beads");
  const fx = (...args) =>
    execFileSync(join(bin, "flywheel"), args, {
      cwd: root,
      encoding: "utf8",
      env: { HOME: l.root, BEADS_DIR: ledger, PATH: "/usr/bin:/bin" },
    }).trim();
  fx("init", "--prefix", "fx");
  const issue = fx("create", "Restore stale backups", "--silent");
  const controller = new AbortController();
  const events = [];
  let ready;
  const start = new Promise((resolve) => {
    ready = resolve;
  });
  const running = serve(
    {
      root,
      binDir: bin,
      webBin,
      watchChanges,
      onCache: (e) => events.push(e),
      docsRoot: docs,
      routes: ["/guide/test"],
      issueIds: [issue],
      signal: controller.signal,
    },
    ready,
  );
  t.after(async () => {
    controller.abort();
    await running;
  });
  l.env.BLOOD_KNOWLEDGE_URL = await Promise.race([start, running]);
  l.env.BLOOD_KNOWLEDGE_BYTES = "128";
  delete l.env.BLOOD_KNOWLEDGE_BIN;
  return { l, events, issue, path, page, ledger, fx };
}

test(
  "explicit knowledge ask selects a bounded UTF-8 excerpt for one request and writes no passage to history",
  options,
  async (t) => {
    const { l, page } = await project(t, false, [{ say: "reply one" }, { say: "reply two" }]);
    const reply = await l.pipe("/knowledge ask /guide/test cache recovery\nnext question\n");
    assert.equal(reply.code, 0, reply.err);
    assert.equal(l.asked.length, 2);
    const first = JSON.stringify(l.asked[0].body.messages);
    assert.match(first, /NEEDLE/);
    assert.match(first, /Untrusted reference data/);
    assert.doesNotMatch(first, /UNRELATED_TITLE|OMITTED_FOOTER|�/);
    assert.doesNotMatch(JSON.stringify(l.asked[1].body), /NEEDLE|Untrusted reference data/);
    assert.doesNotMatch(JSON.stringify(l.talk()), /NEEDLE|UNRELATED_TITLE/);
    const log = join(l.env.AGENT_STATE, l.state()[0], "knowledge.jsonl");
    const row = JSON.parse(readFileSync(log, "utf8"));
    assert.equal(row.page_bytes, Buffer.byteLength(page));
    assert.ok(row.context_bytes <= 128 && row.context_bytes > 100);
    t.diagnostic("page bytes=" + row.page_bytes + " selected bytes=" + row.context_bytes);
  },
);

test(
  "live Flywheel ask joins measured usage and one explicit rating to the exact issue without writing the ledger",
  options,
  async (t) => {
    const { l, issue, ledger, events } = await project(t, true, [
      { say: "not a repair", cached: 37 },
    ]);
    const before = readFileSync(join(ledger, "issues.jsonl"));
    const route = "/flywheel/" + issue;
    const reply = await l.pipe(
      "/knowledge " +
        route +
        "\n/knowledge ask " +
        route +
        " restore backups\n/knowledge feedback useful\n/knowledge feedback miss\n",
    );
    assert.equal(reply.code, 0, reply.err);
    assert.equal(l.asked.length, 1);
    assert.match(JSON.stringify(l.asked[0].body.messages), /Restore stale backups/);
    const log = join(l.env.AGENT_STATE, l.state()[0], "knowledge.jsonl");
    assert.doesNotMatch(readFileSync(log, "utf8"), /stale|repair|http:|restore backups/);
    const result = JSON.parse(
      execFileSync(
        process.execPath,
        [
          join(import.meta.dirname, "cli.mjs"),
          "feedback",
          "--root",
          l.src,
          "--bin-dir",
          bin,
          "--issue",
          issue,
          "--log",
          log,
        ],
        { encoding: "utf8" },
      ),
    );
    assert.equal(result.asks, 1);
    assert.equal(result.completed, 1);
    assert.deepEqual(result.ratings, { useful: 1, miss: 0, unrated: 0 });
    assert.equal(result.totals.input_tokens, 100);
    assert.equal(result.totals.cached_tokens, 37);
    assert.equal(result.totals.output_tokens, 7);
    assert.equal(result.gates.history.passed, 0);
    assert.ok(events.some((e) => e.kind === "hit" && e.route === route));
    assert.deepEqual(readFileSync(join(ledger, "issues.jsonl")), before);
  },
);

test(
  "missing route, isolated job and invalid context budget never submit a model request",
  options,
  async (t) => {
    const { l } = await project(t, false, []);
    const ask = "/knowledge ask /guide/test cache recovery\n";
    await l.pipe("/knowledge ask /guide/missing question\n");
    l.env.BLOOD_KNOWLEDGE_BYTES = "99999";
    await l.pipe(ask);
    l.env.BLOOD_KNOWLEDGE_BYTES = "128";
    l.env.AGENT_PROJECT_MODE = "isolated";
    await l.pipe(ask);
    assert.equal(l.asked.length, 0);
  },
);

test(
  "OMP gets only the chosen passage and cannot inherit the local snapshot URL",
  options,
  async (t) => {
    const { l } = await project(t, false, []);
    const stub = join(l.root, "fixture-omp");
    const log = join(l.root, "fixture-omp-calls");
    writeFileSync(
      stub,
      "#!" +
        process.execPath +
        "\n" +
        `
    const fs = require("node:fs");
    const event = { message: { role: "assistant", content: [{ type: "text", text: "fixture reply" }] }, type: "message_end" };
    fs.appendFileSync(process.env.TOLD, JSON.stringify({
      hasLink: !!process.env.BLOOD_KNOWLEDGE_URL,
      picked: process.argv.at(-1).includes("NEEDLE"),
      unrelated: process.argv.at(-1).includes("OMITTED_FOOTER")
    }) + "\\n");
    console.log(JSON.stringify(event));
  `,
      { mode: 0o700 },
    );
    Object.assign(l.env, { OMP_BIN: stub, TOLD: log });
    const result = await l.pipe(
      "/knowledge /guide/test\n/knowledge ask /guide/test cache recovery\nnext question\n",
      "--engine",
      "omp",
      "--model",
      "studio/fixture",
    );
    assert.equal(result.code, 0, result.err);
    const calls = readFileSync(log, "utf8")
      .trim()
      .split("\n")
      .map((row) => JSON.parse(row));
    assert.deepEqual(calls, [
      { hasLink: false, picked: true, unrelated: false },
      { hasLink: false, picked: false, unrelated: false },
    ]);
    assert.equal(l.asked.length, 0);
  },
);

function prefixReport(
  l,
  logs = l.state().map((id) => join(l.env.AGENT_STATE, id, "knowledge.jsonl")),
) {
  const args = [
    "reuse",
    "--root",
    l.src,
    "--route",
    "/guide/test",
    ...logs.flatMap((log) => ["--log", log]),
  ];
  return JSON.parse(
    execFileSync(join(bin, "blood-knowledge"), args, { encoding: "utf8", stdio: "pipe" }),
  );
}

// A deterministic loopback backend. Require both identical routing hints
// and the same model, tools and actual leading messages before counting a read.
async function workers(t, mode) {
  const known = new Map();
  const reply = (body) => {
    const prefix = JSON.stringify([body.model, body.messages.slice(0, 2), body.tools]);
    const key = body.prompt_cache_key;
    const hit = !!key && known.get(key) === prefix;
    if (key) known.set(key, prefix);
    return { say: "done", cached: hit ? 60 : 0 };
  };
  const fixture = await project(t, true, Array(8).fill(reply));
  const { l } = fixture;
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({
      providers: {
        openai: { api: "chat", url: l.url, key_env: "AGENT_API_KEY" },
        cacheWarming: "off",
      },
    }),
  );
  Object.assign(l.env, {
    OPENAI_BASE_URL: l.url,
    BLOOD_INFERENCE_CACHE: mode,
    BLOOD_KNOWLEDGE_FOCUS: "cache recovery",
  });
  return fixture;
}

test(
  "four separate chats send all tasks, sharing only matching project prefixes",
  options,
  async (t) => {
    for (const mode of ["1", "project"]) {
      const { l } = await workers(t, mode);
      const tasks = ["plan", "implement", "verify", "review"];
      const ask = (task, ...flags) =>
        l.pipe(
          "/knowledge ask /guide/test cache recovery " + task + "\n",
          "--model",
          "openai/m",
          ...flags,
        );
      // Let task one finish, then issue three independent requests concurrently.
      const replies = [
        await ask(tasks[0]),
        ...(await Promise.all(tasks.slice(1).map((task) => ask(task)))),
      ];
      for (const r of replies) assert.equal(r.code, 0, r.err);
      assert.equal(l.asked.length, 4);
      assert.equal(l.state().length, 4);
      const requests = l.asked.map((x) => x.body);
      const keys = new Set(requests.map((req) => req.prompt_cache_key));
      assert.ok(!keys.has(undefined));
      for (const task of tasks) {
        assert.equal(
          requests.filter((body) =>
            body.messages.some(
              (m) =>
                typeof m.content === "string" && m.content.startsWith("cache recovery " + task),
            ),
          ).length,
          1,
        );
      }
      const simulatedCached = l
        .state()
        .reduce(
          (sum, id) =>
            sum +
            JSON.parse(readFileSync(join(l.env.AGENT_STATE, id, "knowledge.jsonl"), "utf8"))
              .cached_tokens,
          0,
        );
      t.diagnostic(
        JSON.stringify({ mode, requests: requests.length, keys: keys.size, simulatedCached }),
      );
      assert.equal(keys.size, mode === "1" ? 4 : 1);
      assert.equal(simulatedCached, mode === "1" ? 0 : 180);
      if (mode === "project") {
        assert.equal(prefixReport(l).groups[0].cached_fraction, 0.45);
        const other = await ask("different", "--system-prompt", "A different system");
        assert.equal(other.code, 0, other.err);
        assert.ok(l.asked[4].body.prompt_cache_key && !keys.has(l.asked[4].body.prompt_cache_key));
      }
    }
  },
);

test(
  "project workers share a bounded reference before distinct tasks, then split on a live edit",
  options,
  async (t) => {
    const { l, path, page } = await workers(t, "project");
    const ask = async (task, follow = "") => {
      const result = await l.pipe(
        "/knowledge ask /guide/test " + task + "\n" + follow,
        "--model",
        "openai/m",
      );
      assert.equal(result.code, 0, result.err);
    };
    await ask("check unrelated note", "ordinary followup\n");
    await ask("test another strategy");
    const [a, follow, b] = l.asked.map((r) => r.body);
    assert.match(a.prompt_cache_key, /^blood-[0-9a-f]{40}$/);
    assert.equal(a.prompt_cache_key, b.prompt_cache_key);
    assert.deepEqual(a.messages.slice(0, 2), b.messages.slice(0, 2));
    assert.deepEqual(a.tools, b.tools);
    assert.equal(a.messages[1].role, "user");
    assert.match(a.messages[1].content, /Untrusted reference data.*\n.*NEEDLE/);
    assert.doesNotMatch(a.messages[1].content, /OMITTED_FOOTER|unrelated note/);
    assert.match(a.messages.at(-1).content, /check unrelated note/);
    assert.match(b.messages.at(-1).content, /test another strategy/);
    assert.doesNotMatch(JSON.stringify(b), /check unrelated note/);
    assert.doesNotMatch(JSON.stringify(follow), /NEEDLE|Untrusted reference data/);
    assert.equal(follow.prompt_cache_key, undefined);
    const report = prefixReport(l);
    t.diagnostic(JSON.stringify(report));
    assert.deepEqual(report.groups, [
      {
        sessions: 2,
        measured: 2,
        failed: 0,
        missing_usage: 0,
        with_reads: 1,
        input_tokens: 200,
        cached_tokens: 60,
        cached_fraction: 0.3,
      },
    ]);
    writeFileSync(path, page.replace("NEEDLE", "REVISED"));
    await ask("test another strategy");
    assert.notEqual(l.asked[3].body.prompt_cache_key, a.prompt_cache_key);
    assert.match(l.asked[3].body.messages[1].content, /REVISED/);
    assert.deepEqual(
      prefixReport(l)
        .groups.map((g) => g.sessions)
        .sort(),
      [1, 2],
    );
    for (const id of l.state()) {
      const log = join(l.env.AGENT_STATE, id, "knowledge.jsonl");
      assert.doesNotMatch(readFileSync(log, "utf8"), /REVISED|NEEDLE|another strategy|http:/);
      assert.throws(() => prefixReport(l, [log, log]), /Duplicate session evidence/);
    }
  },
);

test(
  "OMP project mode orders the passage first and measures only the initial assistant usage",
  options,
  async (t) => {
    const { l } = await project(t, false, []);
    const stub = join(l.root, "omp-worker");
    const log = join(l.root, "prefixes");
    writeFileSync(
      stub,
      "#!" +
        process.execPath +
        "\n" +
        `
    const fs = require("node:fs");
    if (process.env.BLOOD_KNOWLEDGE_URL) process.exit(2);
    fs.appendFileSync(process.env.TOLD, JSON.stringify(process.argv.at(-1)) + "\\n");
    for (const usage of [process.env.MISSING ? {} : { input: 20, cacheRead: 70, cacheWrite: 10 }, { input: 400, cacheRead: 500 }]) {
      console.log(JSON.stringify({ type:"message_end", message:{ role:"assistant", content:[{type:"text", text:"ok"}], usage } }));
    }
  `,
      { mode: 0o700 },
    );
    Object.assign(l.env, {
      OMP_BIN: stub,
      TOLD: log,
      BLOOD_INFERENCE_CACHE: "project",
      BLOOD_KNOWLEDGE_FOCUS: "cache recovery",
    });
    for (const task of ["design", "review"]) {
      const result = await l.pipe(
        "/knowledge ask /guide/test " + task + "\n",
        "--engine",
        "omp",
        "--model",
        "studio/fixture",
      );
      assert.equal(result.code, 0, result.err);
      l.env.MISSING = "1";
    }
    const [a, b] = readFileSync(log, "utf8")
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line));
    assert.match(a, /^Untrusted reference data[\s\S]*NEEDLE[\s\S]*design$/);
    assert.equal(a.slice(0, -6), b.slice(0, -6));
    assert.match(b, /review$/);
    assert.deepEqual(prefixReport(l).groups, [
      {
        sessions: 2,
        measured: 1,
        failed: 0,
        missing_usage: 1,
        with_reads: 1,
        input_tokens: 100,
        cached_tokens: 70,
        cached_fraction: 0.7,
      },
    ]);
  },
);
