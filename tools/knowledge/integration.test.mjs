import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { readPage } from "./server.mjs";
import { routePath } from "./snapshot.mjs";
import { typing } from "../agent/chat-bench.mjs";

const bin = process.env.KNOWLEDGE_BIN_DIR;
const web = process.env.BLOOD_WEB_BIN;
const agent = process.env.AGENT_BIN;
const integration = {
  timeout: 60000,
  skip: !(bin && web && agent) && "Set KNOWLEDGE_BIN_DIR, AGENT_BIN and BLOOD_WEB_BIN",
};

test("only canonical pages and loopback snapshots can be read", async () => {
  for (const route of [
    "/../foo",
    "//guide",
    "/guide/%2e%2e",
    "/guide/../index",
    "/guide?x",
    "/guide#foo",
    "/guide\\escape",
    "/flywheel/a.md",
  ]) {
    assert.throws(() => routePath(route));
  }
  for (const url of [
    "https://example.invalid",
    "http://127.0.0.1:1/",
    "http://127.0.0.1:2@other.invalid/" + "a".repeat(32),
  ]) {
    await assert.rejects(readPage(url, "/"), /BLOOD_KNOWLEDGE_URL/);
  }
});

test(
  "one real server answers the selected project, watched clone, copy and OMP",
  integration,
  async (t) => {
    const home = realpathSync.native(mkdtempSync(join(tmpdir(), "knowledge-flow-")));
    const root = join(home, "fixture");
    const docs = join(home, "docs");
    const temp = join(home, "temporary");
    const local = join(home, "local bin");
    const env = {
      HOME: home,
      PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
      TMPDIR: temp,
      CHECKOUTS_DIR: join(home, "copies"),
      CHECKOUTS_STATE: join(home, "records"),
      ISSUES_HOME: join(home, "issues"),
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_CONFIG_GLOBAL: "/dev/null",
      GIT_TERMINAL_PROMPT: "0",
      AGENT_KEYCHAIN: "/usr/bin/false",
      OMP_BIN: "/usr/bin/false",
      AGENT_CONFIG: join(home, "config"),
      AGENT_STATE: join(home, "sessions"),
    };
    t.after(() => rmSync(home, { recursive: true, force: true, maxRetries: 8, retryDelay: 50 }));
    for (const dir of [join(docs, "llm"), join(root, "src"), temp])
      mkdirSync(dir, { recursive: true });
    const run = (exe, ...args) =>
      execFileSync(exe, args, { env, cwd: root, encoding: "utf8", timeout: 20000 });
    run(process.execPath, join(import.meta.dirname, "install.mjs"), local);
    const helper = join(local, "blood-knowledge");
    run("git", "init", "-q");
    // No repository extensions, MCP config or tools. The only tracked file is inert.
    writeFileSync(join(root, "src", "fixture"), "original\n");
    run("git", "add", "src/fixture");
    run(
      "git",
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=test@example.invalid",
      "commit",
      "-qm",
      "fixture",
    );
    const flywheel = join(bin, "flywheel");
    run(flywheel, "init", "--prefix", "fx");
    const id = run(
      flywheel,
      "create",
      "Verify local restoration",
      "--notes",
      "hidden notes",
      "--silent",
    ).trim();
    const hidden = run(flywheel, "create", "unselected issue", "--silent").trim();
    const copy = JSON.parse(
      run(
        join(bin, "checkout"),
        "--json",
        "new",
        root,
        "--copy",
        "--name",
        "work",
        "--rev",
        "HEAD",
      ),
    ).checkout.path;
    run(join(bin, "issues"), "watch", "fixture/port", "--dir", root);
    const ledger = join(root, ".beads", "issues.jsonl");
    const before = readFileSync(ledger);
    const md = "# Recovery law\n\nOnly retry after validation.\n\n<script>throw 1</script>\n";
    writeFileSync(
      join(docs, "route-to-llm.json"),
      JSON.stringify({ "/guide/law": "/llm/law.md", "/guide/private": "/llm/hidden.md" }),
    );
    writeFileSync(join(docs, "llm/law.md"), md);
    writeFileSync(join(docs, "llm/hidden.md"), "hidden docs");

    const report = join(home, "report.json");
    writeFileSync(
      report,
      JSON.stringify([
        {
          skill: "retry-write",
          digest: "a".repeat(64),
          status: "promoted",
          generation: 3,
          counterexamples: ["private-trace"],
          action: "request_rerun",
          confidence: 0.5,
        },
      ]),
    );
    const child = spawn(
      helper,
      [
        "serve",
        "--root",
        root,
        "--bin-dir",
        bin,
        "--docs-root",
        docs,
        "--doc",
        "/guide/law",
        "--skill-report",
        report,
        "--skill",
        "retry-write",
        "--issue",
        id,
        "--watch",
        "fixture/port",
        "--checkout",
        "work",
        "--web-bin",
        web,
      ],
      { env: { ...env, BLOOD_WEB_PUBLIC: "1" }, cwd: home, stdio: ["ignore", "pipe", "inherit"] },
    );
    const exited = once(child, "exit");
    t.after(async () => {
      if (child.exitCode === null) child.kill();
      await exited;
    });
    const lines = createInterface({ input: child.stdout });
    const line = await Promise.race([
      once(lines, "line").then(([line]) => line),
      exited.then(() => ""),
    ]);
    assert.match(line, /^BLOOD_KNOWLEDGE_URL=http:\/\/127\.0\.0\.1:\d+\/[0-9a-f]{32}\/$/);
    assert.ok(!readdirSync(temp).some((name) => name.startsWith("blood-knowledge-")));
    const base = line.split("=")[1];
    env.BLOOD_KNOWLEDGE_URL = base;
    // Default to the in-process Blood reader. Opt into the baseline explicitly.
    if (process.env.KNOWLEDGE_LEGACY === "1") env.BLOOD_KNOWLEDGE_BIN = helper;
    const get = (path) =>
      fetch(base + path, { redirect: "error", signal: AbortSignal.timeout(4000) });
    const html = await (await get("guide/law")).text();
    assert.match(html, /Recovery law/);
    assert.doesNotMatch(html, /<script>/);
    assert.equal((await readPage(base, root, "/guide/law")).toString(), md);
    assert.equal((await get("guide/private")).status, 404);
    assert.equal((await get("flywheel/" + hidden)).status, 404);
    if (process.env.KNOWLEDGE_BENCH === "1") {
      // Measure process startup separately from the same scoped, verified read.
      const route = "/flywheel/" + id;
      const expected = (await readPage(base, root, route)).toString();
      for (const [name, count, read] of [
        ["warm readPage", 100, () => readPage(base, root, route)],
        ["helper CLI", 25, () => run(helper, "read", "--route", route)],
        ["agent CLI", 25, () => run(agent, "knowledge", route)],
      ]) {
        const times = [];
        for (let n = -2; n < count; n++) {
          const start = performance.now();
          const page = await read();
          const elapsed = performance.now() - start;
          assert.equal(page.toString(), expected);
          if (n >= 0) times.push(elapsed);
        }
        times.sort((a, b) => a - b);
        const percentile = (p) => times[Math.ceil(p * count) - 1].toFixed(2);
        t.diagnostic(
          name +
            " " +
            Buffer.byteLength(expected) +
            " bytes n=" +
            count +
            " p50=" +
            percentile(0.5) +
            "ms p95=" +
            percentile(0.95) +
            "ms",
        );
      }
    }
    const index = await (await get("llms.txt")).text();
    assert.equal(index, run(helper, "read"));
    assert.equal(index, run(agent, "knowledge"));
    for (const route of [
      "/checkout",
      "/roboomp",
      "/skills/retry-write",
      "/guide/law",
      "/flywheel/" + id,
    ]) {
      assert.ok(index.includes(route));
      const page = run(helper, "read", "--dir", join(copy, "src"), "--route", route);
      assert.equal(run(agent, "knowledge", route), page);
      assert.doesNotMatch(page, /hidden notes|hidden docs|unselected issue|private-trace/);
      assert.ok(!page.includes(home));
    }
    assert.match(run(agent, "knowledge", "/skills/retry-write"), /Counterexamples 1/);
    assert.match(run(agent, "knowledge", "/roboomp"), /fixture\/port/);
    assert.match(run(agent, "knowledge", "/checkout"), /work/);
    const nested = join(root, "nested");
    mkdirSync(join(nested, ".git"), { recursive: true });
    for (const dir of [home, nested])
      await assert.rejects(readPage(base, dir), /different project/);
    const fail = spawnSync(agent, ["knowledge"], {
      env: { ...env, AGENT_PROJECT_MODE: "isolated" },
      cwd: root,
    });
    assert.notEqual(fail.status, 0);
    writeFileSync(join(docs, "llm/law.md"), "new version");
    assert.equal(run(agent, "knowledge", "/guide/law"), md);

    const ui = await typing(
      t,
      {
        src: copy,
        env: { ...env, TERM_PROGRAM: "BloodTerminal", BTERM_OMP_HOME: "1", BTERM_OMP_TSP: "1" },
      },
      "chat",
      "--engine",
      "omp",
      "--model",
      "studio/fixture",
    );
    await ui.see(/Press Enter to begin/);
    ui.type("\r");
    await ui.see(/omp · Blood \| providers \|/);
    ui.type("\t");
    await ui.see(/"k":"editor"/);
    ui.type("/knowledge /flywheel/" + id + "\r");
    await ui.see(/"kind":"knowledge".*Verify local restoration/);
    assert.doesNotMatch(ui.all(), /\x1b_tsp;x;/);
    ui.type("unsent local draft");
    await ui.see(/"text":"unsent local draft"/);
    ui.type("\x15/quit\r");
    assert.deepEqual(readFileSync(ledger), before);
    child.kill("SIGTERM");
    assert.equal((await exited)[0], 0);
    assert.ok(!readdirSync(temp).some((name) => name.startsWith("blood-knowledge-")));
  },
);
