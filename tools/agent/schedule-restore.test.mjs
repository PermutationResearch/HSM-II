import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { join } from "node:path";
import { setTimeout as wait } from "node:timers/promises";

test(
  "Chat launch restores a timed check without opening another Lua console",
  {
    skip: !process.env.BINDIR || !process.env.AGENT_BIN,
    timeout: 60000,
  },
  async (t) => {
    const home = mkdtempSync("/private/tmp/blood-timer-");
    const env = {
      HOME: home,
      PATH: process.env.PATH,
      SHELL: "/bin/sh",
      CODE_AGENT_BIN: process.env.AGENT_BIN,
      HSM_TERM_SOCKET: join(home, "socket"),
      HSM_TERM_DIR: join(home, "term"),
      HSM_KEEP_DIR: join(home, "keep"),
    };
    const ctl = (...args) =>
      spawnSync(join(process.env.BINDIR, "bterm"), ["ctl", ...args], {
        env,
        cwd: home,
        encoding: "utf8",
        timeout: 10000,
      });
    let proc, done;
    async function stop() {
      if (proc?.exitCode === null) {
        ctl("quit", "--end-programs");
        const killer = setTimeout(() => proc.kill(), 3000);
        await done;
        clearTimeout(killer);
      }
    }
    t.after(async () => {
      await stop();
      rmSync(home, { recursive: true, force: true, maxRetries: 6 });
    });
    async function start() {
      proc = spawn(
        join(process.env.BINDIR, "BloodChat"),
        ["--headless", "--config", join(home, "local.toml")],
        { env, cwd: home, stdio: "ignore" },
      );
      done = once(proc, "exit");
      for (let i = 0; i < 100; i++) {
        if (ctl("ls").status === 0) return;
        await wait(100);
      }
      assert.fail("Chat socket never opened");
    }
    await start();
    const result = ctl(
      "lua",
      "restore",
      'return tern.carly.schedule({title="Restart",when="in 7s",check=[[return function(ev,cx,state) if ev.ev=="time" then return false end end]]})',
    );
    assert.equal(result.status, 0, result.stderr);
    const dir = join(home, ".local/state/bterm/schedules");
    assert.ok(existsSync(dir));
    const profile = join(dir, readdirSync(dir)[0]);
    const journal = join(
      profile,
      readdirSync(profile).find((p) => p.endsWith(".json")),
    );
    const state = () => JSON.parse(readFileSync(journal)).tasks[0];
    await stop();
    await wait(1500);
    assert.ok(!state().done);
    await start();
    for (let i = 0; i < 120 && !state().done; i++) await wait(150);
    assert.ok(state().done);
    assert.equal(state().runs.at(-1).outcome, "quiet");
    assert.ok(state().runs.length >= 2);
  },
);
