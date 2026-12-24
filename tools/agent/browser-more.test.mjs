// The browser's lasting settings, its records, frames and scripts, with a real Chromium.
//   blood build -o agent && node --test browser-more.test.mjs
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";

const PAGE = `<!doctype html><title>More</title><h1 id="h">More</h1>
<p id="out"></p>
<button id="fetch" onclick="fetch('/api').then(r=>r.text()).then(t=>out.textContent=t,e=>out.textContent='failed')">Fetch</button>
<button id="ask" onclick="out.textContent='said '+prompt('name?')">Ask</button>
<button id="sure" onclick="out.textContent='sure '+confirm('sure?')">Sure</button>
<a id="get" href="/file" download>Get</a>
<div id="from" draggable="false" style="width:60px;height:30px;background:#ddd">from</div>
<div id="to" style="width:60px;height:30px;background:#bbb;margin-top:20px">to</div>
<div id="tip" onmouseover="out.textContent='hovered'">hover me</div>
<div id="list" style="height:40px;overflow:auto"><div style="height:400px">long</div></div>
<script>
let down = false;
from.onmousedown = () => down = true;
to.onmouseup = () => { if (down) out.textContent = 'dropped' };
console.log('hello from', location.pathname);
</script>`;

/** A WebSocket echo of one message, enough to see that sockets pass. */
function echo(req, socket) {
  const accept = createHash("sha1")
    .update(`${req.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
    .digest("base64");
  socket.write(
    `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
  );
  socket.write(Buffer.from([0x81, 2, 0x68, 0x69]));
  socket.on("error", () => {});
}

async function site(t) {
  const web = createServer((req, res) => {
    const host = req.headers.host.split(":")[0];
    const port = web.address().port;
    res.setHeader("content-type", "text/html");
    if (req.url === "/api") return res.end("real answer");
    if (req.url === "/agent") return res.end(`<title>A</title><p>${req.headers["user-agent"]}</p>`);
    if (req.url === "/file") {
      res.setHeader("content-type", "application/octet-stream");
      res.setHeader("content-disposition", 'attachment; filename="got.txt"');
      return res.end("downloaded bytes");
    }
    if (req.url === "/frames") {
      const other = host === "127.0.0.1" ? "localhost" : "127.0.0.1";
      return res.end(`<title>Frames</title><iframe id="same" src="/inner" width="300" height="120"></iframe>
<iframe id="other" src="http://${other}:${port}/inner" width="300" height="120"></iframe>
<iframe id="away" src="http://192.0.2.7/x"></iframe>`);
    }
    if (req.url === "/inner")
      return res.end(
        `<title>Inner</title><p id="where">inside</p><button onclick="where.textContent='pressed '+location.hostname">Press</button>`,
      );
    if (req.url === "/mcp")
      return res.end(`<title>Tools</title><script>
        (document.modelContext || navigator.modelContext).registerTool({ name: 'add', description: 'Adds two numbers',
          inputSchema: { type: 'object', properties: { a: { type: 'number' }, b: { type: 'number' } } },
          execute: async ({ a, b }) => ({ content: [{ type: 'text', text: String(a + b) }] }) });</script>`);
    if (req.url === "/react")
      return res.end(`<title>R</title><div id="root"></div><script>
        function App(){} function Item(){}
        const item={type:Item,memoizedProps:{label:'one'},child:null,sibling:null};
        const app={type:App,memoizedProps:{},child:item,sibling:null};
        const host={type:'div',child:app,sibling:null};
        root['__reactContainer$x']={type:null,child:host,sibling:null,return:null};</script>`);
    res.end(PAGE);
  });
  web.on("upgrade", echo);
  web.listen(0);
  await once(web, "listening");
  t.after(() => {
    web.closeAllConnections();
    web.close();
  });
  return `http://127.0.0.1:${web.address().port}`;
}

