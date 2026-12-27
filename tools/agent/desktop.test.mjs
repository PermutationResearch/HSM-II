// The computer tool, on a real X server (Xvfb) with a real browser as the
// program on the screen.
//   blood build -o agent && node --test desktop.test.mjs
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";
import { lab } from "./chat-bench.mjs";
import { chrome, launch } from "./browser-bench.mjs";

const ON = { computer: { enabled: true, max_width: 800 } };

/** An X server of 1000x700. */
async function screen(t) {
  const x = spawn("Xvfb", ["-displayfd", "3", "-screen", "0", "1000x700x24"], {
    stdio: ["ignore", "ignore", "ignore", "pipe"],
  });
  await once(x, "spawn");
  t.after(async () => {
    if (x.exitCode !== null || x.signalCode !== null) return;
    const closed = once(x, "exit");
    x.kill();
    await closed;
  });
  const [n] = await Promise.race([
    once(x.stdio[3], "data"),
    once(x, "exit").then(([code]) => {
      throw new Error(`Xvfb exited before publishing a display (${code})`);
    }),
  ]);
  return `:${String(n).trim()}`;
}

/** A program that fills the screen and reports what reaches it. */
async function program(t, DISPLAY) {
  const seen = [];
  const web = createServer((req, res) => {
    if (req.url.startsWith("/seen?")) {
      seen.push(decodeURIComponent(req.url.slice(6)));
      return res.end();
    }
    res.setHeader("content-type", "text/html");
    res.end(`<!doctype html><title>Target</title><body style="margin:0;height:3000px">
<textarea style="position:fixed;left:0;top:0;width:500px;height:300px"></textarea>
<script>
const say = (x) => fetch("/seen?" + encodeURIComponent(x));
const box = document.querySelector("textarea");
box.oninput = () => say("text " + box.value);
onmousedown = (e) => say("down " + e.button + " " + e.screenX + "," + e.screenY + (e.ctrlKey ? " ctrl" : ""));
onmouseup = (e) => say("up " + e.screenX + "," + e.screenY);
ondblclick = () => say("double");
onkeydown = (e) => say("key " + (e.ctrlKey ? "ctrl+" : "") + e.key);
onwheel = (e) => say("wheel " + Math.sign(e.deltaY));
say("ready");
</script>`);
  }).listen(0, "127.0.0.1");
  await once(web, "listening");
  const dir = realpathSync(mkdtempSync(join(homedir(), ".screen-")));
  t.after(() => {
    web.closeAllConnections();
    web.close();
  });
  t.after(() => rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }));
  const app = await launch(
    t,
    chrome(),
    [
      `--user-data-dir=${dir}`,
      "--no-first-run",
      "--kiosk",
      "--window-position=0,0",
      "--window-size=1000,700",
      "--password-store=basic",
      `http://127.0.0.1:${web.address().port}/`,
    ],
    { ...process.env, DISPLAY },
  );
  const saw = async (pattern) => {
    for (let k = 0; k < 100; k++) {
      if (seen.some((x) => pattern.test(x))) return;
      if (app.exitCode !== null || app.signalCode !== null)
        assert.fail(`Browser exited before ${pattern}: ${app.exitCode ?? app.signalCode}`);
      await new Promise((r) => setTimeout(r, 100));
    }
    assert.fail(`never ${pattern}: ${seen.join(" | ")}`);
  };
  await saw(/^ready/);
  await new Promise((r) => setTimeout(r, 1500));
  return { saw, seen };
}

