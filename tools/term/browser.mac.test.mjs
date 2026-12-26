// The browser panes against the real WebKit view, on a Mac, with nobody watching:
//   bash term/build.sh --test   (in tools/, then)
//   node --test term/browser.mac.test.mjs
// It opens a terminal window of its own with its own home, and closes it.
// BTERM names another build; BT_TEST_TMP a short directory to work in.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";

const BTERM =
  process.env.BTERM ??
  path.join(
    process.env.HSM_TERM_WORK ?? path.join(import.meta.dirname, "build"),
    "Blood Terminal.app/Contents/MacOS/bterm",
  );
const KEEP = path.join(path.dirname(BTERM), "keep");
const skip =
  (process.platform !== "darwin" && "needs macOS's WebKit") ||
  (!existsSync(BTERM) && `no built app at ${BTERM}`);
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

async function until(what, says, ms = 20_000) {
  const end = Date.now() + ms;
  let last;
  for (;;) {
    last = await what();
    if (last === true) return;
    assert.ok(Date.now() < end, `${says} did not happen (last: ${last})`);
    await sleep(200);
  }
}

// The pages, served by a process of their own so that waiting here does not stop it.
const SERVER = `
const http = require("node:http");
const page = (title, body) => "<!doctype html><title>" + title + "</title><body>" + body;
const s = http.createServer((q, r) => {
  if (q.url === "/file.bin") {
    r.writeHead(200, { "content-type": "application/octet-stream", "content-disposition": "attachment; filename=file.bin" });
    return r.end("downloaded bytes");
  }
  r.writeHead(200, { "content-type": "text/html" });
  if (q.url === "/second") return r.end(page("Second", "<h1>second page</h1>"));
  r.end(page("First", '<button id=b onclick="document.title=\\'Clicked\\'">Press</button><input id=i placeholder="Your name"><p>a needle here</p><a id=n href=/second target=_blank>new window</a> <a id=f href=/file.bin>file</a>'));
});
s.listen(0, "127.0.0.1", () => console.log(s.address().port));
`;

