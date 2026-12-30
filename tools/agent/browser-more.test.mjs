// The browser's lasting settings, its records, frames and scripts, with a real Chromium.
//   blood build -o agent && node --test browser-more.test.mjs
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import test from "node:test";
import { x11 } from "./browser-bench.mjs";
import { server } from "./hands-bench.mjs";
import { lab } from "./chat-bench.mjs";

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
  const scripts = await ok({ action: "init_script", script: "window.late = 'second'" });
  assert.match(scripts, /2 init script.*\n1\. window\.early = 'first'\n2\. window\.late/s);
  assert.doesNotMatch(await ok({ action: "init_script", reset: true, id: 2 }), /late/);
  assert.match(await ok({ action: "a11y" }), /RootWebArea[\s\S]*button .*\[ref=e\d+\]/);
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

  // A tab with a folder of its own gets its downloads there, and no other's.
  await ok({ action: "open", name: "second", url: `${at}/`, downloads: "dl" });
  assert.equal(await ok({ action: "downloads", name: "second" }), "no downloads");
  await ok({ action: "click", name: "second", selector: "#get" });
  assert.match(
    await ok({ action: "wait_download", name: "second" }),
    /downloaded got\.txt into .*\/dl$/,
  );
  await ok({ action: "click", name: "second", selector: "#get" });
  assert.match(await ok({ action: "wait_download", name: "second" }), /downloaded got \(2\)\.txt/);
  assert.equal(readFileSync(join(s.src, "dl/got.txt"), "utf8"), "downloaded bytes");
  assert.equal(readFileSync(join(s.src, "dl/got (2).txt"), "utf8"), "downloaded bytes");
  assert.equal(
    (await b({ action: "open", url: at, name: "third", downloads: "/root/no" })).bad,
    true,
  );
  await ok({ action: "close", name: "second" });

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
  const { s, b, ok, becomes } = await browser(t);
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
  assert.doesNotMatch(await ok({ action: "console", level: "warning", limit: 1 }), /hello/);
  const next = Number((await ok({ action: "console" })).match(/\(next: (\d+)\)/)[1]);
  assert.doesNotMatch(await ok({ action: "console", since: next }), /hello/);
  const narrow = await ok({ action: "observe", selector: "#list" });
  assert.doesNotMatch(narrow, /button "Send"/);
  assert.doesNotMatch(
    await ok({ action: "observe", viewport_only: true, full: true, compact: true }),
    /"" *$/m,
  );
  assert.equal(
    await ok({ action: "run", script: "return args.word", args: { word: "seen" } }),
    "seen",
  );
  await ok({ action: "wait", url: "/^http:.*\\/$/" });
  await ok({
    action: "evaluate",
    script: "document.body.insertAdjacentHTML('beforeend','<p id=note>ready now</p>')",
  });
  await ok({ action: "wait", selector: "#note", text: "ready now", exact: true });
  await ok({ action: "wait", selector: "#note", text: "ready" });
  const part = await b({
    action: "wait",
    selector: "#note",
    text: "ready",
    exact: true,
    timeout_seconds: 1,
  });
  assert.match(part.text, /waited 1/);
  await ok({ action: "har_start" });
  assert.equal(await ok({ action: "screenshot", silent: true }), "a picture was taken");
  await ok({ action: "open", url: `${at}/`, wait_until: "networkidle0" });
  await ok({ action: "evaluate", script: "fetch('/api')" });
  await new Promise((r) => setTimeout(r, 1000));
  await ok({ action: "har_stop", path: "part.har" });
  assert.match(readFileSync(join(s.src, "part.har"), "utf8"), /\/api/);
  assert.match(await ok({ action: "errors" }), /uncaught: ReferenceError: nope/);
  await ok({ action: "trace_start" });
  await ok({ action: "record_start" });
  await ok({ action: "reload" });
  await ok({ action: "evaluate", script: "document.body.style.background = 'red'" });
  await ok({ action: "wait", selector: "#h" });
  assert.equal(await ok({ action: "recording" }), "recording");
  await ok({ action: "record_restart", path: "first.mjpeg" });
  await ok({ action: "reload" });
  await ok({ action: "wait", selector: "#h" });
  await ok({ action: "record_stop", path: "rec.mjpeg" });
  assert.equal(await ok({ action: "recording" }), "not recording");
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
    const inside = `return (await tab.frame('${frame}').a11y()).text`;
    assert.match(await ok({ action: "run", script: inside }), /button "Press".*\[ref=e\d+\]/);
    await ok({ action: "click", frame, selector: "role/button[name=pres]" });
    const half = await b({
      action: "click",
      frame,
      selector: "role/button[name=Pres exact]",
      timeout_seconds: 1,
    });
    assert.equal(half.bad, true, half.text);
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
  const events = await ok({ action: "webmcp_events", reset: true });
  assert.match(events, /added add[^]*invoked add [^]*answered [^]*5/);
  assert.match(await ok({ action: "webmcp_events" }), /nothing has happened/);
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

