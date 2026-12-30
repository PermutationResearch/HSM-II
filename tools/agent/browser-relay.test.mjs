// Driving a Chromium through our extension, with no debugging port used.
//   blood build -o agent && node --test browser-relay.test.mjs
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer, request } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { chromium, launch } from "./browser-bench.mjs";
import { BIN, server } from "./hands-bench.mjs";

test("the person's Chrome is driven through our extension", async (t) => {
  if (!chromium) return t.skip("requires extension-capable Chromium (CHROMIUM_BIN)");
  const web = createServer((req, res) => {
    res.setHeader("content-type", "text/html");
    res.end(
      `<title>Theirs ${req.url}</title><h1>Order</h1><input id="q"><button onclick="document.title='pressed '+q.value">Go</button>`,
    );
  });
  web.listen(0);
  await once(web, "listening");
  t.after(() => {
    web.closeAllConnections();
    web.close();
  });
  const at = `http://127.0.0.1:${web.address().port}`;

  const state = realpathSync(mkdtempSync(join(homedir(), ".relay-")));
  const env = { AGENT_STATE: join(state, "state") };
  const port = 20000 + Math.floor(Math.random() * 20000);
  const installed = spawnSync(BIN, ["browser-relay", "install", "--port", String(port)], {
    env: { ...process.env, ...env },
  });
  const said = installed.stderr.toString();
  assert.match(said, /Load unpacked/);
  const folder = join(env.AGENT_STATE, "browser-relay");
  assert.equal(statSync(join(folder, "token")).mode & 0o77, 0);
  const token = readFileSync(join(folder, "token"), "utf8");

  // The person's Chrome, with the extension loaded and no debugging port.
  await launch(t, chromium, [
    "--headless=new",
    "--use-mock-keychain",
    `--user-data-dir=${join(state, "profile")}`,
    "--no-first-run",
    `--load-extension=${join(folder, "extension")}`,
    `${at}/mine`,
  ]);
  t.after(() => {
    rmSync(state, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  });

  // A relay given by its address is used as it is, and browser.relay alone
  // sends an open that names no browser to it.
  const served = spawn(BIN, ["browser-relay", "serve"], {
    env: { ...process.env, ...env },
    stdio: "ignore",
  });
  t.after(() => served.kill());
  const away = server(t, ["--network", "all", "--answering"], {
    env,
    settings: { browser: { relay: true, relayUrl: `http://127.0.0.1:${port}` } },
  });
  const yes = away.answer("y");
  const opened = await away.call("browser", { action: "open", url: `${at}/elsewhere` });
  assert.equal(opened.bad, false, opened.text);
  assert.match(await yes, /your own Chrome/);
  assert.match(opened.text, /Theirs \/elsewhere/);
  await away.call("browser", { action: "close" });

  // On a Mac, Chrome comes forward by itself: the person's program is put back
  // and a window it draws is told. Stand-ins answer for lsappinfo, open and the
  // window list.
  const mac = join(state, "mac");
  mkdirSync(mac);
  const stand = (name, body) =>
    writeFileSync(join(mac, name), `#!/bin/sh\nd=$(dirname "$0")\n${body}\n`, { mode: 0o755 });
  stand(
    "lsappinfo",
    `[ "$1" = front ] && { echo ASN; exit; }
n=$(cat "$d/n" 2>/dev/null || echo 0); echo $((n+1)) > "$d/n"
[ $((n%2)) = 0 ] && id=com.example.mine || id=com.google.Chrome
echo "\\"CFBundleIdentifier\\"=\\"$id\\""`,
  );
  stand("open", `echo "$@" >> "$d/opened"`);
  stand(
    "hands",
    `echo "1 Terminal shell"
[ -e "$d/seen" ] && echo "7 Google Chrome Print"
touch "$d/seen"`,
  );
  const opens = () =>
    existsSync(join(mac, "opened")) ? readFileSync(join(mac, "opened"), "utf8") : "";
  for (const [keep, expected] of [
    [undefined, "-b com.example.mine\n"],
    ["0", "-b com.example.mine\n"],
  ]) {
    rmSync(join(mac, "seen"), { force: true });
    const theirs = server(t, ["--network", "all", "--answering"], {
      env: {
        ...env,
        AGENT_MAC_STAND_IN: mac,
        ...(keep && { PI_BROWSER_RELAY_KEEP_FRONT: keep }),
      },
      settings: { browser: { relay: true, relayUrl: `http://127.0.0.1:${port}` } },
    });
    theirs.answer("y");
    const driven = await theirs.call("browser", { action: "open", url: `${at}/front` });
    assert.equal(driven.bad, false, driven.text);
    assert.match(driven.text, /a native window opened over the page.*computer window 7\]/);
    assert.equal(opens(), expected);
    await theirs.call("browser", { action: "close" });
  }

  const off = server(t, ["--network", "all"], { env });
  assert.match((await off.call("browser", { action: "open", app: "relay" })).text, /relay is off/);

  const s = server(t, ["--network", "all", "--answering"], {
    env,
    settings: { browser: { relay: true } },
  });
  const ok = async (args) => {
    const r = await s.call("browser", args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  // A driver that attached no tab hears of none, so it cannot answer for one:
  // the watcher of another chat would else let a routed request through.
  const bystander = new WebSocket(`ws://127.0.0.1:${port}/drive?token=${token}`);
  const heard = [];
  bystander.onmessage = (e) => heard.push(e.data);
  await new Promise((done, fail) => Object.assign(bystander, { onopen: done, onerror: fail }));
  const asked = s.answer("y");
  const first = await ok({ action: "open", app: "relay", url: `${at}/ours` });
  assert.match(await ok({ action: "targets" }), / — .* \(relay\)$/m);
  assert.match(await asked, /your own Chrome/);
  assert.match(first, /Theirs \/ours/);
  await ok({ action: "fill", selector: "#q", text: "tea" });
  await ok({ action: "click", selector: "button" });
  assert.equal(await ok({ action: "title" }), "pressed tea");
  assert.match(await ok({ action: "observe" }), /Go/);
  await ok({ action: "screenshot", path: "shot.png" });
  assert.ok(existsSync(join(s.src, "shot.png")));
  // Lasting settings and records go the same way.
  await ok({ action: "route", pattern: "*/made", body: "made up" });
  assert.equal(
    await ok({ action: "evaluate", script: "fetch('/made').then(r => r.text())" }),
    "made up",
  );
  assert.deepEqual(heard, []);
  bystander.close();
  assert.equal(
    await ok({ action: "run", script: "return await page.evaluate(() => 6 * 7)" }),
    "42",
  );

  // A tab of theirs is taken over and left.
  await ok({ action: "open", name: "mine", app: "relay", target: "Theirs /mine" });
  assert.match(await ok({ action: "text", name: "mine", selector: "h1" }), /Order/);
  await ok({ action: "close", name: "mine" });
  await ok({ action: "open", name: "keep", app: "relay", url: `${at}/kept`, persist: true });

  // Nobody without the token, and no web page, gets in.
  const refused = (path, origin) =>
    new Promise((done, fail) => {
      const asked = request(`http://127.0.0.1:${port}${path}`, {
        headers: {
          connection: "Upgrade",
          upgrade: "websocket",
          "sec-websocket-key": randomBytes(16).toString("base64"),
          ...(origin ? { origin } : {}),
        },
      });
      asked.on("response", (r) => done(r.statusCode));
      asked.on("upgrade", (r, socket) => {
        socket.destroy();
        done(r.statusCode);
      });
      asked.on("error", fail);
      asked.end();
    });
  assert.equal(await refused(`/drive?token=${token}`), 101);
  assert.equal(await refused("/drive?token=wrong"), 403);
  assert.equal(await refused(`/drive?token=${token}`, "http://evil.example"), 403);
  assert.equal(await refused(`/ext?token=${token}`, "http://evil.example"), 403);

  // At the chat's end the tab we made goes; theirs and the persisting one stay.
  s.child.kill();
  await new Promise((r) => setTimeout(r, 1500));
  const after = server(t, ["--network", "all", "--answering"], {
    env,
    settings: { browser: { relay: true } },
  });
  const again = after.answer("y");
  const look = await after.call("browser", {
    action: "open",
    app: "relay",
    target: "Theirs /kept",
  });
  await again;
  assert.equal(look.bad, false, look.text);
  const gone = await after.call("browser", {
    action: "open",
    name: "x",
    app: "relay",
    target: "pressed tea",
  });
  assert.match(gone.text, /no tab fits/);
  execFileSync("touch", [join(folder, "stop")]);
});
