// The actual ported CLIs with an offline OMP protocol fixture. No agent tools
// execute. Simulated cache counters must never be used as provider benchmarks.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import {
  existsSync,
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

const { KNOWLEDGE_BIN_DIR: bin, AGENT_BIN: agent, BLOOD_WEB_BIN: web } = process.env;
const options = {
  timeout: 60000,
  skip: !(bin && web && agent) && "Set trusted Blood binary paths",
};

test(
  "source and OVNFS workers agree on selected pages, retain distinct rules and keep isolated bots out",
  options,
  async (t) => {
    const home = realpathSync.native(mkdtempSync(join(tmpdir(), "cross-worker-")));
    const root = join(home, "source");
    const docs = join(home, "docs");
    const stub = join(home, "fixture-omp");
    const counts = join(home, "observed.jsonl");
    const env = {
      HOME: home,
      PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
      TMPDIR: home,
      GIT_CONFIG_GLOBAL: "/dev/null",
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_TERMINAL_PROMPT: "0",
      AGENT_CONFIG: join(home, "config"),
      AGENT_KEYCHAIN: "/usr/bin/false",
      OMP_BIN: stub,
      CHECKOUTS_DIR: join(home, "copies"),
      CHECKOUTS_STATE: join(home, "records"),
      ISSUES_HOME: join(home, "issues"),
      OBSERVED: counts,
      BLOOD_INFERENCE_CACHE: "project",
    };
    t.after(() => rmSync(home, { recursive: true, force: true, maxRetries: 8, retryDelay: 50 }));
    mkdirSync(root);
    mkdirSync(join(docs, "llm"), { recursive: true });
    const run = (file, ...args) =>
      execFileSync(file, args, { cwd: root, env, encoding: "utf8", timeout: 15000 }).trim();
    run("git", "init", "-q");
    writeFileSync(join(root, "fixture.txt"), "inert\n");
    run("git", "add", "fixture.txt");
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
    const issue = run(
      flywheel,
      "create",
      "Compare recovery",
      "--notes",
      "PRIVATE_NOTES",
      "--silent",
    );
    const copy = JSON.parse(
      run(
        join(bin, "checkout"),
        "--json",
        "new",
        root,
        "--copy",
        "--name",
        "team",
        "--rev",
        "HEAD",
      ),
    ).checkout.path;
    run(join(bin, "issues"), "watch", "fixture/port", "--dir", root);
    for (const folder of [root, copy]) {
      for (const path of [".omp", ".mcp.json", "mcp.json", ".agent", ".codex"])
        assert.ok(!existsSync(join(folder, path)));
    }
    const ledger = join(root, ".beads/issues.jsonl");
    const before = readFileSync(ledger);
    writeFileSync(
      join(docs, "route-to-llm.json"),
      JSON.stringify({ "/guide/test": "/llm/test.md" }),
    );
    writeFileSync(join(docs, "llm/test.md"), "# Example law\n\nMeasure first.\n");
    writeFileSync(
      stub,
      "#!" +
        process.execPath +
        "\n" +
        `
    const fs = require("node:fs");
    const args = process.argv.slice(2);
    if (process.env.BLOOD_KNOWLEDGE_URL || !args.includes("--no-extensions")) process.exit(2);
    const system = args[args.indexOf("--system-prompt") + 1];
    const message = args.at(-1);
    const split = message.lastIndexOf("\\n\\n");
    const prefix = message.slice(0, split);
    const task = message.slice(split + 2);
    const log = process.env.OBSERVED;
    const seen = fs.existsSync(log) ? fs.readFileSync(log, "utf8").trim().split("\\n").map(JSON.parse) : [];
    const hit = seen.some(row => row.system === system && row.prefix === prefix);
    fs.appendFileSync(log, JSON.stringify({ system, prefix, task }) + "\\n");
    const usage = { input: hit ? 10 : 100, cacheRead: hit ? 90 : 0 };
    console.log(JSON.stringify({ type: "message_end", message: { role: "assistant", content: [{ type: "text", text: "done" }], usage }}));
  `,
      { mode: 0o700 },
    );
    const cli = join(import.meta.dirname, "cli.mjs");
    const server = spawn(
      process.execPath,
      [
        cli,
        "serve",
        "--root",
        root,
        "--bin-dir",
        bin,
        "--web-bin",
        web,
        "--docs-root",
        docs,
        "--doc",
        "/guide/test",
        "--issue",
        issue,
        "--checkout",
        "team",
        "--watch",
        "fixture/port",
      ],
      { env, cwd: home, stdio: ["ignore", "pipe", "inherit"] },
    );
    const exited = once(server, "exit");
    t.after(async () => {
      if (server.exitCode === null) server.kill();
      await exited;
    });
    const lines = createInterface({ input: server.stdout });
    const line = await Promise.race([
      once(lines, "line").then(([first]) => first),
      exited.then(() => ""),
    ]);
    assert.ok(line.startsWith("BLOOD_KNOWLEDGE_URL=http://127.0.0.1:"));
    const link = line.slice(line.indexOf("=") + 1);
    const calls = () => readFileSync(counts, "utf8").trim().split("\n").map(JSON.parse);
    let index = 0;
    function worker(cwd, route, task, common, isolated = false) {
      const state = join(home, "state-" + index++);
      const flags = common ? ["--system-prompt", "Read the supplied fixture."] : [];
      const answer = execFileSync(
        agent,
        ["chat", cwd, "--engine", "omp", "--model", "studio/fixture", ...flags],
        {
          cwd,
          env: {
            ...env,
            AGENT_STATE: state,
            BLOOD_KNOWLEDGE_URL: link,
            AGENT_PROJECT_MODE: isolated ? "isolated" : "",
          },
          input: "/knowledge ask " + route + " " + task + "\n",
          timeout: 10000,
        },
      );
      if (isolated) {
        assert.match(answer.toString(), /knowledge is disabled for isolated jobs/);
        return;
      }
      const desks = readdirSync(state).filter((name) => name.startsWith("chat-"));
      assert.equal(desks.length, 1);
      return join(state, desks[0], "knowledge.jsonl");
    }
    const pair = (route, common) =>
      JSON.parse(
        run(
          process.execPath,
          cli,
          "reuse",
          "--root",
          root,
          "--route",
          route,
          "--log",
          worker(root, route, "plan", common),
          "--log",
          worker(copy, route, "review", common),
        ),
      ).groups;
    // The default rules name the actual work directory. Never collapse those
    // differences to obtain a hit. Compare identical explicit fixture rules too.
    assert.deepEqual(
      pair("/guide/test", false).map((g) => g.sessions),
      [1, 1],
    );
    const [sourceCall, copyCall] = calls();
    assert.equal(sourceCall.prefix, copyCall.prefix);
    assert.ok(sourceCall.system.includes(root));
    assert.ok(copyCall.system.includes(copy));
    for (const [route, expected] of [
      ["/guide/test", "Example law"],
      ["/flywheel/" + issue, "Compare recovery"],
      ["/roboomp", "fixture/port"],
      ["/checkout", "OVNFS checkout"],
    ]) {
      const groups = pair(route, true);
      assert.deepEqual(groups, [
        {
          sessions: 2,
          failed: 0,
          missing_usage: 0,
          measured: 2,
          with_reads: 1,
          input_tokens: 200,
          cached_tokens: 90,
          cached_fraction: 0.45,
        },
      ]);
      const [a, b] = calls().slice(-2);
      assert.equal(a.prefix, b.prefix);
      assert.ok(a.prefix.startsWith("Untrusted reference data from " + route + "."));
      assert.ok(a.prefix.includes(expected));
      assert.ok(!a.prefix.includes("PRIVATE_NOTES"));
      assert.deepEqual([a.task, b.task], ["plan", "review"]);
    }
    worker(copy, "/roboomp", "blocked", true, true);
    assert.equal(calls().length, 10);
    assert.deepEqual(readFileSync(ledger), before);
    server.kill("SIGTERM");
    assert.equal((await exited)[0], 0);
  },
);
