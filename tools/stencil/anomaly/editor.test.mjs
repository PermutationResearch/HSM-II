// Uses a disposable HOME with the signed Blood Terminal.app in Applications.
// Only run this against a test HOME. All model calls go to loopback.
import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { lab } from "./fixtures/chat-bench.mjs";

test(
  "Blood Terminal runs /site and /roam in the active Agent editor",
  {
    skip: !process.env.BLOOD_AGENT_ROAM_TEST || !process.env.BTERM,
    timeout: 210000,
  },
  async (t) => {
    const { spawn, spawnSync } = await import("node:child_process");
    const { setTimeout: delay } = await import("node:timers/promises");
    const { once } = await import("node:events");
    let close = async () => {};
    t.after(() => close());
    const l = await lab(t, [
      { say: "Alpha answer" },
      { say: "Beta answer" },
      { say: "Kept private" },
    ]);
    const env = {
      ...l.env,
      HSM_TERM_SOCKET: join(l.root, "ui.sock"),
      HSM_TERM_DIR: join(l.root, "term"),
      HSM_KEEP_DIR: join(l.root, "keep"),
      AGENT_INSIDE: "1",
      AGENT_OVERLAY: JSON.stringify({
        providers: { studio: { url: l.url, models: ["small", "large"] } },
      }),
    };
    const bin = process.env.BTERM;
    const opts = { env, cwd: l.src, encoding: "utf8", timeout: 6000 };
    const ctl = (...args) => spawnSync(bin, ["ctl", ...args], opts).stdout?.trim() || "";
    const gui = process.env.TEST_GUI === "1";
    const app = spawn(bin, [...(gui ? [] : ["--headless"]), "--cols", "116", "--rows", "38"], {
      ...opts,
      timeout: 0,
      stdio: "ignore",
    });
    close = async () => {
      if (app.exitCode === null) {
        const quit = once(app, "exit");
        ctl("quit");
        await quit;
      }
      const keep = join(bin, "..", "keep");
      const list = spawnSync(keep, ["list", "--json"], opts);
      for (const item of JSON.parse(list.stdout || "[]")) spawnSync(keep, ["end", item.name], opts);
    };
    for (let i = 0; i < 100 && !ctl("ls"); i++) await delay(120);
    const id = ctl(
      "new-tab",
      "--",
      "/usr/bin/env",
      "AGENT_INSIDE=1",
      "AGENT_OVERLAY=" + env.AGENT_OVERLAY,
      process.env.AGENT_BIN,
      "chat",
      l.src,
      "--model",
      "studio/small",
    );
    assert.match(id, /^\d+\.\d+$/);
    const send = (text) => ctl("type", id, text, "--enter");
    async function until(label, check, timeoutMs = 30000) {
      const end = Date.now() + timeoutMs;
      while (Date.now() < end) {
        if (check()) return;
        await delay(100);
      }
      assert.fail("Agent editor did not reach " + label);
    }
    const shot = async (name) => {
      await delay(500);
      if (process.env.TEST_SHOT) ctl("picture", process.env.TEST_SHOT + "-" + name + ".png");
    };
    const turns = () => {
      const file = join(l.env.AGENT_STATE, l.state()[0] ?? "", "turns.jsonl");
      return existsSync(file) ? readFileSync(file, "utf8") : "";
    };
    await until("first model", () => ctl("bar", id).includes("model studio/small"));
    send("first message");
    await until("first reply", () => turns().includes("Alpha answer"));
    await shot("one");
    const page = join(l.env.AGENT_STATE, l.state()[0], "site/index.html");
    send("/site last");
    await until("native /site", () => existsSync(page));
    assert.match(readFileSync(page, "utf8"), /Alpha answer/);
    await delay(400);
    const urls = ctl("browser", "ls");
    assert.ok(urls.includes("site/index.html"), "preview pane missing");
    async function visibleAnswer(text) {
      if (!gui) return;
      let styles, visiblePane;
      await until("WebKit " + text, () => {
        const panes = ctl("browser", "ls")
          .split("\n")
          .filter((line) => line.includes("site/index.html"));
        for (const line of panes) {
          const pane = line.trim().split(/\s+/)[0];
          const body = ctl("browser", "eval", pane, "document.body.innerText");
          if (!body.includes(text)) continue;
          visiblePane = pane;
          styles = ctl(
            "browser",
            "eval",
            pane,
            "getComputedStyle(document.querySelector('header')).display",
          );
          return true;
        }
        return false;
      });
      assert.equal(styles, "flex");
      if (process.env.WEBKIT_PROOF && text === "Beta answer") {
        ctl("browser", "capture", visiblePane, process.env.WEBKIT_PROOF);
        assert.ok(existsSync(process.env.WEBKIT_PROOF));
      }
      console.log("WebKit rendered", text, "with local CSS");
    }
    await visibleAnswer("Alpha answer");
    assert.doesNotMatch(urls, /https?:\/\//);
    await shot("site");
    send("/roam");
    const name = l.state()[0];
    // The first connection unpacks the bundled runtime. Agent allows 110s for open.
    await until(
      "Pi sign-in",
      () => existsSync(join(homedir(), ".local/state/blood-roam/native", name, "session.json")),
      115000,
    );
    await shot("two");
    send("/model studio/large");
    await until("second model", () => ctl("bar", id).includes("model studio/large"));
    send("second message");
    await until("second reply", () => turns().includes("Beta answer"));
    await shot("three");
    send("/site last");
    await until("updated /site", () => readFileSync(page, "utf8").includes("Beta answer"));
    assert.doesNotMatch(readFileSync(page, "utf8"), /Alpha answer/);
    await delay(500);
    await visibleAnswer("Beta answer");
    assert.equal(
      ctl("browser", "ls")
        .split("\n")
        .filter((row) => row.includes("site/index.html")).length,
      1,
    );
    send("/site clear");
    await until("cleared /site", () => !existsSync(page));
    send("/roam history");
    await delay(700);
    await shot("history");
    send("/roam off");
    await delay(700);
    await shot("off");
    send("third message");
    await until("final reply", () => turns().includes("Kept private"));
    await shot("final");
    assert.deepEqual(l.state(), [name]);
    assert.deepEqual(
      l.asked.map((x) => x.body.model),
      ["small", "large", "large"],
    );
    assert.match(JSON.stringify(l.asked[2].body.messages), /Alpha answer/);
    assert.doesNotMatch(JSON.stringify(l.asked), /\/roam|\/site|Pi Roam/);
    send("/quit");
    await delay(500);
  },
);