test("sees the screen and drives the mouse and keyboard, once the person says yes", async (t) => {
  const DISPLAY = await screen(t);
  const p = await program(t, DISPLAY);
  const s = server(t, ["--answering"], { settings: ON, env: { DISPLAY } });
  assert.ok((await s.raw("tools/list", {})).tools.some((x) => x.name === "computer"));
  const asked = s.answer("y");
  const shot = await s.call("computer", { action: "screenshot" });
  assert.equal(shot.bad, false, shot.text);
  assert.match(await asked, /see your screen/);
  assert.equal(shot.part.type, "image");
  const jpeg = Buffer.from(shot.part.data, "base64");
  const frame = jpeg.indexOf(Buffer.from([0xff, 0xc0]));
  assert.deepEqual([jpeg.readUInt16BE(frame + 7), jpeg.readUInt16BE(frame + 5)], [800, 560]);
  const c = async (args) => {
    const r = await s.call("computer", args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  // Shown pixels are 0.8 of the screen's.
  await c({ action: "click", x: 80, y: 80 });
  await p.saw(/^down 0 100,100$/);
  await c({ action: "type", text: "-hello it's" });
  await p.saw(/^text -hello it's$/);
  await c({ action: "key", keys: "ctrl+a" });
  await p.saw(/^key ctrl\+a$/);
  await c({ action: "key", keys: "Delete" });
  await p.saw(/^text $/);
  await c({ action: "click", x: 600, y: 400, button: "right" });
  await p.saw(/^down 2 750,500$/);
  await c({ action: "key", keys: "esc" });
  await c({ action: "click", x: 600, y: 80, count: 2 });
  await p.saw(/^double/);
  await c({ action: "click", x: 560, y: 80, keys: "ctrl" });
  await p.saw(/^down 0 700,100 ctrl$/);
  await c({ action: "drag", x: 480, y: 400, to_x: 640, to_y: 480 });
  await p.saw(/^down 0 600,500$/);
  await p.saw(/^up 800,600$/);
  await c({ action: "move", x: 600, y: 400 });
  await c({ action: "scroll", dy: 3 });
  await p.saw(/^wheel 1$/);
  assert.match(await c({ action: "windows" }), /\d+ {2}.*Target/);
  const id = (await c({ action: "windows" })).match(/(\d+) {2}.*Target/)[1];
  await c({ action: "focus", window: id });
  await c({ action: "clipboard_write", text: "kept" });
  assert.equal(await c({ action: "clipboard_read" }), "kept");
  await c({ action: "screenshot", path: "screen.jpg" });
  assert.equal(readFileSync(join(s.src, "screen.jpg")).readUInt16BE(0), 0xffd8);
  assert.match(
    (await s.call("computer", { action: "click", x: 900, y: 1 })).text,
    /off the screen/,
  );
});

test("stays off without the person's setting, and a project cannot turn it on", async (t) => {
  const DISPLAY = await screen(t);
  const s = server(t, ["--answering"], { env: { DISPLAY } });
  spawnSync("mkdir", [join(s.src, ".agent")]);
  writeFileSync(join(s.src, ".agent/config.json"), JSON.stringify(ON));
  assert.ok(!(await s.raw("tools/list", {})).tools.some((x) => x.name === "computer"));
  assert.match(
    (await s.call("computer", { action: "screenshot" })).text,
    /turns it on with computer.enabled/,
  );

  const no = server(t, ["--answering"], { settings: ON, env: { DISPLAY } });
  const asked = no.answer("n");
  assert.match((await no.call("computer", { action: "screenshot" })).text, /did not allow/);
  await asked;

  const alone = server(t, [], { settings: ON, env: { DISPLAY } });
  assert.match((await alone.call("computer", { action: "screenshot" })).text, /nobody is there/);
});

test("/computer says how it stands and turns it off for the chat", async (t) => {
  const l = await lab(t, [{ calls: [["computer", { action: "screenshot" }]] }, { say: "done." }]);
  spawnSync("mkdir", ["-p", l.env.AGENT_CONFIG]);
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify(ON));
  const r = await l.type([
    ["›", "/computer\r"],
    ["will ask", "/computer off\r"],
    ["off for this chat", "look\r"],
    ["done.", "/quit\r"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(JSON.stringify(l.asked[1].body.messages), /turned the desktop off/);
});
