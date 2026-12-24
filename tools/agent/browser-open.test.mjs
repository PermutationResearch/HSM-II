// What `open` asks of one tab, and what scripts can make of it, with a real Chromium.
//   blood build -o agent && node --test browser-open.test.mjs
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createSecure } from "node:https";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";

/** A page on two names, which notes every request that reaches it by name. */
async function site(t) {
  const hit = [];
  const handle = (req, res) => {
    const host = req.headers.host.split(":")[0];
    hit.push(`${host}${req.url}`);
    res.setHeader("content-type", "text/html");
    res.setHeader("access-control-allow-origin", "*");
    const port = web.address().port;
    if (req.url === "/away") {
      res.writeHead(302, { location: `http://localhost:${port}/landed` });
      return res.end();
    }
    res.end(
      `<title>Open ${host}</title><p id="s"></p><script>s.textContent = window.early || 'late'</script>`,
    );
  };
  const web = createServer(handle);
  web.on("upgrade", (req, socket) => {
    hit.push(`${req.headers.host.split(":")[0]} socket`);
    const accept = createHash("sha1")
      .update(`${req.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest("base64");
    socket.write(
      `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
    socket.on("error", () => {});
  });
  web.listen(0);
  await once(web, "listening");
  t.after(() => {
    web.closeAllConnections();
    web.close();
  });
  return { port: web.address().port, hit, handle };
}

async function browser(t, settings = {}) {
  const s = server(t, ["--network", "local"], { settings });
  const call = (args) => s.call("browser", args);
  const ok = async (args) => {
    const r = await call(args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  t.after(async () => {
    // The server may be gone already; the keeper ends with it then.
    await call({ action: "close", all: true }).catch(() => {});
  });
  return { s, call, ok };
}

const reach = (url) => `fetch('${url}', {mode:'no-cors'}).then(() => 'reached', () => 'stopped')`;

test("a tab's screen and first scripts are its own", async (t) => {
  const { port } = await site(t);
  const { s, ok } = await browser(t);
  writeFileSync(join(s.src, "first.js"), "window.early = 'file'");
  await ok({
    action: "open",
    url: `http://127.0.0.1:${port}/`,
    width: 500,
    height: 400,
    scale: 2,
    init_scripts: ["first.js", "window.also = 'inline'"],
  });
  assert.equal(
    await ok({ action: "evaluate", script: "[innerWidth, devicePixelRatio, early, also].join()" }),
    "500,2,file,inline",
  );
  await ok({ action: "open", name: "other", url: `http://127.0.0.1:${port}/` });
  assert.equal(
    await ok({
      action: "evaluate",
      name: "other",
      script: "[innerWidth === 500, typeof early].join()",
    }),
    "false,undefined",
  );
});

test("allowed_domains holds redirects, subresources, popups, sockets and other writings", async (t) => {
  const { port, hit } = await site(t);
  const { call, ok } = await browser(t);
  await ok({ action: "open", url: `http://127.0.0.1:${port}/`, allowed_domains: ["127.0.0.1"] });
  const run = (script) => ok({ action: "evaluate", script });
  assert.equal(await run(reach(`http://127.0.0.1:${port}/yes`)), "reached");
  assert.equal(await run(reach(`http://localhost:${port}/sub`)), "stopped");
  // The same address in another writing is the same address to Chrome.
  assert.equal(await run(reach(`http://2130706433:${port}/number`)), "reached");
  assert.equal(await run(reach(`http://[::1]:${port}/six`)), "stopped");
  assert.equal(await run(reach(`http://127.0.0.1.nip.io:${port}/name`)), "stopped");
  assert.equal(await run(reach(`http://127.0.0.1:${port}/away`)), "stopped");
  assert.match(
    (await call({ action: "open", url: `http://127.0.0.1:${port}/away` })).text,
    /BLOCKED/,
  );
  assert.match(
    (await call({ action: "open", url: `http://localhost:${port}/direct` })).text,
    /BLOCKED|TUNNEL/,
  );
  await ok({ action: "open", url: `http://127.0.0.1:${port}/` });
  await run(
    `new Promise((done) => { const w = new WebSocket('ws://localhost:${port}/'); w.onopen = w.onerror = () => done() })`,
  );
  await run(
    `window.open('http://localhost:${port}/popup'); new Image().src = 'http://localhost:${port}/pixel'`,
  );
  await run(
    `const f = document.body.appendChild(document.createElement('iframe')); f.src = 'http://localhost:${port}/frame'`,
  );
  await run(`navigator.sendBeacon('http://localhost:${port}/beacon', 'x')`);
  await new Promise((r) => setTimeout(r, 2000));
  assert.deepEqual(
    hit.filter((h) => !h.startsWith("127.0.0.1/")),
    [],
  );
  // A tab without the list is not held by it.
  await ok({ action: "open", name: "free", url: `http://localhost:${port}/free` });
  assert.ok(hit.includes("localhost/free"));
});

test("insecure passes a certificate nothing vouches for, in that tab only", async (t) => {
  const { handle } = await site(t);
  const dir = mkdtempSync(join(tmpdir(), "cert-"));
  execFileSync(
    "openssl",
    [
      "req",
      "-x509",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-days",
      "1",
      "-subj",
      "/CN=localhost",
      "-keyout",
      "k.pem",
      "-out",
      "c.pem",
    ],
    { cwd: dir, stdio: "pipe" },
  );
  const secure = createSecure(
    { key: readFileSync(join(dir, "k.pem")), cert: readFileSync(join(dir, "c.pem")) },
    handle,
  );
  secure.listen(0);
  await once(secure, "listening");
  t.after(() => {
    secure.closeAllConnections();
    secure.close();
  });
  const url = `https://127.0.0.1:${secure.address().port}/`;
  const { call, ok } = await browser(t);
  assert.match((await call({ action: "open", url })).text, /ERR_CERT/);
  assert.match(await ok({ action: "open", url, insecure: true }), /Open 127/);
  assert.match((await call({ action: "open", name: "strict", url })).text, /ERR_CERT/);
});

test("a tab opened to persist keeps the browser after its chat", async (t) => {
  const { port } = await site(t);
  const { s, ok } = await browser(t);
  await ok({ action: "open", url: `http://127.0.0.1:${port}/`, persist: true });
  const [debug] = readFileSync(join(s.root, "desk/browser/ports"), "utf8").split("\n").slice(1);
  s.child.kill();
  await new Promise((r) => setTimeout(r, 2500));
  const tabs = await (await fetch(`http://127.0.0.1:${debug}/json/list`)).json();
  assert.ok(tabs.some((x) => x.title === "Open 127.0.0.1"));
  writeFileSync(join(s.root, "desk/browser/stop"), "");
});

test("scripts make pages, size them, and wait for navigations and responses", async (t) => {
  const web = createServer((req, res) => {
    if (req.url === "/data") {
      res.setHeader("content-type", "application/json");
      return setTimeout(() => res.end('{"n":42}'), 300);
    }
    res.setHeader("content-type", "text/html");
    res.end(`<title>${req.url}</title><a id="next" href="/next">next</a>
<button onclick="fetch('/data', {method:'POST', body:'hi'})">get</button>
<button id="push" onclick="history.pushState({}, '', '/pushed')">push</button>`);
  });
  web.listen(0);
  await once(web, "listening");
  t.after(() => {
    web.closeAllConnections();
    web.close();
  });
  const at = `http://127.0.0.1:${web.address().port}`;
  const { ok, call } = await browser(t);
  await ok({ action: "open", url: `${at}/`, allowed_domains: ["127.0.0.1"] });
  const run = async (script) => JSON.parse(await ok({ action: "run", script }));
  assert.deepEqual(
    await run(`const [r] = await Promise.all([page.waitForResponse('/data'), page.click('button')]);
      return [r.status(), r.ok(), r.request().method(), r.request().postData(), await r.json(), r.headers()['content-type']]`),
    [200, true, "POST", "hi", { n: 42 }, "application/json"],
  );
  assert.deepEqual(
    await run(`await Promise.all([page.waitForNavigation(), page.click('#next')]);
      const first = await page.title();
      await Promise.all([page.waitForNavigation(), page.click('#push')]);
      return [first, await page.url()]`),
    ["/next", `${at}/pushed`],
  );
  assert.deepEqual(
    await run(`await page.setViewport({ width: 333, height: 444, deviceScaleFactor: 2 });
      const other = await browser.newPage();
      await other.goto('${at}/other');
      await other.setViewport({ width: 222, height: 222 });
      const held = await other.evaluate("fetch('http://localhost:${web.address().port}/x').then(() => 'reached', () => 'stopped')");
      const made = [await other.title(), await other.evaluate(() => innerWidth), await page.evaluate(() => innerWidth), held, (await browser.pages()).length];
      await other.close();
      return [...made, (await browser.pages()).length]`),
    ["/other", 222, 333, "stopped", 2, 1],
  );
  // The size stays with the tab after the script.
  assert.equal(
    await ok({ action: "evaluate", script: "innerWidth + ' ' + devicePixelRatio" }),
    "333 2",
  );
  assert.equal(await run("return (await browser.pages()).length"), 1);
  assert.match(
    (
      await call({
        action: "run",
        script: "await page.waitForResponse('/never', { timeout: 500 })",
      })
    ).text,
    /no such response/,
  );
});