test("browser panes with the real view", { skip, timeout: 400_000 }, async (t) => {
  const root = mkdtempSync(path.join(process.env.BT_TEST_TMP ?? "/tmp", "bw-"));
  const env = {
    HOME: root,
    PATH: process.env.PATH,
    SHELL: "/bin/sh",
    PWD: root,
    XDG_CONFIG_HOME: path.join(root, "config"),
    HSM_TERM_DIR: path.join(root, "state"),
    HSM_KEEP_DIR: path.join(root, "keep"),
  };
  const server = spawn(process.execPath, ["-e", SERVER], { stdio: ["ignore", "pipe", "inherit"] });
  const port = await new Promise((done) => server.stdout.once("data", (d) => done(`${d}`.trim())));
  const site = `127.0.0.1:${port}`;
  // macOS checks a new build when it first starts, which can take long.
  spawnSync(BTERM, ["--help"], { env, timeout: 90_000 });
  let log = "";
  const app = spawn(BTERM, [], { env, cwd: root, stdio: ["ignore", "pipe", "pipe"] });
  for (const s of [app.stdout, app.stderr]) s.on("data", (d) => (log += d));
  const ctl = (...words) =>
    spawnSync(BTERM, ["ctl", ...words], { env, cwd: root, encoding: "utf8", timeout: 45_000 });
  const ok = (...words) => {
    const r = ctl(...words);
    assert.equal(r.status, 0, `ctl ${words.join(" ")}: ${r.stderr}${log}`);
    return r.stdout.trim();
  };
  t.after(async () => {
    ctl("quit");
    await sleep(2000);
    app.kill("SIGKILL");
    server.kill();
    if (existsSync(env.HSM_KEEP_DIR))
      for (const k of JSON.parse(execFileSync(KEEP, ["list", "--json"], { env, encoding: "utf8" })))
        spawnSync(KEEP, ["end", k.name], { env });
    rmSync(root, { recursive: true, force: true });
  });
  await until(() => ctl("ls").status === 0, `the app's answer ${log}`);

  // An extension, loaded before any page is made.
  const version = execFileSync("sw_vers", ["-productVersion"], { encoding: "utf8" }).trim();
  const [major, minor = 0] = version.split(".").map(Number);
  const extensions = major > 15 || (major === 15 && minor >= 4);
  if (extensions) {
    const ext = path.join(root, "ext");
    mkdirSync(ext);
    writeFileSync(
      path.join(ext, "manifest.json"),
      JSON.stringify({
        manifest_version: 3,
        name: "mark",
        version: "1",
        content_scripts: [{ matches: ["http://127.0.0.1/*"], js: ["mark.js"] }],
      }),
    );
    writeFileSync(path.join(ext, "mark.js"), "document.documentElement.dataset.marked = 'yes';\n");
    await t.test("an unpacked WebExtension runs on a page", () => {
      assert.equal(ok("browser", "extension", ext), "loaded");
    });
  }

  let pane;
  await t.test("a pane opens a page and tells its title", async () => {
    ok("browser", "downloads", path.join(root, "got"));
    pane = ok("browser", "open", site, "--profile", "one");
    // The first page also starts the web process.
    await until(
      () => ok("browser", "ls").includes("First") || ok("browser", "ls"),
      "the title",
      60_000,
    );
  });
  /** Each step starts from the first page, whatever the one before left open. */
  const afresh = async () => {
    ctl("browser", "dialog", pane, "dismiss");
    ok("browser", "goto", pane, site);
    // The previous document can also be titled First.
    ok("browser", "wait", pane);
    await until(
      () => ctl("browser", "eval", pane, "document.title").stdout.trim() === "First" || "not yet",
      "the first page again",
    );
  };
  const js = (code) => ok("browser", "eval", pane, code);

  if (extensions)
    await t.test("the extension marked the page", async () => {
      await until(
        () => js("document.documentElement.dataset.marked||''") === "yes" || "unmarked",
        "the mark",
      );
    });

  await t.test("snapshot, act, eval and pick", () => {
    const seen = ok("browser", "snapshot", pane);
    const press = seen.split("\n").find((l) => l.includes("button") && l.includes("Press"));
    const name = seen.split("\n").find((l) => l.includes("input") && l.includes("Your name"));
    assert.ok(press && name, seen);
    ok("browser", "act", pane, "type", name.split(" ")[0], 'Ada "the first"');
    assert.equal(js("document.getElementById('i').value"), 'Ada "the first"');
    ok("browser", "pick", pane);
    ok("browser", "act", pane, "click", press.split(" ")[0]);
    assert.equal(ok("browser", "picked", pane), "#b");
    assert.equal(js("document.title"), "First", "a picking click does not press");
    ok("browser", "act", pane, "click", press.split(" ")[0]);
    assert.equal(js("document.title"), "Clicked");
    assert.match(ctl("browser", "eval", pane, "nope()").stderr, /nope/);
  });

  await t.test("console, requests, a waited promise, real keys and clicks", async () => {
    js(
      "console.warn('careful', {n: 1}); fetch('/second').then(r => r.status); setTimeout(() => { throw new Error('oops') }, 0); 1",
    );
    await until(
      () =>
        ok("browser", "console", pane).includes('warn careful {"n":1}') ||
        ok("browser", "console", pane),
      "the warning",
    );
    await until(
      () => ok("browser", "console", pane).includes("oops") || "not yet",
      "the uncaught error",
    );
    await until(
      () =>
        ok("browser", "requests", pane).includes(`GET 200 http://${site}/second`) ||
        ok("browser", "requests", pane),
      "the request",
    );
    js(
      "fetch('/second', { method: 'POST', headers: { 'x-asked': 'me' }, body: 'the question' }).then(r => r.text())",
    );
    await until(
      () => ok("browser", "requests", pane).includes("POST 200") || ok("browser", "requests", pane),
      "the posted request",
    );
    const number = ok("browser", "requests", pane)
      .split("\n")
      .find((l) => l.includes("POST 200"))
      .split(" ")[0];
    const whole = ok("browser", "request", pane, number);
    for (const part of [
      "> x-asked: me",
      ">> the question",
      "< content-type: text/html",
      "<< <!doctype html><title>Second",
    ])
      assert.ok(whole.includes(part), whole);
    assert.equal(js("new Promise(done => setTimeout(() => done('later'), 50))"), "later");
    js(
      "window.got = []; for (const k of ['keydown','mousedown']) addEventListener(k, e => got.push(k + ' ' + e.isTrusted + ' ' + (e.key || ''))); document.getElementById('i').focus(); document.getElementById('i').value = ''; 1",
    );
    ok("browser", "key", pane, "z");
    await until(
      () => js("document.getElementById('i').value") === "z" || js("got.join()"),
      "the key",
    );
    assert.match(js("got.join()"), /keydown true z/);
    const [x, y] = js(
      "const r = document.getElementById('i').getBoundingClientRect(); Math.round(r.x + 3) + ' ' + Math.round(r.y + 3)",
    ).split(" ");
    ok("browser", "mouse", pane, "click", x, y);
    await until(() => js("got.join()").includes("mousedown true") || js("got.join()"), "the click");
  });

  await t.test("a dialog is answered, a file chosen, a PDF and a recording made", async () => {
    await afresh();
    js("window.said = 'waiting'; setTimeout(() => { said = String(confirm('Sure?')) }, 0); 1");
    await until(
      () => ok("browser", "dialogs", pane).includes("confirm Sure?") || "not yet",
      "the question",
    );
    ok("browser", "dialog", pane, "accept");
    await until(() => js("said") === "true" || js("said"), "the answer");
    writeFileSync(path.join(root, "give.txt"), "given");
    js(
      "const f = document.createElement('input'); f.type = 'file'; f.id = 'up'; f.dataset.btRef = '99'; f.onchange = () => { window.gave = f.files[0].name }; document.body.appendChild(f); 1",
    );
    ok("browser", "upload", pane, "99", path.join(root, "give.txt"));
    await until(() => js("window.gave || ''") === "give.txt" || "not yet", "the file");
    ok("browser", "pdf", pane, path.join(root, "page.pdf"));
    assert.equal(readFileSync(path.join(root, "page.pdf")).subarray(0, 4).toString(), "%PDF");
    ok("browser", "record", pane, "start", path.join(root, "page.mov"));
    await sleep(1500);
    ok("browser", "record", pane, "stop");
    assert.ok(readFileSync(path.join(root, "page.mov")).length > 500);
  });

  await t.test("find on the page", async () => {
    await afresh();
    ok("browser", "find", pane, "needle");
    await until(() => ok("browser", "found") === "yes" || "no", "the needle");
    ok("browser", "find", pane, "haystack-not-there");
    await sleep(1500);
    assert.equal(ok("browser", "found"), "no");
  });

  await t.test("sound plays in the pane, and the inspector opens", async () => {
    await afresh();
    const sound = path.join(root, "said.m4a");
    execFileSync("say", ["-o", sound, "one two three"]);
    ok("browser", "goto", pane, `file://${sound}`);
    await until(
      () =>
        ok(
          "browser",
          "eval",
          pane,
          "String(document.querySelector('video,audio')?.duration > 0)",
        ).includes("true") || "no",
      "a player",
    );
    ok("browser", "inspect", pane);
  });

  await t.test("a capture is a PNG of the page", async () => {
    await afresh();
    const shot = path.join(root, "shot.png");
    ok("browser", "capture", pane, shot);
    const bytes = readFileSync(shot);
    assert.equal(bytes.subarray(1, 4).toString(), "PNG");
    assert.ok(bytes.readUInt32BE(16) > 100 && bytes.readUInt32BE(20) > 100, "it has a size");
  });

  await t.test("a link for a new window opens a tab; back and forward", async () => {
    await afresh();
    js("document.getElementById('n').click()");
    await until(() => ok("browser", "ls").includes("Second") || ok("browser", "ls"), "the tab");
    assert.equal(ok("browser", "ls").split("\n").length, 2);
    ok("browser", "close-tab", pane, "2");
    ok("browser", "goto", pane, `${site}/second`);
    await until(() => js("document.title") === "Second" || "not yet", "the second page");
    ok("browser", "back", pane);
    await until(() => ["First", "Clicked"].includes(js("document.title")) || "not yet", "back");
    ok("browser", "forward", pane);
    await until(() => js("document.title") === "Second" || "not yet", "forward");
    ok("browser", "back", pane);
    await until(
      () => js("!!document.getElementById('f')") === "1" || js("!!document.getElementById('f')"),
      "back again",
    );
  });

  await t.test("a download is saved", async () => {
    await afresh();
    js("document.getElementById('f').click()");
    await until(
      () => ok("browser", "log").includes("done") || ok("browser", "log"),
      "the download",
    );
    assert.equal(readFileSync(path.join(root, "got/file.bin"), "utf8"), "downloaded bytes");
  });

  await t.test("profiles keep their cookies apart", async () => {
    await afresh();
    js(`document.cookie='who=one-${port}; max-age=60'`);
    const other = ok("browser", "open", site, "--profile", "two", "--down");
    const read = (p) => ok("browser", "eval", p, "document.cookie");
    ok("browser", "wait", other);
    assert.equal(ok("browser", "eval", other, "document.title"), "First");
    assert.doesNotMatch(read(other), new RegExp(`who=one-${port}`));
    ok("browser", "eval", other, `document.cookie='who=two-${port}; max-age=60'`);
    assert.match(read(other), new RegExp(`who=two-${port}`));
    assert.match(read(pane), new RegExp(`who=one-${port}`));
    assert.doesNotMatch(read(pane), new RegExp(`who=two-${port}`));
    ok("close-pane", other);
  });

  await t.test("a page opened without a profile has neither cookies nor extensions", async () => {
    await afresh();
    js(`document.cookie='who=one-${port}; max-age=60'`);
    const agents = ok("browser", "open", site, "--down");
    ok("browser", "wait", agents);
    assert.equal(ok("browser", "eval", agents, "document.title"), "First");
    assert.doesNotMatch(ok("browser", "eval", agents, "document.cookie"), /who=(one|two)-/);
    assert.equal(
      ok("browser", "eval", agents, "document.documentElement.dataset.marked || ''"),
      "",
    );
    ok("close-pane", agents);
  });

  if (extensions)
    await t.test("an extension is taken out, and added again as a zip", async () => {
      const marked = () => js("document.documentElement.dataset.marked || ''");
      const ext = path.join(root, "ext");
      assert.equal(ok("browser", "extension", "remove", ext), "removed");
      await afresh();
      await new Promise((done) => setTimeout(done, 500));
      assert.equal(marked(), "");
      const zip = path.join(root, "ext.zip");
      execFileSync("/usr/bin/zip", ["-qj", zip, "manifest.json", "mark.js"], { cwd: ext });
      assert.equal(ok("browser", "extension", "add", zip), "loaded");
      await afresh();
      await until(() => marked() === "yes" || "not yet", "the mark of the zipped extension");
    });

  await t.test("a canvas pane saves what is drawn", async () => {
    const file = path.join(root, "plan.canvas");
    writeFileSync(file, '{"items":[{"kind":"text","x":10,"y":20,"text":"hello"}]}');
    const board = ok("browser", "canvas", file, "--down");
    const on = (code) => ok("browser", "eval", board, code);
    await until(
      () => ctl("browser", "eval", board, "doc.items.length").stdout.trim() === "1" || "not loaded",
      "the board",
    );
    // A box drawn with the pointer.
    on(`document.getElementById("rect").click();
      const at = (type, x, y) => document.getElementById("board").dispatchEvent(new PointerEvent(type, { clientX: x, clientY: y, bubbles: true }));
      at("pointerdown", 60, 80); at("pointermove", 160, 140); at("pointerup", 160, 140); 1`);
    await until(
      () => readFileSync(file, "utf8").includes('"kind":"rect"') || readFileSync(file, "utf8"),
      "the save",
    );
    const saved = JSON.parse(readFileSync(file, "utf8"));
    assert.equal(saved.items.length, 2);
    assert.equal(saved.items[1].w, 100);
    ok("close-pane", board);
  });

  await t.test("the pane can be closed", async () => {
    ok("close-pane", pane);
    await until(() => ok("browser", "ls") === "" || "listed", "it to leave the list");
  });
});