async function browser(t, words = ["--network", "local"], more = {}) {
  const s = server(t, words, more);
  const b = (args) => s.call("browser", args);
  const ok = async (args) => {
    const r = await b(args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  const text = (selector = "#out") => ok({ action: "text", selector });
  const becomes = async (want, selector = "#out") => {
    await ok({ action: "wait", text: want });
    assert.equal(await text(selector), want);
  };
  return { s, b, ok, text, becomes };
}

test("routes, request log, HAR, allowed hosts, init scripts and emulation last", async (t) => {
  const at = await site(t);
  const { s, b, ok, becomes } = await browser(t);
  await ok({ action: "open", url: `${at}/` });
  await ok({ action: "route", pattern: "*/api", body: "made up", status: 201 });
  await ok({ action: "click", selector: "#fetch" });
  await becomes("made up");
  await ok({ action: "route", pattern: "*/api", abort: true });
  await ok({ action: "click", selector: "#fetch" });
  await becomes("failed");
  await ok({ action: "unroute", pattern: "*/api" });
  await ok({ action: "click", selector: "#fetch" });
  await becomes("real answer");
  assert.equal(await ok({ action: "routes" }), "[]");

  const list = await ok({ action: "requests", pattern: "/api" });
  assert.match(list, /GET 201 Fetch/);
  assert.match(list, /ERR_BLOCKED_BY_CLIENT/);
  const id = list.match(/^(\S+) {2}GET 200/m)[1];
  const one = await ok({ action: "request", request_id: id });
  assert.match(one, /> User-Agent: /);
  assert.match(one, /body:\nreal answer/);
  await ok({ action: "har", path: "all.har" });
  const har = JSON.parse(readFileSync(join(s.src, "all.har"), "utf8"));
  assert.ok(
    har.log.entries.some((e) => e.request.url.endsWith("/api") && e.response.status === 200),
  );
  await ok({ action: "clear_requests" });
  assert.equal(await ok({ action: "requests" }), "no requests");

  await ok({ action: "allowed_domains", values: ["127.0.0.1"] });
  assert.match(
    (await b({ action: "open", url: at.replace("127.0.0.1", "localhost") })).text,
    /BLOCKED|TUNNEL|network rule/,
  );
  await ok({ action: "allowed_domains", values: [] });

  await ok({ action: "init_script", script: "window.early = 'first'" });
  await ok({ action: "reload" });
  assert.equal(await ok({ action: "evaluate", script: "early" }), "first");
  await ok({ action: "init_script", reset: true });
  await ok({ action: "reload" });
  assert.equal(await ok({ action: "evaluate", script: "typeof window.early" }), "undefined");

  await ok({ action: "emulate", device: "iphone", color_scheme: "dark", timezone: "Asia/Tokyo" });
  await ok({ action: "open", url: `${at}/agent` });
  assert.match(await ok({ action: "text", selector: "p" }), /iPhone/);
  const seen = await ok({
    action: "evaluate",
    script:
      "[screen.width, devicePixelRatio, 'ontouchstart' in window, matchMedia('(prefers-color-scheme: dark)').matches, Intl.DateTimeFormat().resolvedOptions().timeZone]",
  });
  assert.equal(seen, '[390,3,true,true,"Asia/Tokyo"]');
  await ok({ action: "emulate", reset: true, width: 700, height: 500, user_agent: "Mine/1" });
  await ok({ action: "reload" });
  assert.match(await ok({ action: "text", selector: "p" }), /Mine\/1/);
  assert.equal(await ok({ action: "evaluate", script: "[innerWidth, innerHeight]" }), "[700,500]");
  await ok({ action: "emulate", reset: true, offline: true });
  assert.equal((await b({ action: "open", url: `${at}/` })).bad, true);
  await ok({ action: "emulate", reset: true });
});

test("dialogs wait, downloads arrive, and state is saved and loaded", async (t) => {
  const at = await site(t);
  const { s, b, ok, becomes } = await browser(t);
  await ok({ action: "open", url: `${at}/` });
  assert.match(
    await ok({ action: "click", selector: "#ask" }),
    /prompt "name\?" is open and waits/,
  );
  assert.match((await b({ action: "text", selector: "#out" })).text, /a prompt dialog is open/);
  await ok({ action: "dialog", accept: true, text: "Ada" });
  await becomes("said Ada");
  await ok({ action: "click", selector: "#sure", accept: false });
  await becomes("sure false");
  await ok({ action: "dialogs", value: "accept" });
  await ok({ action: "click", selector: "#sure" });
  await becomes("sure true");

  await ok({ action: "click", selector: "#get" });
  assert.match(await ok({ action: "wait_download", path: "mine.txt" }), /wrote mine\.txt/);
  assert.equal(readFileSync(join(s.src, "mine.txt"), "utf8"), "downloaded bytes");
  assert.match(await ok({ action: "downloads" }), /got\.txt/);

  await ok({ action: "storage", key: "who", value: "me" });
  await ok({
    action: "set_cookies",
    cookies: JSON.stringify([{ name: "c", value: "1", url: at }]),
  });
  assert.match(await ok({ action: "cookies" }), /"name":"c"/);
  await ok({ action: "save_state", path: "state.json" });
  await ok({ action: "storage", reset: true });
  await ok({ action: "clear_cookies" });
  assert.equal(await ok({ action: "storage", key: "who" }), "(not set)");
  assert.match(
    await ok({ action: "load_state", path: "state.json" }),
    /1 cookie\(s\) and the storage/,
  );
  assert.equal(await ok({ action: "storage", key: "who" }), "me");
  assert.match(await ok({ action: "cookies" }), /"name":"c"/);
  await ok({ action: "storage", area: "session", key: "k", value: "v" });
  assert.match(await ok({ action: "storage", area: "session" }), /"k":"v"/);
});

test("hover, drag, scroll, console, trace, recording, vitals and React", async (t) => {
  const at = await site(t);
  const { s, ok, becomes } = await browser(t);
  await ok({ action: "open", url: `${at}/` });
  await ok({ action: "hover", selector: "#tip" });
  await becomes("hovered");
  await ok({ action: "drag", selector: "#from", to: "#to" });
  await becomes("dropped");
  await ok({ action: "scroll", selector: "#list", dy: 100 });
  assert.equal(await ok({ action: "evaluate", script: "list.scrollTop" }), "100");
  await ok({ action: "scroll", dy: 200 });
  await ok({ action: "evaluate", script: "setTimeout(() => { nope() }, 0)" });
  assert.match(await ok({ action: "console" }), /log: hello from \//);
  assert.match(await ok({ action: "errors" }), /uncaught: ReferenceError: nope/);
  await ok({ action: "trace_start" });
  await ok({ action: "record_start" });
  await ok({ action: "reload" });
  await ok({ action: "evaluate", script: "document.body.style.background = 'red'" });
  await ok({ action: "wait", selector: "#h" });
  await ok({ action: "record_stop", path: "rec.mjpeg" });
  await ok({ action: "trace_stop", path: "trace.json" });
  assert.equal(readFileSync(join(s.src, "rec.mjpeg")).readUInt16BE(0), 0xffd8);
  assert.ok(JSON.parse(readFileSync(join(s.src, "trace.json"), "utf8")).traceEvents.length > 10);
  assert.match(await ok({ action: "metrics" }), /Nodes: \d+/);
  const vitals = JSON.parse(await ok({ action: "vitals" }));
  assert.ok(vitals.fcp > 0 && vitals.ttfb >= 0, JSON.stringify(vitals));
  await ok({ action: "open", url: `${at}/react` });
  assert.equal(await ok({ action: "react_tree" }), 'App\n  Item label="one"');
});

test("frames of this site and of another, sockets and requests through the proxy", async (t) => {
  const at = await site(t);
  const { ok, b } = await browser(t);
  await ok({ action: "open", url: `${at}/frames` });
  await ok({ action: "wait", selector: "#other" });
  assert.match(await ok({ action: "frames" }), /#same .*\/inner\n#other .*\(another site\)/);
  for (const [frame, host] of [
    ["#same", "127.0.0.1"],
    ["#other", "localhost"],
  ]) {
    assert.match(await ok({ action: "observe", frame }), /button "Press"/);
    await ok({ action: "click", frame, selector: "role/button[name=Press]" });
    assert.equal(await ok({ action: "text", frame, selector: "#where" }), `pressed ${host}`);
  }
  assert.match((await b({ action: "text", frame: "#gone" })).text, /no frame/);

  const socket = (url) =>
    `new Promise(r => { const s = new WebSocket('${url}'); s.onmessage = e => r(e.data); s.onerror = () => r('refused') })`;
  const ws = at.replace("http", "ws");
  assert.equal(await ok({ action: "evaluate", script: socket(ws) }), "hi");
  assert.equal(await ok({ action: "evaluate", script: socket("ws://192.0.2.7/") }), "refused");
  // A frame of the web under `--network local` shows the refusal, not the page.
  assert.match(
    await ok({ action: "text", frame: "#away" }).catch((e) => e.message),
    /network rule|cannot be reached/,
  );

  const web = await browser(t, ["--network", "none", "--web"]);
  await web.ok({ action: "open", url: "data:text/html,<p>x</p>" });
  assert.equal(await web.ok({ action: "evaluate", script: socket(ws) }), "refused");
  assert.equal(
    await web.ok({
      action: "evaluate",
      script: `fetch('${at}/api', {mode:'no-cors'}).then(() => 'reached', () => 'failed')`,
    }),
    "reached",
  );
  await web.ok({
    action: "evaluate",
    script: `document.body.innerHTML = '<iframe src="${at}/inner"></iframe>'`,
  });
  await web.ok({ action: "wait", selector: "iframe" });
  assert.doesNotMatch((await web.b({ action: "text", frame: "iframe" })).text, /inside/);
});

test("a page's own tools are listed and called", async (t) => {
  const at = await site(t);
  const { ok, b } = await browser(t, ["--network", "local"], {
    settings: { browser: { args: ["--enable-features=WebMCP"] } },
  });
  await ok({ action: "open", url: `${at}/mcp` });
  assert.match(await ok({ action: "webmcp_list" }), /add: Adds two numbers/);
  assert.match(await ok({ action: "webmcp_invoke", key: "add", value: '{"a":2,"b":3}' }), /5/);
  assert.match((await b({ action: "webmcp_invoke", key: "no" })).text, /no tool no/);
});

test("a script drives the tab with the same actions", async (t) => {
  const at = await site(t);
  const { ok, b } = await browser(t);
  await ok({ action: "open", url: `${at}/` });
  const script = `
    await tab.click({ selector: '#fetch' });
    await tab.wait({ text: 'real answer' });
    const said = await tab.text({ selector: '#out' });
    let why = '';
    await tab.click({ selector: '#gone', timeout_seconds: 1 }).catch(e => why = e.message);
    await tab.pause(10);
    assert(said === 'real answer', 'wrong');
    return { said, why, title: await tab.evaluate({ script: 'document.title' }) };`;
  const out = JSON.parse(
    await ok({
      action: "run",
      script: script.replace("tab.pause(10)", "new Promise(r => setTimeout(r, 10))"),
    }),
  );
  assert.deepEqual(out, { said: "real answer", why: "nothing fits #gone", title: "More" });
  assert.match((await b({ action: "run", script: "assert(false, 'no good')" })).text, /no good/);
  assert.match(
    (await b({ action: "run", script: "await tab.open({ url: 'file:///etc/passwd' })" })).text,
    /only http/,
  );
  assert.match(
    (await b({ action: "run", script: "await tab.har({ path: 'x' })" })).text,
    /not for a script/,
  );
  assert.doesNotMatch(await ok({ action: "tabs" }), /about:blank/);
});

test("headed, under an X server", async (t) => {
  const { spawn } = await import("node:child_process");
  const x = spawn("Xvfb", ["-displayfd", "3", "-screen", "0", "1400x900x24"], {
    stdio: ["ignore", "ignore", "ignore", "pipe"],
  });
  const [n] = await once(x.stdio[3], "data");
  t.after(() => x.kill());
  const at = await site(t);
  const { ok } = await browser(t, ["--network", "local"], {
    settings: { browser: { headless: false } },
    env: { DISPLAY: `:${String(n).trim()}` },
  });
  await ok({ action: "open", url: `${at}/` });
  assert.doesNotMatch(await ok({ action: "evaluate", script: "navigator.userAgent" }), /Headless/);
});