test("headed, under an X server", x11, async (t) => {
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

const HELPERS = `<!doctype html><title>Helpers</title><h1>Orders</h1>
<p>Read the <a href="/terms">terms</a> and <strong>pay</strong>.</p>
<ul><li>bread</li><li>milk</li></ul><table><tr><th>Item</th></tr><tr><td>tea</td></tr></table>
<label for="who">Your name</label><input id="who" placeholder="Ada">
<input type="checkbox" data-testid="agree" checked><button disabled title="Not yet">Send</button>
<img alt="logo" src="data:image/gif;base64,R0lGODlhAQABAAAAACw="><div id="host"></div>
<div id="spot" style="width:100px;height:100px;background:#ccc"></div><p id="out"></p>
<script>
host.attachShadow({mode:'open'}).innerHTML = '<span class="deep">in the shadow</span>';
spot.ondblclick = () => out.textContent = 'twice';
spot.onmousedown = (e) => out.dataset.at = e.offsetX + ',' + e.offsetY;
addEventListener('keydown', (e) => e.key === 'Shift' && (out.textContent = 'shift down'));
addEventListener('popstate', () => out.textContent = 'moved to ' + location.pathname);
</script>`;

async function helpers(t) {
  const web = createServer((req, res) => {
    res.setHeader("content-type", "text/html");
    res.end(HELPERS);
  });
  web.listen(0);
  await once(web, "listening");
  t.after(() => {
    web.closeAllConnections();
    web.close();
  });
  const at = `http://127.0.0.1:${web.address().port}`;
  const b = await browser(t);
  await b.ok({ action: "open", url: `${at}/` });
  return { at, ...b };
}

test("the smaller helpers, more selectors, Markdown, snapshot refs and the clipboard", async (t) => {
  const { at, s, ok, b, becomes } = await helpers(t);
  assert.equal(await ok({ action: "url" }), `${at}/`);
  assert.equal(await ok({ action: "title" }), "Helpers");
  assert.equal(await ok({ action: "count", selector: "li" }), "2");
  assert.equal(await ok({ action: "count", selector: "pierce/.deep" }), "1");
  assert.equal(await ok({ action: "text", selector: "pierce/.deep" }), "in the shadow");
  await ok({ action: "fill", selector: "label/Your name", text: "Grace" });
  assert.equal(await ok({ action: "value", selector: "placeholder/Ada" }), "Grace");
  assert.equal(await ok({ action: "is_checked", selector: "testid/agree" }), "true");
  assert.equal(await ok({ action: "is_enabled", selector: "title/Not yet" }), "false");
  assert.equal(await ok({ action: "is_visible", selector: "alt/logo" }), "true");
  assert.equal(await ok({ action: "is_visible", selector: "#nothing" }), "false");
  const box = JSON.parse(await ok({ action: "box", selector: "#spot" }));
  assert.equal(box.width, 100);
  assert.match(await ok({ action: "styles", selector: "#spot", values: ["width"] }), /100px/);
  await ok({ action: "highlight", selector: "#spot" });
  await ok({ action: "dblclick", selector: "#spot" });
  await becomes("twice");
  await ok({ action: "scroll_into_view", selector: "#spot" });
  const now = JSON.parse(await ok({ action: "box", selector: "#spot" }));
  await ok({ action: "click_at", x: now.x + 7, y: now.y + 9 });
  assert.equal(await ok({ action: "evaluate", script: "out.dataset.at" }), "7,9");
  await ok({ action: "mouse_move", x: now.x + 1, y: now.y + 2 });
  await ok({ action: "mouse_down", x: now.x + 1, y: now.y + 2 });
  await ok({ action: "mouse_up", x: now.x + 1, y: now.y + 2 });
  assert.equal(await ok({ action: "evaluate", script: "out.dataset.at" }), "1,2");
  await ok({ action: "key_down", key: "Shift" });
  await ok({ action: "key_up", key: "Shift" });
  await becomes("shift down");
  await ok({ action: "push_state", url: "/next" });
  await becomes("moved to /next");

  const md = await ok({ action: "extract" });
  assert.match(md, /^# Orders$/m);
  assert.match(md, /Read the \[terms\]\(http:[^)]*\/terms\) and \*\*pay\*\*\./);
  assert.match(md, /- bread\n- milk/);
  assert.match(md, /\| Item \|\n\| --- \|\n\| tea \|/);
  assert.equal(await ok({ action: "extract", outline: true }), "# Orders");
  assert.equal(await ok({ action: "extract", format: "text", selector: "h1" }), "Orders");
  assert.equal(await ok({ action: "extract", pattern: "milk" }), "- milk");

  const tree = await ok({ action: "aria_snapshot", boxes: true, diff: true });
  assert.match(tree, /^full:\n/);
  assert.match(tree, /- heading "Orders" \[ref=e\d+\] \[level=1\] \[box=\d+,\d+,\d+,\d+\]/);
  assert.equal(await ok({ action: "aria_snapshot", boxes: true, diff: true }), "unchanged");
  const ref = tree.match(/textbox "Your name" \[ref=(e\d+)\]/)[1];
  await ok({ action: "fill", selector: `aria-ref=${ref}`, text: "by ref" });
  assert.equal(await ok({ action: "value", selector: "#who" }), "by ref");
  const only = await ok({ action: "aria_snapshot", interactive: true });
  assert.match(only, /button "Send"/);
  assert.doesNotMatch(only, /heading/);

  await ok({ action: "clipboard_write", text: "pasted words" });
  assert.equal(await ok({ action: "clipboard_read" }), "pasted words");
  await ok({ action: "fill", selector: "#who", text: "" });
  await ok({ action: "focus", selector: "#who" });
  await ok({ action: "clipboard_paste" });
  assert.equal(await ok({ action: "value", selector: "#who" }), "pasted words");
  await ok({ action: "evaluate", script: "who.value = 'copied words'; who.select()" });
  await ok({ action: "clipboard_copy" });
  assert.equal(await ok({ action: "clipboard_read" }), "copied words");
  assert.match((await b({ action: "count" })).text, /give a selector/);
  assert.ok(s);
});

test("pictures are labelled and compared, and there is a profile and a video", async (t) => {
  const { s, ok, b } = await helpers(t);
  const shot = await b({ action: "screenshot", annotate: true });
  assert.equal(shot.bad, false, shot.text);
  assert.equal(await ok({ action: "count", selector: "body" }), "1");
  assert.match(await ok({ action: "screenshot", annotate: true, path: "n.png" }), /[1-9] label/);
  await ok({ action: "screenshot", path: "-before shot.png" });
  assert.match(await ok({ action: "diff_screenshot", path: "-before shot.png" }), /^0 of \d+/);
  assert.match(
    await ok({ action: "screenshot", if_changed: true, path: "c.png" }),
    /^wrote c\.png[^\n]*\n\{"changed":true,"revision":1,"pixelChangeRatio":1\.0000\}$/,
  );
  assert.match(
    await ok({ action: "screenshot", if_changed: true, path: "c.png" }),
    /^\{"changed":false,"revision":2,"pixelChangeRatio":0\.0000\}$/,
  );
  await ok({ action: "evaluate", script: "spot.style.background = 'blue'" });
  assert.match(
    await ok({ action: "diff_screenshot", path: "-before shot.png", output: "diff.png" }),
    /^[1-9]\d* of \d+ .* wrote diff\.png/,
  );
  assert.equal(readFileSync(join(s.src, "diff.png")).readUInt32BE(0), 0x89504e47);
  assert.match(
    await ok({ action: "screenshot", if_changed: true, path: "c.png" }),
    /^wrote c\.png[^\n]*\n\{"changed":true,"revision":3,/,
  );

  await ok({ action: "profile_start" });
  await ok({ action: "evaluate", script: "for (let i = 0; i < 3e7; i++); 1" });
  await ok({ action: "profile_stop", path: "p.cpuprofile" });
  assert.ok(JSON.parse(readFileSync(join(s.src, "p.cpuprofile"), "utf8")).nodes.length > 1);

  await ok({ action: "record_start" });
  for (const color of ["red", "green", "blue"])
    await ok({ action: "evaluate", script: `document.body.style.background = '${color}'` });
  await ok({ action: "record_stop", path: "v.mp4" });
  assert.equal(readFileSync(join(s.src, "v.mp4")).toString("latin1", 4, 8), "ftyp");
});

test("a picture is in CSS pixels, devices are omp's, and compact drops unnamed holders", async (t) => {
  const { ok, b } = await helpers(t);
  await ok({ action: "emulate", width: 400, height: 300, scale: 2 });
  const wide = (png) => Buffer.from(png, "base64").readUInt32BE(16);
  assert.equal(wide((await b({ action: "screenshot", format: "png" })).part.data), 400);
  await ok({ action: "screenshot", path: "full.png" });
  const full = await ok({ action: "evaluate", script: "devicePixelRatio" });
  assert.equal(full, "2");
  const listed = await ok({ action: "devices" });
  assert.match(listed, /iPhone 15 Pro: 393x659 at 3\n/);
  await ok({ action: "emulate", device: "Galaxy S8 landscape" });
  assert.match(await ok({ action: "evaluate", script: "screen.width" }), /^740$/);
  assert.match((await b({ action: "emulate", device: "Nokia 0" })).text, /there is no device/);
  const plain = (await ok({ action: "observe", full: true })).split("\n");
  const compact = (await ok({ action: "observe", full: true, compact: true })).split("\n");
  assert.ok(compact.length < plain.length, `${compact.length} of ${plain.length}`);
  assert.equal(await ok({ action: "close", timeout_seconds: 5 }), "closed main");
});

test("a script has page and browser as puppeteer names them", async (t) => {
  const { at, ok } = await helpers(t);
  const script = `
    await page.goto('${at}/', { waitUntil: 'load' });
    const items = await page.$$eval('li', (all, mark) => all.map(l => l.textContent + mark), '!');
    const heading = await page.$eval('h1', h => h.textContent);
    const both = await page.$$('li');
    const second = await both[1].textContent();
    const input = await page.waitForSelector('#who');
    await input.type('typed');
    await page.keyboard.press('Tab');
    await page.mouse.click(1, 1);
    const value = await page.evaluate((id) => document.getElementById(id).value, 'who');
    const ready = await wait(async () => await page.evaluate('1 + 1'));
    return { items, heading, second, value, ready, none: await page.$('#no'), url: await page.url(),
      title: await page.title(), pages: (await browser.pages()).length };`;
  assert.deepEqual(JSON.parse(await ok({ action: "run", script })), {
    items: ["bread!", "milk!"],
    heading: "Orders",
    second: "milk",
    value: "typed",
    ready: 2,
    none: null,
    url: `${at}/`,
    title: "Helpers",
    pages: 1,
  });
  const held = `
    await page.goto('${at}/', { waitUntil: 'load' });
    const list = await page.evaluateHandle((n) => [...document.querySelectorAll('li')].slice(0, n), 2);
    const first = await page.$('li');
    const read = {
      count: await list.evaluate((l) => l.length),
      first: await first.evaluate((e, mark) => e.textContent + mark, '?'),
      passed: await page.evaluate((e) => e.tagName, first),
      same: (await list.jsonValue()).length,
      tab: await tab.page.title(),
    };
    await page.evaluate(() => {
      const f = document.createElement('iframe');
      f.id = 'in';
      f.srcdoc = '<button onclick="this.textContent=document.title=\\'hit\\'">inner</button>';
      document.body.append(f);
      return new Promise((done) => (f.onload = () => done()));
    });
    const frame = tab.frame('#in');
    await frame.click({ selector: 'button' });
    read.frame = await frame.evaluate((mark) => document.title + mark, '!');
    read.page = (await frame.page().title());
    return read;`;
  assert.deepEqual(JSON.parse(await ok({ action: "run", script: held })), {
    count: 2,
    first: "bread?",
    passed: "LI",
    same: 2,
    tab: "Helpers",
    frame: "hit!",
    page: "Helpers",
  });
});

// React is not a dependency of ours: point REACT_DIR at a folder holding the
// production builds `react.production.min.js` and `react-dom.production.min.js`.
test("a script takes omp's positional forms, and its listener changes, refuses and answers requests", async (t) => {
  const { ok } = await browser(t);
  const web = createServer((req, res) => {
    if (req.url === "/") {
      res.setHeader("content-type", "text/html");
      return res.end(`<title>Held</title><h1 data-k="v">Orders</h1><input id="a"><input id="b">
        <select id="s"><option value="1">one</option><option value="2">two</option></select>`);
    }
    let body = "";
    req.on("data", (d) => (body += d));
    req.on("end", () => res.end(`${req.method} ${req.headers["x-added"] ?? "-"} ${body}`));
  }).listen(0);
  await once(web, "listening");
  t.after(() => {
    web.closeAllConnections();
    web.close();
  });
  const at = `http://127.0.0.1:${web.address().port}`;
  await ok({ action: "open", url: `${at}/` });
  const positional = `
    await tab.goto('${at}/', { waitUntil: 'load' });
    await tab.fill('#a', 'filled');
    await tab.type('#b', 'typed');
    await tab.press('#b', 'Tab');
    await tab.select('#s', '2');
    await tab.waitFor('h1');
    await tab.waitForText('Orders');
    await tab.waitForUrl(/127/);
    await tab.click('h1', { count: 2 });
    return [await tab.text('h1'), await tab.attr('h1', 'data-k'), await tab.value('#a'), await tab.value('#b'),
      await tab.value('#s'), await tab.count('input'), await tab.isVisible('h1'), await tab.evaluate((x) => x + 1, 1),
      await tab.title({}),
      await tab.id(Number((await tab.observe()).match(/\\[([0-9]+)\\]/)[1])).isVisible(), await tab.evaluate({ script: '1 + 1' })];`;
  assert.deepEqual(JSON.parse(await ok({ action: "run", script: positional })), [
    "Orders",
    "v",
    "filled",
    "typed",
    "2",
    2,
    true,
    2,
    "Held",
    true,
    "2",
  ]);
  const tree = `
    const a = await tab.a11y();
    const one = (role) => a.nodes.find((n) => n.role === role);
    await tab.ref(one('textbox').ref).fill('by ref');
    const { ref, depth, ...heading } = one('heading');
    return [heading, /^ +heading "Orders" \\[level=1\\] \\[ref=e\\d+\\]$/m.test(a.text), a.text.split('\\n').length - 1 === a.nodes.length,
      one('RootWebArea').ref ?? null, depth > 0, await tab.value('#a'), (await tab.a11y()).nodes.find((n) => n.role === 'textbox').value];`;
  assert.deepEqual(JSON.parse(await ok({ action: "run", script: tree })), [
    { role: "heading", name: "Orders", state: { level: 1 } },
    true,
    true,
    null,
    true,
    "by ref",
    "by ref",
  ]);
  const held = `
    const seen = [];
    await page.setRequestInterception(true);
    page.on('request', (r) => {
      seen.push(r.method() + ' ' + new URL(r.url()).pathname);
      if (r.url().endsWith('/changed')) return r.continue({ method: 'POST', postData: 'né', headers: { ...r.headers(), 'x-added': 'yes' } });
      if (r.url().endsWith('/refused')) return r.abort();
      if (r.url().endsWith('/answered')) return r.respond({ status: 201, contentType: 'text/plain', body: 'made up é' });
      if (r.url().endsWith('/away')) return r.continue({ url: 'http://example.invalid/' });
      r.continue();
    });
    await page.goto('${at}/', { waitUntil: 'load' });
    const got = await page.evaluate(async () => {
      const one = async (path) => { try { const r = await fetch(path); return r.status + ' ' + (await r.text()) } catch (e) { return e.name } };
      return [await one('/changed'), await one('/refused'), await one('/answered'), await one('/plain')];
    });
    const away = await page.evaluate(() => fetch('/away').then(() => 'went', (e) => e.name));
    await page.setRequestInterception(false);
    const after = await page.evaluate(async () => (await fetch('/refused')).status);
    return { got, away, seen: seen.filter((s) => !s.endsWith('.ico')), after };`;
  const said = await ok({ action: "run", script: held });
  assert.deepEqual(JSON.parse(said), {
    got: ["200 POST yes né", "TypeError", "201 made up é", "200 GET - "],
    away: "TypeError",
    // With interception off again the listener still hears requests.
    seen: [
      "GET /",
      "GET /changed",
      "GET /refused",
      "GET /answered",
      "GET /plain",
      "GET /away",
      "GET /refused",
    ],
    after: 200,
  });
});

test(
  "the tree of a real React, after it has changed",
  { skip: !process.env.REACT_DIR },
  async (t) => {
    const file = (name) => readFileSync(join(process.env.REACT_DIR, name), "utf8");
    const web = createServer((req, res) => {
      if (req.url === "/react.js") return res.end(file("react.production.min.js"));
      if (req.url === "/dom.js") return res.end(file("react-dom.production.min.js"));
      res.setHeader("content-type", "text/html");
      if (req.url === "/wait")
        return res.end(`<title>Wait</title><div id="root"></div><script src="/react.js"></script><script src="/dom.js"></script><script>
const h = React.createElement;
const Never = React.lazy(() => new Promise(() => {}));
const Now = () => h('p', null, 'here');
function Page() { return h('div', null, h(React.Suspense, { fallback: 'soon' }, h(Never)), h(React.Suspense, { fallback: 'no' }, h(Now))); }
ReactDOM.createRoot(document.getElementById('root')).render(h(Page));
</script>`);
      res.end(`<title>Real</title><div id="root"></div><script src="/react.js"></script><script src="/dom.js"></script><script>
const h = React.createElement;
function Item({ label }) { return h('li', null, label); }
class Total extends React.Component { state = { sum: 7 }; render() { return h('p', null, this.state.sum); } }
function App() {
  const [items, setItems] = React.useState(['one']);
  return h('div', null, h('button', { onClick: () => setItems([...items, 'two']) }, 'Add'),
    h('ul', null, items.map((i) => h(Item, { key: i, label: i }))), h(Total));
}
ReactDOM.createRoot(document.getElementById('root')).render(h(App));
</script>`);
    });
    web.listen(0);
    await once(web, "listening");
    t.after(() => {
      web.closeAllConnections();
      web.close();
    });
    const { ok } = await browser(t);
    await ok({ action: "open", url: `http://127.0.0.1:${web.address().port}/` });
    await ok({ action: "wait", text: "Add" });
    assert.equal(await ok({ action: "react_tree" }), 'App\n  Item label="one"\n  Total');
    await ok({ action: "click", selector: "button" });
    await ok({ action: "wait", text: "two" });
    assert.equal(
      await ok({ action: "react_tree" }),
      'App\n  Item label="one"\n  Item label="two"\n  Total',
    );
    assert.match(await ok({ action: "react_inspect", key: "App" }), /state: \[\["one","two"\]\]/);
    assert.match(await ok({ action: "react_inspect", key: "Total" }), /state: \{"sum":7\}/);
    assert.match(
      await ok({ action: "react_inspect", key: "Item" }),
      /props: \{"label":"one"\}[^]*"two"/,
    );
    assert.match(await ok({ action: "react_renders" }), /call react_enable first/);
    await ok({ action: "react_enable" });
    await ok({ action: "wait", text: "Add" });
    assert.equal(
      await ok({ action: "react_renders", reset: true }),
      "1 commit(s)\nApp: 1\nItem: 1\nTotal: 1",
    );
    await ok({ action: "click", selector: "button" });
    await ok({ action: "wait", text: "two" });
    assert.equal(await ok({ action: "react_renders" }), "1 commit(s)\nItem: 2\nApp: 1\nTotal: 1");
    await ok({ action: "open", url: `http://127.0.0.1:${web.address().port}/wait` });
    await ok({ action: "wait", text: "soon" });
    assert.equal(
      await ok({ action: "react_suspense" }),
      "Suspense in Page: showing its fallback\nSuspense in Page: showing its content",
    );
  },
);

// A judge that picks the element whose line holds a word of the intent, and
// finds a claim true where the screen has its last word.
const judge = (body) => {
  const [system, asked] = body.messages.map((m) => m.content);
  const word = asked.split("\n", 1)[0].split(" ").at(-1);
  if (system.includes('"holds"')) {
    const holds = asked.slice(asked.indexOf("Screen:")).includes(word);
    return { say: JSON.stringify({ holds, reason: `looked for ${word}` }) };
  }
  const line = asked.split("\n").find((l) => l.startsWith("[") && l.includes(word));
  return { say: JSON.stringify({ index: line ? Number(line.slice(1, line.indexOf("]"))) : -1 }) };
};

test("act and expect ask the judge which element is meant and whether a claim holds", async (t) => {
  const l = await lab(t, Array(8).fill(judge));
  const web = createServer((req, res) => {
    res.setHeader("content-type", "text/html");
    res.end(`<title>Judged</title><input aria-label="Name"><button onclick="out.textContent='sent '+
      document.querySelector('input').value">Send</button><p id="out">waiting</p>`);
  }).listen(0);
  await once(web, "listening");
  t.after(() => {
    web.closeAllConnections();
    web.close();
  });
  const settings = {
    act: { enabled: "on" },
    models: { judge: "fake/weigher" },
    providers: { fake: { url: l.url } },
  };
  const s = server(t, ["--web", "--network", "local"], { settings });
  const offered = (await s.raw("tools/list", {})).tools.find((x) => x.name === "browser");
  assert.ok(offered.inputSchema.properties.action.enum.includes("act"));
  const ok = async (args) => {
    const r = await s.call("browser", args);
    assert.equal(r.bad, false, r.text);
    return r.text;
  };
  await ok({ action: "open", url: `http://127.0.0.1:${web.address().port}/` });
  await ok({ action: "act", text: "where I write my Name", value: "Ada" });
  await ok({ action: "act", text: "the button that says Send" });
  assert.equal(await ok({ action: "text", selector: "#out" }), "sent Ada");
  assert.match(await ok({ action: "expect", text: "it says Ada" }), /"holds":true/);
  assert.match(
    (await s.call("browser", { action: "expect", text: "it says Bob" })).text,
    /does not hold/,
  );
  assert.match(
    (await s.call("browser", { action: "act", text: "press Cancel" })).text,
    /no element/,
  );
  await ok({
    action: "run",
    script: "await tab.act('the Send button'); await tab.expect('it says sent')",
  });
  assert.ok(l.asked.every((a) => a.body.model === "weigher"));

  const off = server(t, ["--web", "--network", "local"], {});
  const without = (await off.raw("tools/list", {})).tools.find((x) => x.name === "browser");
  assert.ok(!without.inputSchema.properties.action.enum.includes("act"));
  await off.call("browser", { action: "open", url: `http://127.0.0.1:${web.address().port}/` });
  assert.match((await off.call("browser", { action: "act", text: "Send" })).text, /act is off/);
});
