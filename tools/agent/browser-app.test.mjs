// Apps driven by their debugging port: one already running, and one started from
// the person's list. A Chromium window stands for Electron.
//   blood build -o agent && node --test browser-app.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { chmodSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";

const PAGE =
  "data:text/html,<title>App</title><input id=q><button onclick=\"document.title='did '+q.value\">Do</button>";

/** A program that behaves as an app: a window of its own and no other words. */
function program(t) {
  const dir = realpathSync(mkdtempSync(join(homedir(), ".app-")));
  t.after(() => rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }));
  const path = join(dir, "notes-app");
  writeFileSync(
    path,
    `#!/bin/sh\nexec chromium --headless=new --user-data-dir=${join(dir, "profile")} --no-first-run "$@" '${PAGE.replace(/'/g, "'\\''")}'\n`,
  );
  chmodSync(path, 0o755);
  return { dir, path };
}

async function drive(s, open) {
  const ok = async (args) => {
    const r = await s.call("browser", args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  const asked = s.answer("y");
  await ok({ action: "open", ...open });
  const said = await asked;
  await ok({ action: "fill", selector: "#q", text: "it" });
  await ok({ action: "click", selector: "button" });
  assert.equal(await ok({ action: "title" }), "did it");
  return { ok, said };
}

test("a listed app is started, driven and ended", async (t) => {
  const { path } = program(t);
  const other = server(t, ["--network", "all"]);
  assert.match(
    (await other.call("browser", { action: "open", app: path })).text,
    /not in browser\.apps/,
  );

  const s = server(t, ["--network", "all", "--answering"], {
    settings: { browser: { apps: [path] } },
  });
  const { ok, said } = await drive(s, { app: path });
  assert.match(said, /notes-app.*outside the limits/);
  const running = () => {
    try {
      return execFileSync("pgrep", ["-f", `${path.replace("notes-app", "profile")}`])
        .toString()
        .trim();
    } catch {
      return "";
    }
  };
  assert.ok(running());
  await ok({ action: "open", name: "two", app: path });
  await ok({ action: "close", kill: true });
  await new Promise((r) => setTimeout(r, 1500));
  assert.equal(running(), "");
});

test("a running app is driven by its port, on this computer only", async (t) => {
  const { dir, path } = program(t);
  const app = spawn(path, ["--remote-debugging-port=0"], { stdio: "ignore" });
  t.after(async () => {
    app.kill();
    await once(app, "exit");
  });
  let port;
  for (let k = 0; k < 100 && !port; k++) {
    await new Promise((r) => setTimeout(r, 100));
    try {
      port = readFileSync(join(dir, "profile/DevToolsActivePort"), "utf8").split("\n")[0];
    } catch {}
  }
  const s = server(t, ["--network", "all", "--answering"]);
  assert.match(
    (await s.call("browser", { action: "open", app: "http://192.0.2.1:9222" })).text,
    /of this computer/,
  );
  const { ok } = await drive(s, { app: `http://127.0.0.1:${port}`, target: "App" });
  await ok({ action: "close" });
});
