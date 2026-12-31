// Exercise the installed OMP runtime and both managed launchers using only
// a disposable profile and a scripted Chat Completions endpoint on loopback.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import "./keychain-bench.mjs";

const { BINDIR, AGENT_BIN, BLOOD_TEST_OMP } = process.env;
test(
  "guarded OMP keeps live tools and can change the running Chat profile",
  { skip: !BINDIR || !AGENT_BIN || !BLOOD_TEST_OMP, timeout: 100000 },
  async (t) => {
    const home = mkdtempSync("/private/tmp/bt-omp-");
    const config = join(home, ".omp/agent");
    const project = join(home, "project");
    mkdirSync(config, { recursive: true });
    mkdirSync(project);
    const calls = [];
    const server = createServer(async (req, res) => {
      if (req.url.endsWith("/models")) return res.end('{"data":[{"id":"fixture"}]}');
      if (!req.url.endsWith("/chat/completions")) return res.writeHead(404).end("{}");
      const body = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
      const names = body.tools?.map((t) => t.function.name) ?? [];
      const name = names.find((k) => k.endsWith("terminal_settings"));
      const called = !calls.some((c) => c.names.length) && name;
      calls.push({ names, result: body.messages.find((m) => m.role === "tool")?.content });
      const data = { id: "probe", object: "chat.completion.chunk", model: "fixture", created: 1 };
      res.writeHead(200, { "content-type": "text/event-stream" });
      const delta = called
        ? {
            role: "assistant",
            tool_calls: [
              {
                index: 0,
                id: "tool_1",
                type: "function",
                function: {
                  name,
                  arguments: JSON.stringify({ patch: { chat_style: "spine", pane_gap: 13 } }),
                },
              },
            ],
          }
        : { role: "assistant", content: "Window updated." };
      for (const payload of [
        { choices: [{ index: 0, delta }] },
        {
          choices: [{ index: 0, delta: {}, finish_reason: called ? "tool_calls" : "stop" }],
          usage: { prompt_tokens: 100, completion_tokens: 12, total_tokens: 112 },
        },
      ]) {
        res.write("data: " + JSON.stringify({ ...data, ...payload }) + "\n\n");
      }
      res.end("data: [DONE]\n\n");
    });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const url = "http://127.0.0.1:" + server.address().port + "/v1";
    writeFileSync(
      join(config, "models.yml"),
      JSON.stringify({
        providers: {
          studio: {
            api: "openai-completions",
            apiKey: "fixture-only",
            baseUrl: url,
            models: [
              {
                id: "fixture",
                name: "Fixture",
                contextWindow: 128000,
                maxTokens: 256,
                compat: {
                  supportsDeveloperRole: false,
                  supportsStore: false,
                  maxTokensField: "max_tokens",
                },
              },
            ],
          },
        },
      }),
    );
    writeFileSync(join(config, "config.yml"), "startup:\n  setupWizard: false\n");
    const env = {
      PATH: process.env.PATH,
      HOME: home,
      CFFIXED_USER_HOME: home,
      LANG: "en_US.UTF-8",
      SHELL: "/bin/sh",
      XDG_CONFIG_HOME: join(home, "config"),
      OMP_SKIP_SETUP: "1",
      BLOOD_CHAT_HOME: home,
      BLOOD_OMP_ENDPOINT: url,
      BLOOD_OMP_MODEL: "studio/fixture",
      AGENT_CONFIG: join(home, "agent-config"),
      AGENT_STATE: join(home, "state"),
      AGENT_KEYCHAIN: process.env.AGENT_KEYCHAIN,
      OLLAMA_HOST: "127.0.0.1:9",
      HSM_TERM_SOCKET: join(home, "live"),
      HSM_KEEP_DIR: join(home, "keep"),
      CODE_AGENT_BIN: AGENT_BIN,
      HSM_TERM_DIR: join(home, "term"),
    };
    const cmd = join(home, "chat");
    writeFileSync(
      cmd,
      `#!/bin/sh
exec "$CODE_AGENT_BIN" chat "${project}" --network local --engine omp --model studio/fixture --say "Change this window to Spine with a pane gap of 13"
`,
      { mode: 0o700 },
    );
    const ctl = (...words) =>
      spawnSync(join(BINDIR, "bterm"), ["ctl", ...words], {
        env,
        cwd: home,
        encoding: "utf8",
        timeout: 3500,
      });
    const app = spawn(
      join(BINDIR, "BloodChat"),
      ["--headless", "--config", join(home, "config.toml"), "--dir", project, "--cmd", cmd],
      { env, cwd: home, stdio: "ignore" },
    );
    const done = once(app, "exit");
    t.after(async () => {
      if (app.exitCode === null) {
        ctl("quit", "--end-programs");
        const timer = setTimeout(() => app.kill(), 3000);
        await done;
        clearTimeout(timer);
      }
      server.closeAllConnections();
      server.close();
      rmSync(home, { recursive: true, force: true, maxRetries: 5 });
    });
    for (let k = 0; k < 240 && !calls.some((c) => c.names.length) && app.exitCode === null; k++)
      await delay(200);
    const active = calls.filter((c) => c.names.length);
    assert.ok(
      active.length,
      "requests=" + calls.length + " " + ctl("text").stdout?.slice(-500) ||
        "No request reached the loopback model",
    );
    for (const tool of [
      "terminal_control",
      "terminal_settings",
      "terminal_lua",
      "canvas_edit",
      "canvas_history",
      "canvas_read",
      "canvas_shot",
    ]) {
      assert.ok(
        active[0].names.some((n) => n.endsWith(tool)),
        "missing " + tool + " in " + active[0].names.join(", "),
      );
    }
    for (let k = 0; k < 120 && !calls.some((c) => c.result); k++) await delay(200);
    assert.match(JSON.stringify(calls.find((c) => c.result)?.result ?? ""), /undo/);
    const settings = ctl("settings").stdout;
    assert.match(settings, /chat_style = "spine"/);
    assert.match(settings, /pane_gap = 13\.0/);
  },
);
