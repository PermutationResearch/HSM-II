// Optional integration fixture for the app built with this Look.
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { setTimeout as wait } from "node:timers/promises";
import assert from "node:assert/strict";

export async function pane(t, profile, deviceLink) {
  const root = mkdtempSync("/tmp/br-");
  const bin = process.env.BTERM;
  const keep = join(dirname(bin), "keep");
  const bundled = process.env.BLOOD_ROAM_APP_TEST === "1";
  const env = {
    HOME: root,
    SHELL: "/bin/sh",
    PS1: "$ ",
    PATH: bundled
      ? "/usr/bin:/bin:/usr/sbin:/sbin"
      : dirname(process.execPath) + ":" + process.env.PATH,
    HSM_TERM_DIR: join(root, "term"),
    HSM_KEEP_DIR: join(root, "keep"),
    // Neither the pairing helper nor the live pane should inherit Node hooks
    // or pick up a different adapter from the launching shell.
    ...(bundled && {
      NODE_OPTIONS: "--invalid-roam-preload-option",
      BLOOD_ROAM_NODE: join(root, "missing-node"),
      BLOOD_ROAM_DIR: join(root, "missing-adapter"),
    }),
    ...(!bundled && { BLOOD_ROAM_NODE: process.execPath, BLOOD_ROAM_DIR: import.meta.dirname }),
  };
  const config = join(root, ".config", "blood-roam");
  if (bundled) {
    // Pair using the app itself. Keep the temporary device link off argv.
    const child = spawn(
      join(dirname(bin), "look"),
      ["roam-pair", "review", profile.session, profile.conversation],
      { cwd: root, env },
    );
    const output = child.stdout.toArray();
    const result = once(child, "close");
    child.stdin.end(await deviceLink());
    const [status] = await result;
    assert.equal(status, 0, "bundled pairing failed");
    assert.equal((await output).join("").trim(), "bterm://chat/roam/review");
  } else {
    mkdirSync(config, { recursive: true });
    writeFileSync(join(config, "review.json"), JSON.stringify(profile), { mode: 0o600 });
  }
  const opts = { cwd: root, env, encoding: "utf8", timeout: 5000 };
  const preview = bin === join(import.meta.dirname, "build", "bterm");
  const app = preview
    ? spawn(join(import.meta.dirname, "preview.sh"), ["open", "review"], {
        cwd: root,
        env: { ...env, BLOOD_ROAM_HEADLESS: "1", HSM_ROAM_STATE: root },
        stdio: "ignore",
      })
    : spawn(bin, ["--headless"], { cwd: root, env, stdio: "ignore" });
  const ctl = (...args) => spawnSync(bin, ["ctl", ...args], opts).stdout?.trim();
  t.after(async () => {
    if (app.exitCode === null && !app.signalCode) {
      const stopped = once(app, "exit");
      ctl("quit");
      const timer = setTimeout(() => app.kill("SIGKILL"), 5000);
      await stopped;
      clearTimeout(timer);
    }
    const kept = spawnSync(keep, ["list", "--json"], opts);
    for (const k of JSON.parse(kept.stdout || "[]")) spawnSync(keep, ["end", k.name], opts);
    rmSync(root, { recursive: true, force: true, maxRetries: 3 });
  });
  async function shows(id, expected) {
    let view;
    for (let i = 0; i < 130; i++) {
      view = ctl("view", id);
      if (view?.includes(expected)) return view;
      await wait(70);
    }
    assert.fail(
      "Expected " +
        expected +
        " in pane " +
        id +
        ", got " +
        view +
        " / " +
        ctl("ls") +
        " / " +
        ctl("text", id),
    );
  }
  if (!preview) await shows("1.1", "$");
  const open = () => ctl("open", "bterm://chat/roam/review");
  let id;
  if (bundled) {
    ctl("do", "chat_roam");
    id = "1.2";
    await shows(id, "Profile name");
    ctl("type", id, "review", "--enter");
  } else id = preview ? "1.1" : open();
  await shows(id, "No messages yet");
  assert.equal(ctl("copy-link"), "bterm://chat/roam/review");
  return {
    handoff: (text) => assert.equal(ctl("to-agent", text), id),
    type: (text, ...args) => ctl("type", id, text, ...args),
    shows: (expected) => shows(id, expected),
    async reopen() {
      // Keep a shell open when detaching the last chat would quit the app.
      if (preview) ctl("new-tab");
      ctl("type", id, "q");
      for (let n = 0; n < 50 && ctl("ls").includes(id + "  "); n++) await wait(50);
      assert.ok(!ctl("ls").includes(id + "  "), "old pane detached");
      id = open();
      return shows(id, "Hello from Pi");
    },
  };
}
