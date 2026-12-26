// The person's choices of browser: a configured address, a WebKit, cmux, and
// what happens to our own tabs.
//   blood build -o agent && node --test browser-modes.test.mjs
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { attachedPort, chrome, x11 } from "./browser-bench.mjs";
import { lab, BIN } from "./chat-bench.mjs";
import { server } from "./hands-bench.mjs";

const PAGE = `<title>Shop</title><h1>Order</h1><input id="q" aria-label="What"><button onclick="document.title='pressed '+q.value;console.log('sold')">Send</button>
<select id="s"><option value="a">Apple</option><option value="p">Pear</option></select><input type="checkbox" id="c"><a href="/next">Next</a>`;

async function site(t, page = PAGE) {
  const hit = [];
  const web = createServer((req, res) => {
    hit.push(req.url);
    res.setHeader("content-type", "text/html");
    res.end(page);
  });
  web.listen(0);
  await once(web, "listening");
  t.after(() => {
    web.closeAllConnections();
    web.close();
  });
  return { at: `http://127.0.0.1:${web.address().port}`, hit };
}

function folder(t) {
  const dir = mkdtempSync(join(homedir(), ".modes-"));
  t.after(() => rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }));
  return dir;
}

function browser(t, settings = {}, { more = ["--network", "local"], env = {} } = {}) {
  const s = server(t, more, { settings, env });
  const call = (args) => s.call("browser", args);
  const ok = async (args) => {
    const r = await call(args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  t.after(async () => {
    await call({ action: "close", all: true }).catch(() => {});
  });
  return { s, call, ok };
}

const wait = (ms) => new Promise((r) => setTimeout(r, ms));

test("pictures are kept in screenshotDir, and an unused tab is closed", async (t) => {
  const { at } = await site(t);
  const shots = join(folder(t), "shots");
  const { call, ok } = browser(t, { browser: { screenshotDir: shots, idleCloseSec: 2 } });
  await ok({ action: "open", url: at });
  await ok({ action: "open", name: "stays", url: at, persist: true });
  await ok({ action: "screenshot" });
  await ok({ action: "screenshot", path: "here.png" });
  assert.deepEqual(
    readdirSync(shots)
      .map((n) => n.split(".").pop())
      .sort(),
    ["jpg", "png"],
  );
  await wait(5000);
  assert.match((await call({ action: "title" })).text, /there is no tab main/);
  assert.equal(await ok({ action: "title", name: "stays" }), "Shop");
});

test("headed shows the window for one open, whatever headless says", x11, async (t) => {
  const { at } = await site(t);
  const x = spawn("Xvfb", ["-displayfd", "3", "-screen", "0", "1000x700x24"], {
    stdio: ["ignore", "ignore", "ignore", "pipe"],
  });
  t.after(() => x.kill());
  const [n] = await once(x.stdio[3], "data");
  const env = { DISPLAY: `:${String(n).trim()}` };
  const { ok } = browser(t, {}, { env });
  const agent = () => ok({ action: "evaluate", script: "navigator.userAgent" });
  await ok({ action: "open", url: at });
  assert.match(await agent(), /Headless/);
  await ok({ action: "open", url: at, headed: true });
  assert.doesNotMatch(await agent(), /Headless/);
});

test("an open that names no browser goes to browser.cdpUrl", async (t) => {
  const { at } = await site(t);
  const cdpUrl = `http://127.0.0.1:${await attachedPort(t)}`;
  const settings = { browser: { cdpUrl } };
  const closed = browser(t, settings);
  assert.match(await closed.ok({ action: "open", url: at }), /needs the network `all`/);
  const { s, ok } = browser(t, settings, { more: ["--network", "all", "--answering"] });
  const asked = s.answer("y");
  await ok({ action: "open", url: `${at}/theirs` });
  assert.match(await asked, /your own browser at/);
  const listed = await (await fetch(`${cdpUrl}/json/list`)).json();
  assert.ok(listed.some((p) => p.url === `${at}/theirs`));
});

test("a turn that is over freezes our tabs, and the next use wakes them", async (t) => {
  const page = `<title>Busy</title><script>setInterval(() => fetch('/beat'), 100)</script>`;
  for (const freezes of [true, false]) {
    const web = await site(t, page);
    const l = await lab(t, [
      { calls: [["browser", { action: "open", url: web.at }]] },
      { say: "opened" },
      { calls: [["browser", { action: "title" }]] },
      { say: "looked" },
    ]);
    spawnSync("mkdir", ["-p", join(l.root, "config")]);
    writeFileSync(
      join(l.root, "config/config.json"),
      JSON.stringify({ browser: { freezeOnTurnEnd: freezes } }),
    );
    const child = spawn(
      BIN,
      ["chat", l.src, "--model", "m", "--url", l.url, "--network", "local"],
      {
        env: l.env,
        stdio: ["pipe", "pipe", "pipe"],
      },
    );
    t.after(() => child.kill());
    let out = "";
    child.stdout.setEncoding("utf8").on("data", (d) => (out += d));
    const saw = async (what) => {
      for (let k = 0; k < 600 && !out.includes(what); k++) await wait(50);
      assert.ok(out.includes(what), out);
    };
    const beats = async () => {
      const from = web.hit.length;
      await wait(1500);
      return web.hit.length - from;
    };
    child.stdin.write("open it\n");
    await saw("opened");
    await wait(1000);
    const idle = await beats();
    if (freezes) assert.equal(idle, 0);
    else assert.ok(idle > 3, `${idle}`);
    child.stdin.write("look\n");
    await saw("looked");
    child.stdin.end();
    await once(child, "close");
  }
});

const DRIVER = ["WPEWebDriver", "WebKitWebDriver"].find(
  (n) => spawnSync("which", [n]).status === 0,
);

test("a WebKit is driven through WebDriver", { skip: !DRIVER }, async (t) => {
  const { at, hit } = await site(t);
  const { s, call, ok } = browser(t, { browser: { webkit: true } });
  writeFileSync(join(s.src, "note.txt"), "a note");
  assert.match(await ok({ action: "open", url: at }), /tab main: .* Shop/);
  assert.match(
    await ok({ action: "evaluate", script: "navigator.userAgent" }),
    /WebKit(?!.*Chrom)/,
  );
  const seen = await ok({ action: "observe" });
  assert.match(seen, /\[1\] textbox "What"/);
  const id = Number(/\[(\d+)\] button "Send"/.exec(seen)[1]);
  assert.match(await ok({ action: "console" }), /nothing since/);
  await ok({ action: "fill", id: 1, text: "tea" });
  await ok({ action: "click", id });
  assert.equal(await ok({ action: "title" }), "pressed tea");
  assert.match(await ok({ action: "console" }), /log: sold/);
  await ok({ action: "press", selector: "#q", key: "Control+a" });
  await ok({ action: "type", selector: "#q", text: "milk" });
  assert.equal(await ok({ action: "value", selector: "#q" }), "milk");
  assert.match(await ok({ action: "select", selector: "#s", values: ["Pear"] }), /chosen: p/);
  await ok({ action: "check", selector: "#c" });
  assert.match(await ok({ action: "check", selector: "#c" }), /checked already/);
  assert.equal(await ok({ action: "text", selector: "h1" }), "Order");
  await ok({ action: "click", selector: "text/Next" });
  await ok({ action: "wait", url: "/next" });
  await ok({ action: "back" });
  await ok({ action: "screenshot", path: "page.png" });
  assert.equal(readFileSync(join(s.src, "page.png")).subarray(1, 4).toString(), "PNG");
  assert.match((await call({ action: "pdf", path: "a.pdf" })).text, /WebKit cannot pdf/);
  await ok({ action: "open", name: "two", url: `${at}/two` });
  assert.match(await ok({ action: "tabs" }), /main \(WebKit\)\ntwo \(WebKit\)/);
  await ok({ action: "close", name: "two" });
  // The closed window was the current one; the other is still driven.
  assert.equal(await ok({ action: "url" }), `${at}/`);
  // The same network rule holds it: nothing but this computer is reached.
  assert.match(
    (await call({ action: "open", url: "http://example.com/" })).text,
    /closed|needs the network|outside/,
  );
  assert.ok(hit.includes("/two"));
  assert.match(await ok({ action: "open", name: "chrome", app: "chromium", url: at }), /Shop/);
  assert.match(
    await ok({ action: "evaluate", name: "chrome", script: "navigator.userAgent" }),
    /Chrom/,
  );
});

test("cmux's browser is driven through its command line", async (t) => {
  const dir = folder(t);
  const log = join(dir, "log");
  const cmux = join(dir, "cmux");
  writeFileSync(
    cmux,
    `#!/bin/sh\necho "$*" >> ${log}\ncase "$*" in "browser open"*) echo "OK surface:7 pane:2";; *"get title"*) echo Shop;; *screenshot*) for a; do f=$a; done; echo png > "$f";; *"state save"*) for a; do f=$a; done; echo state > "$f";; *"download --path"*) echo file > "$5";; esac\n`,
  );
  chmodSync(cmux, 0o755);
  writeFileSync(join(dir, "cmux.sock"), "");
  const env = { AGENT_CMUX: cmux, CMUX_SOCKET_PATH: join(dir, "cmux.sock") };
  const { s, ok, call } = browser(
    t,
    { defaults: { set: "omp" } },
    { more: ["--network", "all", "--answering"], env },
  );
  const asked = s.answer("y");
  assert.match(await ok({ action: "open", url: "http://127.0.0.1:1/" }), /surface:7 in cmux/);
  assert.match(await asked, /cmux's browser/);
  assert.equal((await ok({ action: "title" })).trim(), "Shop");
  await ok({ action: "fill", selector: "#q", text: "tea" });
  await ok({ action: "click", selector: "button" });
  await ok({ action: "wait", text: "done", timeout_seconds: 3 });
  await ok({ action: "screenshot", path: "c.png" });
  assert.match((await call({ action: "pdf", path: "a.pdf" })).text, /cmux's browser cannot pdf/);
  await ok({ action: "attr", selector: "a", key: "href" });
  await ok({ action: "is_visible", selector: "#q", frame: "#pay" });
  await ok({ action: "dialog", accept: true, text: "fine" });
  await ok({ action: "storage", key: "theme", value: "dark" });
  await ok({ action: "set_cookies", cookies: '[{"name":"s","value":"1","domain":"a.test"}]' });
  await ok({ action: "save_state", path: "state.json" });
  assert.equal(readFileSync(join(s.src, "state.json"), "utf8").trim(), "state");
  await ok({ action: "wait_download", path: "got.csv" });
  assert.equal(readFileSync(join(s.src, "got.csv"), "utf8").trim(), "file");
  await ok({ action: "close" });
  assert.deepEqual(
    readFileSync(log, "utf8")
      .trim()
      .split("\n")
      .map((l) =>
        l
          .replace(/--out \S+/, "--out F")
          .replace(/\S*\/\.cmux-\d+$/, "F")
          .replace(/--path \S+/, "--path F"),
      ),
    [
      "browser open http://127.0.0.1:1/",
      "browser surface:7 wait --load-state complete --timeout-ms 10000",
      "browser surface:7 get title",
      "browser surface:7 fill #q --text tea",
      "browser surface:7 click button",
      "browser surface:7 wait --text done --timeout-ms 3000",
      "browser surface:7 screenshot --out F",
      "browser surface:7 get attr a --attr href",
      "browser surface:7 frame #pay",
      "browser surface:7 is visible #q",
      "browser surface:7 frame main",
      "browser surface:7 dialog accept fine",
      "browser surface:7 storage local set theme dark",
      "browser surface:7 cookies set s 1 --domain a.test",
      "browser surface:7 state save F",
      "browser surface:7 download --path F --timeout-ms 10000",
      "browser tab close surface:7",
    ],
  );
  const tern = await call({ action: "open", app: "tern" });
  assert.match(tern.text, /no Blood Terminal here/);
});

test("inside Blood Terminal a tab is its browser pane, driven through bterm ctl", async (t) => {
  const dir = folder(t);
  const log = join(dir, "log");
  const bterm = join(dir, "bterm");
  writeFileSync(
    bterm,
    `#!/bin/sh
echo "$*" >> ${log}
case "$2 $3" in
  "browser open") echo 1.3;;
  "browser title") echo Shop;;
  "browser url") echo http://127.0.0.1:1/;;
  "browser eval") case "$5" in *getBoundingClientRect*) echo "10 20";; *btRef*=*) echo 900001;; *includes*) echo true;; *) echo done;; esac;;
  "browser snapshot") echo "Shop http://127.0.0.1:1/";;
  "browser capture") echo png > "$5";;
  "browser pdf") echo "%PDF" > "$5";;
  "browser record") if [ "$5" = start ]; then echo film > "$6"; fi;;
  "browser console") echo "1 log hello"; echo "2 error broke";;
  "browser requests") echo "3 GET 200 http://a/x.js (script)";;
  "browser log") echo "permission http://a camera"; echo "download a.zip done";;
  "browser mouse") [ -e ${dir}/hidden ] && exit 1 || true;;
esac
`,
  );
  chmodSync(bterm, 0o755);
  const env = { TERM_PROGRAM: "BloodTerminal", AGENT_BTERM: bterm };
  const { s, ok, call } = browser(t, {}, { more: ["--network", "all", "--answering"], env });
  const asked = s.answer("y");
  assert.match(await ok({ action: "open", url: "http://127.0.0.1:1/" }), /browser pane 1\.3/);
  assert.match(await asked, /Blood Terminal's browser/);
  assert.equal((await ok({ action: "title" })).trim(), "Shop");
  await ok({ action: "fill", selector: "#q", text: "tea" });
  await ok({ action: "click", selector: "aria-ref=e3" });
  await ok({ action: "wait", text: "done", timeout_seconds: 3 });
  assert.match(await ok({ action: "observe" }), /^Shop /);
  await ok({ action: "screenshot", path: "t.png" });
  assert.match((await call({ action: "react_tree" })).text, /Blood Terminal cannot react_tree/);
  await ok({ action: "press", selector: "#q", key: "Control+a" });
  await ok({ action: "press", selector: "#q", key: "Enter" });
  await ok({ action: "type", selector: "#q", text: "ab c" });
  await ok({ action: "hover", selector: "#q" });
  await ok({ action: "dblclick", selector: "#q" });
  assert.match(await ok({ action: "requests" }), /GET 200 http:\/\/a\/x\.js/);
  assert.equal((await ok({ action: "console", level: "error" })).trim(), "2 error broke");
  await ok({ action: "dialog", accept: true, text: "yes please" });
  writeFileSync(join(s.src, "up.txt"), "up");
  await ok({ action: "upload", selector: "#f", files: ["up.txt"] });
  await ok({ action: "pdf", path: "a.pdf" });
  assert.equal(readFileSync(join(s.src, "a.pdf"), "utf8").trim(), "%PDF");
  await ok({ action: "record_start" });
  await ok({ action: "record_stop", path: "r.mov" });
  assert.equal(readFileSync(join(s.src, "r.mov"), "utf8").trim(), "film");
  writeFileSync(join(dir, "hidden"), "");
  assert.match(await ok({ action: "click", selector: "#q" }), /by script/);
  assert.equal((await ok({ action: "downloads" })).trim(), "download a.zip done");
  await ok({ action: "close" });
  const said = readFileSync(log, "utf8").trim().split("\n");
  assert.equal(said[0], "ctl browser open http://127.0.0.1:1/ --no-focus");
  assert.equal(said[1], "ctl browser wait 1.3 --timeout 10");
  assert.ok(said.some((l) => l.includes('querySelector("#q")') && l.includes('e.value="tea"')));
  assert.ok(said.some((l) => l.includes('data-bt-ref=\\"3\\"') && l.includes("scrollIntoView")));
  for (const line of [
    "ctl browser mouse 1.3 click 10 20",
    "ctl browser mouse 1.3 move 10 20",
    "ctl browser key 1.3 ctrl-a",
    "ctl browser key 1.3 enter",
    "ctl browser key 1.3 space",
    "ctl browser dialog 1.3 accept yes please",
  ])
    assert.ok(said.includes(line), line);
  assert.ok(said.some((l) => /^ctl browser upload 1\.3 900001 \S*up\.txt$/.test(l)));
  assert.equal(said.at(-1), "ctl close-pane 1.3");
});

test("the relay's browser is the named one, and a missing one is said so", async (t) => {
  const state = folder(t);
  const config = join(state, "config");
  spawnSync("mkdir", ["-p", config]);
  writeFileSync(join(state, "chromium"), "#!/bin/sh\n", { mode: 0o755 });
  const install = (relayBrowser) => {
    writeFileSync(join(config, "config.json"), JSON.stringify({ browser: { relayBrowser } }));
    return spawnSync(BIN, ["browser-relay", "install"], {
      env: {
        ...process.env,
        PATH: state,
        AGENT_CONFIG: config,
        AGENT_STATE: join(state, "state"),
        PWD: state,
      },
    }).stderr.toString();
  };
  assert.match(install("chromium"), /In Chromium: chrome:\/\/extensions/);
  assert.match(install("edge"), /names edge, which is not installed/);
  assert.match(install("netscape"), /is auto, chrome, .*chromium, edge, brave or helium/);
  const set = (name) =>
    spawnSync(BIN, ["config", "set", "browser.relayBrowser", name], {
      env: {
        ...process.env,
        PATH: state,
        AGENT_CONFIG: config,
        AGENT_STATE: join(state, "state"),
        PWD: state,
      },
    }).status;
  // What the relay takes, `config set` takes too.
  assert.deepEqual([set("edge"), set("helium"), set("netscape") !== 0], [0, 0, true]);
});

/** Chrome's other channels and Helium: the program's name, and the Mac app's. */
const CHANNELS = [
  ["chrome-beta", "google-chrome-beta", "Google Chrome Beta"],
  ["chrome-dev", "google-chrome-unstable", "Google Chrome Dev"],
  ["chrome-canary", "google-chrome-canary", "Google Chrome Canary"],
  ["helium", "helium", "Helium"],
];

test("the relay finds Chrome's other channels and Helium, by program and as a Mac app", (t) => {
  const state = folder(t);
  const config = join(state, "config");
  const bin = join(state, "bin");
  for (const dir of [config, bin]) mkdirSync(dir, { recursive: true });
  const install = (relayBrowser, PATH) => {
    writeFileSync(join(config, "config.json"), JSON.stringify({ browser: { relayBrowser } }));
    const env = { ...process.env, PATH, AGENT_CONFIG: config, PWD: state };
    env.AGENT_STATE = join(state, "state");
    return spawnSync(BIN, ["browser-relay", "install"], { env }).stderr.toString();
  };
  for (const [choice, program, app] of CHANNELS) {
    assert.match(install(choice, "/usr/bin:/bin"), new RegExp(`${choice}, which is not installed`));
    writeFileSync(join(bin, program), "#!/bin/sh\n", { mode: 0o755 });
    assert.match(install(choice, `${bin}:/usr/bin:/bin`), new RegExp(`In ${app}: chrome:`));
  }
  // The Mac's paths, made here only on a machine that has none of its own.
  const sudo = (...words) => spawnSync("sudo", ["-n", ...words]).status === 0;
  if (process.platform !== "linux" || existsSync("/Applications")) return;
  if (!sudo("mkdir", "/Applications")) return t.diagnostic("no sudo: Mac paths not tried");
  t.after(() => sudo("rm", "-rf", "/Applications"));
  for (const [choice, , app] of CHANNELS) {
    const at = `/Applications/${app}.app/Contents/MacOS`;
    assert.ok(sudo("mkdir", "-p", at));
    assert.ok(sudo("touch", `${at}/${app}`));
    assert.match(install(choice, "/usr/bin:/bin"), new RegExp(`In ${app}: chrome:`));
  }
});

test("open sets a tab's agent and dialog answer, and an app gets its arguments", async (t) => {
  const { at } = await site(t);
  const { ok } = browser(t);
  await ok({ action: "open", url: at, user_agent: "Asked/1", dialogs: "accept" });
  assert.equal(await ok({ action: "evaluate", script: "navigator.userAgent" }), "Asked/1");
  assert.match(await ok({ action: "evaluate", script: "confirm('go?')" }), /^true/);

  const chromium = chrome();
  const listed = (app_arguments) => ({
    apps: [chromium],
    appArgs: [
      "--headless=new",
      "--no-first-run",
      "--use-mock-keychain",
      `--user-data-dir=${folder(t)}`,
    ],
    app_arguments,
  });
  const open = { action: "open", app: chromium, url: at };
  const off = browser(t, { browser: listed() }, { more: ["--network", "all"] });
  assert.match((await off.call({ ...open, argv: ["--disable-gpu"] })).text, /app_arguments/);
  const app = browser(t, { browser: listed(true) }, { more: ["--network", "all", "--answering"] });
  for (const word of [
    "--renderer-cmd-prefix=/bin/sh",
    "-Utility-Cmd-Prefix=x",
    "--gpu-launcher=x",
    "--browser-subprocess-path=/bin/sh",
    "--load-extension=/tmp/e",
    "--disable-extensions-except=/tmp/e",
    "--no-sandbox",
    "--NO-SANDBOX",
    "--disable-web-security",
    "--remote-debugging-port=9222",
    "--user-data-dir=/tmp/u",
    "--type=renderer",
    "--proxy-server=x:1",
    "--host-rules=x",
    "--host-resolver-rules=x",
    "--ssl-key-log-file=/tmp/k",
    "--log-file=/tmp/l",
    "--crash-dumps-dir=/tmp/c",
    "/etc/passwd",
    "file:///etc/passwd",
    "page.html",
    "--",
    "---disable-gpu",
  ]) {
    const no = await app.call({ ...open, argv: ["--disable-gpu", word] });
    assert.ok(no.bad && no.text.includes(`the argument ${word} is not`), `${word}: ${no.text}`);
  }
  const asked = app.s.answer("y");
  await app.ok({ action: "open", app: chromium, argv: ["--user-agent=Argued/1"], url: at });
  assert.match(await asked, /with --user-agent=Argued\/1/);
  assert.equal(await app.ok({ action: "evaluate", script: "navigator.userAgent" }), "Argued/1");
  // `any` takes what omp takes.
  const all = browser(t, { browser: listed("any") }, { more: ["--network", "all", "--answering"] });
  const yes = all.s.answer("y");
  await all.ok({ action: "open", app: chromium, argv: ["--proxy-bypass-list=x"], url: at });
  assert.match(await yes, /with --proxy-bypass-list=x/);
});

test("browser.enabled false takes the tool away, and webkitPath names the driver", async (t) => {
  const { at } = await site(t);
  const off = browser(t, { browser: { enabled: false } });
  const gone = await off.call({ action: "open", url: at });
  assert.equal(gone.bad, true, gone.text);
  const wrong = browser(t, { browser: { webkit: true, webkitPath: "/nowhere/driver" } });
  assert.match((await wrong.call({ action: "open", url: at })).text, /WebKit did not start/);
  if (!DRIVER) return;
  const folder = browser(t, { browser: { webkit: true, webkitPath: "/usr/bin" } });
  await folder.ok({ action: "open", url: at });
  assert.match(await folder.ok({ action: "tabs" }), /WebKit/);
});

test("browser-relay chill starts the named browser without its warning", async (t) => {
  const state = folder(t);
  const log = join(state, "log");
  writeFileSync(join(state, "chromium"), `#!/bin/sh\necho "$@" > ${log}\n`);
  chmodSync(join(state, "chromium"), 0o755);
  // macOS uses these commands instead of running the browser directly.
  writeFileSync(join(state, "osascript"), "#!/bin/sh\nexit 0\n", { mode: 0o755 });
  writeFileSync(join(state, "open"), `#!/bin/sh\necho "$@" > "${log}"\n`, { mode: 0o755 });
  mkdirSync(join(state, "config"));
  writeFileSync(
    join(state, "config/config.json"),
    JSON.stringify({ browser: { relayBrowser: "chromium" } }),
  );
  const ran = spawnSync(BIN, ["browser-relay", "chill"], {
    env: {
      ...process.env,
      PATH: `${state}:${process.env.PATH}`,
      AGENT_CONFIG: join(state, "config"),
      AGENT_STATE: join(state, "state"),
      PWD: state,
    },
  });
  assert.equal(ran.status, 0, ran.stderr.toString());
  for (let k = 0; k < 100 && !existsSync(log); k++) await wait(50);
  assert.match(readFileSync(log, "utf8"), /--silent-debugger-extension-api --restore-last-session/);
});

test("/browser shows and hides the window", async (t) => {
  const l = await lab(t, []);
  const said = await l.pipe("/browser\n/browser visible\n/browser headless\n/browser off\n");
  assert.match(said.out, /window is hidden[\s\S]*window is shown[\s\S]*window is hidden/);
  assert.match(said.out + said.err, /visible, headless or status/);
  assert.match(readFileSync(join(l.root, "config/config.json"), "utf8"), /"headless": ?true/);
});

test("a screenshot is png or jpeg, at the quality asked for", async (t) => {
  const { at } = await site(t);
  const { ok, call, s } = browser(t);
  await ok({ action: "open", url: at });
  const head = (name) => readFileSync(join(s.src, name)).subarray(0, 2).toString("hex");
  await ok({ action: "screenshot", path: "a.jpg", quality: 5 });
  await ok({ action: "screenshot", path: "b.jpg", quality: 100 });
  assert.equal(head("a.jpg"), "ffd8");
  assert.ok(statSync(join(s.src, "a.jpg")).size < statSync(join(s.src, "b.jpg")).size);
  await ok({ action: "screenshot", path: "c.png" });
  await ok({ action: "screenshot", path: "d.png", annotate: true });
  await ok({ action: "screenshot", path: "e.jpeg", annotate: true, format: "jpeg" });
  assert.deepEqual([head("c.png"), head("d.png"), head("e.jpeg")], ["8950", "8950", "ffd8"]);
  for (const [args, why] of [
    [{ format: "png", quality: 50 }, /jpeg alone/],
    [{ quality: 101 }, /0 to 100/],
    [{ format: "png", path: "f.jpg" }, /does not name a png file/],
    [{ format: "gif" }, /png or jpeg/],
  ]) {
    const no = await call({ action: "screenshot", ...args });
    assert.ok(no.bad && why.test(no.text), no.text);
  }
});
