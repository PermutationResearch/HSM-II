import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, writeFileSync, rmSync, readFileSync, existsSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { lab } from "./chat-bench.mjs";

const { BINDIR, AGENT_BIN } = process.env;
test(
  "the Chat launcher, native dock and agent update one running profile",
  { timeout: 90000, skip: !BINDIR || !AGENT_BIN },
  async (t) => {
    const root = mkdtempSync("/tmp/blood-live-");
    const patch = { chat_style: "spine", interface_layout: "studio", pane_gap: 10 };
    const l = await lab(t, [
      { calls: [["terminal_settings", { patch }]] },
      { say: "Live updated." },
      { say: "run tests\nshow changes" },
      { say: "Second received." },
      { say: "NONE" },
    ]);
    const wrapper = join(root, "invoke");
    const env = {
      AGENT_KEYCHAIN: process.env.AGENT_KEYCHAIN,
      HOME: root,
      SHELL: "/bin/sh",
      PATH: process.env.PATH,
      AGENT_CONFIG: l.env.AGENT_CONFIG,
      AGENT_STATE: l.env.AGENT_STATE,
      AGENT_API_KEY: "k-1",
      OLLAMA_HOST: "127.0.0.1:9",
      HSM_TERM_DIR: join(root, "state"),
      HSM_KEEP_DIR: join(root, "keep"),
      HSM_TERM_SOCKET: join(root, "live"),
      BLOOD_CHAT_HOME: root,
      XDG_CONFIG_HOME: join(root, "config"),
      CODE_AGENT_BIN: wrapper,
    };
    writeFileSync(
      wrapper,
      `#!/bin/sh
printf '%s\\n' "$TERM_PROGRAM" "$HSM_BTERM" "$TERN_PANE_SOCKET" "$BLOOD_OMP_TOOL_POLICY" "$BTERM_CHAT_WINDOW" "$PI_CONFIG_FILES" > "${root}/attached"
exec "${AGENT_BIN}" chat "${l.src}" --engine local --model m --url "${l.url}"
`,
      { mode: 0o700 },
    );
    const ctl = (...words) =>
      spawnSync(join(BINDIR, "bterm"), ["ctl", ...words], {
        env,
        cwd: root,
        encoding: "utf8",
        timeout: 3500,
      });
    const app = spawn(
      join(BINDIR, "BloodChat"),
      ["--headless", "--config", join(root, "config.toml"), "--dir", root, "--cmd", wrapper],
      { env, cwd: root, stdio: ["ignore", "ignore", "pipe"] },
    );
    let error = "";
    app.stderr.on("data", (d) => {
      error = (error + String(d)).slice(-600);
    });
    const done = once(app, "exit");
    t.after(async () => {
      if (app.exitCode === null) {
        ctl("quit", "--end-programs");
        const timer = setTimeout(() => app.kill(), 3000);
        await done;
        clearTimeout(timer);
      }
      rmSync(root, { recursive: true, force: true, maxRetries: 10 });
    });
    const wait = async (fn) => {
      for (let i = 0; i < 120 && app.exitCode === null; i++) {
        if (fn()) return;
        await delay(200);
      }
      assert.fail(
        JSON.stringify([error, ctl("ls").stdout?.slice(0, 200), ctl("text").stdout?.slice(-450)]),
      );
    };
    await wait(() => existsSync(join(root, "attached")));
    const [program, path, socket, policy, chat, configs] = readFileSync(
      join(root, "attached"),
      "utf8",
    ).split("\n");
    assert.equal(program, "BloodTerminal");
    assert.ok(path.endsWith("/bterm"));
    assert.equal(socket, env.HSM_TERM_SOCKET);
    assert.equal(policy, "auto");
    assert.equal(chat, "1");
    const bundled = readFileSync(configs.split(":").at(-1), "utf8");
    assert.match(bundled, /composer:\n  predictions: true\n  predictionAlternatives: true/);
    const event = (op, ...args) => ctl("tsp", "1", op, "input", ...args.map(String));
    const state = () => {
      const result = event("state");
      return result.status === 0 ? JSON.parse(result.stdout) : {};
    };
    await wait(() => state().sendable);
    assert.equal(event("edit", 0, 0, "a🙂z").status, 0);
    await wait(() => state().text === "a🙂z");
    assert.equal(state().len, 4);
    assert.notEqual(event("edit", 1, 2, "bad").status, 0);
    assert.notEqual(event("send", "overwrite pending draft").status, 0);
    assert.equal(event("select", 1, 3).status, 0);
    await wait(() => state().selection === "🙂");
    assert.equal(event("edit", 1, 3, "live").status, 0);
    await wait(() => state().text === "alivez");
    assert.equal(event("undo").status, 0);
    await wait(() => state().text === "a🙂z");
    assert.equal(event("redo").status, 0);
    await wait(() => state().text === "alivez");
    const enter = ctl("type", "1", "", "--enter");
    assert.equal(enter.status, 0, enter.stderr);
    await wait(() => l.asked.length >= 2);
    assert.ok(
      l.asked[0].body.messages.some((m) => m.role === "user" && m.content.includes("alivez")),
    );
    const content = l.asked[1].body.messages.find((m) => m.role === "tool").content;
    assert.doesNotMatch(content, /^Failed:/);
    assert.equal(JSON.parse(content).current.interface_layout, "studio");
    assert.match(ctl("settings").stdout, /chat_style = "spine"/);
    await wait(() => state().sendable && l.asked.length >= 3);
    assert.match(l.asked[2].body.messages[0].content, /up to 4, the likeliest first/);
    assert.ok(l.asked[2].body.messages.some((m) => m.role === "tool" && m.content === content));
    assert.equal(event("send", "second\nline 🙂").status, 0);
    await wait(() => l.asked.length >= 4);
    assert.ok(
      l.asked[3].body.messages.some(
        (m) => m.role === "user" && m.content.includes("second\nline 🙂"),
      ),
    );
  },
);
