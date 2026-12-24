// The browser tool, with a real Chromium, through the built tool server.
//   blood build -o agent && node --test browser.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { once } from "node:events";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";

const PAGE = `<!doctype html><title>Shop</title><h1>Order</h1>
<form onsubmit="event.preventDefault(); out.textContent = 'sent ' + name.value + ' ' + size.value + ' ' + gift.checked">
<label>Name <input id="name"></label>
<label>Size <select id="size"><option value="s">Small</option><option value="l">Large</option></select></label>
<label><input id="gift" type="checkbox">Gift</label>
<button>Send</button></form>
<p id="out"></p><a href="/next">Next page</a>
<button onclick="alert('hi there'); out.textContent = 'after'">Warn</button>
<button onclick="setTimeout(() => { out.textContent = 'late' }, 500)">Later</button>
<input type="file" id="file" onchange="file.files[0].text().then(t => out.textContent = 'got ' + t)">
<a href="http://192.0.2.7/away">Away</a>
<script>console.log('loaded', 7)</script>`;

async function site(t) {
  const web = createServer((req, res) => {
    res.setHeader("content-type", "text/html");
    if (req.url === "/next") return res.end("<title>Next</title><p>second page</p>");
    if (req.url === "/bounce") return res.writeHead(302, { location: "http://192.0.2.7/x" }).end();
    res.end(PAGE);
  }).listen(0, "127.0.0.1");
  await once(web, "listening");
  t.after(() => {
    web.closeAllConnections();
    web.close();
  });
  return `http://127.0.0.1:${web.address().port}`;
}