test(
  "Option as Alt and the Mac editing keys reach the program",
  { skip, timeout: 120_000 },
  async (t) => {
    const root = mkdtempSync(path.join(process.env.BT_TEST_TMP ?? "/tmp", "bk-"));
    const env = {
      HOME: root,
      PATH: process.env.PATH,
      SHELL: "/bin/sh",
      PWD: root,
      XDG_CONFIG_HOME: path.join(root, "config"),
      HSM_TERM_DIR: path.join(root, "state"),
      HSM_KEEP_DIR: path.join(root, "keep"),
    };
    const app = spawn(BTERM, ["--headless"], { env, cwd: root, stdio: "ignore" });
    const ctl = (...words) =>
      spawnSync(BTERM, ["ctl", ...words], { env, cwd: root, encoding: "utf8", timeout: 45_000 });
    t.after(async () => {
      ctl("quit");
      await sleep(2000);
      app.kill("SIGKILL");
      if (existsSync(env.HSM_KEEP_DIR))
        for (const k of JSON.parse(
          execFileSync(KEEP, ["list", "--json"], { env, encoding: "utf8" }),
        ))
          spawnSync(KEEP, ["end", k.name], { env });
      rmSync(root, { recursive: true, force: true });
    });
    const shown = (word) => () => {
      const said = ctl("view", "1.1").stdout;
      return said.includes(word) || said;
    };
    await until(shown("$"), "a prompt");
    assert.equal(ctl("set", "option_as_alt", "true").status, 0);
    // The bytes each key sends, as the program reads them.
    ctl(
      "type",
      "1.1",
      "clear; stty raw -echo; echo rea''dy; dd bs=1 count=5 2>/dev/null | od -An -tx1; stty sane",
      "--enter",
    );
    await until(shown("ready"), "a reader");
    for (const key of ["cmd+left", "cmd+right", "cmd+backspace", "alt+b"]) ctl("press", key);
    await until(shown("01  05  15  1b  62"), "the bytes");
  },
);