test("opens a page, reads its tree, fills a form, clicks, waits and takes pictures", async (t) => {
  const at = await site(t);
  const s = server(t, ["--network", "local"]);
  const names = (await s.raw("tools/list", {})).tools.map((x) => x.name);
  assert.ok(names.includes("browser"));
  const b = (args) => s.call("browser", args);
  const ok = async (args) => {
    const r = await b(args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  assert.match(await ok({ action: "open", url: `${at}/` }), /tab main: http.*— Shop/);
  const seen = await ok({ action: "observe" });
  assert.match(seen, /\[\d+\] textbox "Name"/);
  assert.match(seen, /\[\d+\] checkbox "Gift"/);
  assert.match(await ok({ action: "observe", full: true }), /heading "Order" level=1/);
  const id = Number(seen.match(/\[(\d+)\] textbox "Name"/)[1]);
  await ok({ action: "fill", id, text: "Ada" });
  await ok({ action: "type", id, text: " L" });
  await ok({ action: "press", key: "Backspace" });
  assert.equal(await ok({ action: "value", selector: "#name" }), "Ada ");
  assert.match(await ok({ action: "select", selector: "#size", values: ["Large"] }), /chosen: l/);
  await ok({ action: "check", selector: "role/checkbox[name=Gift]" });
  assert.match(await ok({ action: "check", selector: "#gift" }), /already/);
  await ok({ action: "click", selector: "text/Send" });
  assert.equal(await ok({ action: "text", selector: "#out" }), "sent Ada l true");
  assert.match(
    await ok({ action: "click", selector: "aria/Warn" }),
    /alert "hi there" was accepted/,
  );
  await ok({ action: "click", selector: "xpath///button[text()='Later']" });
  await ok({ action: "wait", text: "late" });
  assert.match((await b({ action: "wait", text: "never", timeout_seconds: 1 })).text, /waited 1/);
  writeFileSync(join(s.src, "up.txt"), "a file");
  await ok({ action: "upload", selector: "#file", files: ["up.txt"] });
  await ok({ action: "wait", text: "got a file" });
  assert.equal(
    (await b({ action: "upload", selector: "#file", files: ["/etc/shadow"] })).bad,
    true,
  );
  assert.equal(await ok({ action: "evaluate", script: "[1 + 1, document.title]" }), '[2,"Shop"]');
  assert.match((await b({ action: "evaluate", script: "nope()" })).text, /nope is not defined/);
  assert.equal(await ok({ action: "attr", selector: "a", key: "href" }), "/next");
  assert.match(await ok({ action: "html", selector: "h1" }), /<h1>Order<\/h1>/);
  assert.match(await ok({ action: "console" }), /log: loaded 7/);
  const shot = await b({ action: "screenshot" });
  assert.equal(shot.part.type, "image");
  assert.ok(shot.part.data.length > 3000);
  await ok({ action: "screenshot", selector: "h1", path: "h1.png" });
  assert.equal(readFileSync(join(s.src, "h1.png")).subarray(1, 4).toString(), "PNG");
  await ok({ action: "pdf", path: "page.pdf" });
  assert.equal(readFileSync(join(s.src, "page.pdf")).subarray(0, 4).toString(), "%PDF");
  assert.match(await ok({ action: "click", selector: "text/Next page" }), /— Next/);
  assert.match(await ok({ action: "back" }), /— Shop/);
  assert.match(await ok({ action: "forward" }), /— Next/);

  await ok({ action: "open", name: "two", url: `${at}/next` });
  assert.match(
    await ok({ action: "tabs" }),
    /main: .* \[own [0-9A-F]+\]\ntwo: .* \[own [0-9A-F]+\]/,
  );
  await ok({ action: "close", name: "two" });
  assert.doesNotMatch(await ok({ action: "tabs" }), /two/);

  // A profile of its own, and it ends with whoever it served.
  const profile = join(s.root, "desk/browser/profile");
  assert.ok(existsSync(join(profile, "Default/Preferences")));
  const running = () => spawnSync("pgrep", ["-f", "--", `--user-data-dir=${profile}`]).status === 0;
  assert.ok(running());
  s.child.kill();
  for (let k = 0; k < 100 && running(); k++) await new Promise((r) => setTimeout(r, 100));
  assert.ok(!running(), "the browser was left running");
});

test("the network rule holds for every address the page goes to", async (t) => {
  const at = await site(t);
  const local = server(t, ["--network", "local"]);
  const b = (s, args) => s.call("browser", args);
  // This computer and its network only: a link, a redirect or a script cannot leave.
  assert.match(
    (await b(local, { action: "open", url: "http://192.0.2.7/" })).text,
    /web is closed/,
  );
  await b(local, { action: "open", url: `${at}/` });
  await b(local, { action: "click", selector: "text/Away" });
  assert.match((await b(local, { action: "text" })).text, /network rule/);
  await b(local, { action: "open", url: `${at}/bounce` });
  assert.match((await b(local, { action: "text" })).text, /network rule/);
  assert.equal((await b(local, { action: "open", url: "file:///etc/passwd" })).bad, true);

  // The web, but not this computer or its network.
  const web = server(t, ["--network", "none", "--web"]);
  assert.match((await b(web, { action: "open", url: `${at}/` })).text, /needs the network `local`/);
  await b(web, { action: "open", url: "data:text/html,<p>x</p>" });
  await b(web, { action: "evaluate", script: `location.href = '${at}/'` });
  await b(web, { action: "wait", text: "network rule" });
  assert.doesNotMatch((await b(web, { action: "text" })).text, /Order/);

  // With neither it is not offered at all.
  const shut = server(t, ["--network", "none"]);
  const names = (await shut.raw("tools/list", {})).tools.map((x) => x.name);
  assert.ok(!names.includes("browser"));
  assert.match((await b(shut, { action: "open" })).text, /closed here/);
});

test("the person's own browser is driven only when their settings and they say so", async (t) => {
  const at = await site(t);
  const dir = realpathSync(mkdtempSync(join(homedir(), ".theirs-")));
  const theirs = spawn(
    "chromium",
    ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${dir}`, "--no-first-run", at],
    { stdio: "ignore" },
  );
  t.after(async () => {
    theirs.kill();
    await once(theirs, "exit");
    rmSync(dir, { recursive: true, force: true });
  });
  let port;
  for (let k = 0; k < 100 && !port; k++) {
    await new Promise((r) => setTimeout(r, 100));
    if (existsSync(join(dir, "DevToolsActivePort")))
      port = readFileSync(join(dir, "DevToolsActivePort"), "utf8").split("\n")[0];
  }
  const open = { action: "open", app: "attached", target: "Shop" };
  const off = server(t, ["--network", "all"]);
  assert.match((await off.call("browser", open)).text, /attaching is off/);

  const on = server(t, ["--network", "all", "--answering"], {
    settings: { browser: { attach: `http://127.0.0.1:${port}` } },
  });
  const answered = on.answer("y");
  const r = await on.call("browser", open);
  assert.equal(r.bad, false, r.text);
  assert.match(await answered, /your own browser/);
  assert.match((await on.call("browser", { action: "text", selector: "h1" })).text, /Order/);
  // Settings and records last there too, for the tabs this chat holds only.
  const there = async (args) => {
    const r2 = await on.call("browser", args);
    assert.equal(r2.bad, false, `${JSON.stringify(args)}: ${r2.text}`);
    return r2.text;
  };
  const other = await (
    await fetch(`http://127.0.0.1:${port}/json/new?${at}`, { method: "PUT" })
  ).json();
  await there({ action: "init_script", script: "window.early = 'first'" });
  await there({ action: "emulate", width: 640, height: 480 });
  await there({ action: "reload" });
  assert.equal(await there({ action: "evaluate", script: "early + innerWidth" }), "first640");
  await there({ action: "route", pattern: "*/made", body: "made up" });
  assert.equal(
    await there({ action: "evaluate", script: "fetch('/made').then(r => r.text())" }),
    "made up",
  );
  assert.match(await there({ action: "requests", pattern: "/made" }), /GET 200/);
  assert.match((await on.call("browser", { action: "trace_start" })).text, /whole browser/);
  const socket = new WebSocket(other.webSocketDebuggerUrl);
  await once(socket, "open");
  socket.send(
    JSON.stringify({ id: 1, method: "Runtime.evaluate", params: { expression: "typeof early" } }),
  );
  const [untouched] = await once(socket, "message");
  assert.equal(JSON.parse(untouched.data).result.result.value, "undefined");
  socket.close();
  assert.match(await there({ action: "targets" }), /^[0-9A-F]+ {2}http.* — Shop$/m);
  await on.call("browser", { action: "close" });
  // A tab we only took over stays.
  const tabs = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  assert.ok(tabs.some((x) => x.title === "Shop"));

  // Nothing of ours stands between it and the net.
  const held = server(t, ["--network", "local"], {
    settings: { browser: { attach: `http://127.0.0.1:${port}` } },
  });
  assert.match((await held.call("browser", open)).text, /network `all`/);
});
