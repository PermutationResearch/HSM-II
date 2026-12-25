// Scripts, menus, text selection, the agent's cursor and captures, with a GTK
// program on a real X server.
//   blood build -o agent && node --test desktop-extra.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";
import { lab } from "./chat-bench.mjs";

const APP = `
import gi
gi.require_version("Gtk", "3.0")
from gi.repository import Gtk, Gdk, GLib
def say(x): print(x, flush=True)
w = Gtk.Window(title="Orders"); w.set_default_size(500, 300)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
bar = Gtk.MenuBar(); top = Gtk.MenuItem(label="File"); menu = Gtk.Menu(); top.set_submenu(menu)
for name in ("Save", "Close"):
    item = Gtk.MenuItem(label=name); item.connect("activate", lambda i: say("menu " + i.get_label())); menu.append(item)
off = Gtk.MenuItem(label="Print"); off.set_sensitive(False); menu.append(off)
bar.append(top)
entry = Gtk.Entry(); entry.set_text("one two one")
rich = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
def pasted(e):
    got = rich.wait_for_contents(Gdk.Atom.intern("text/html", False))
    if got: say("html " + got.get_data().decode())
entry.connect("paste-clipboard", pasted)
entry.connect("notify::selection-bound", lambda e, p: e.get_selection_bounds() and say("selected %d %d" % e.get_selection_bounds()))
entry.connect("notify::cursor-position", lambda e, p: say("caret %d" % e.get_position()))
entry.connect("changed", lambda e: say("text " + e.get_text()))
area = Gtk.DrawingArea(); area.set_size_request(400, 100)
area.add_events(Gdk.EventMask.BUTTON_PRESS_MASK | Gdk.EventMask.BUTTON_RELEASE_MASK | Gdk.EventMask.BUTTON_MOTION_MASK)
moved = []
area.connect("button-press-event", lambda a, e: moved.clear())
area.connect("motion-notify-event", lambda a, e: moved.append((int(e.x), int(e.y))))
area.connect("button-release-event", lambda a, e: say("drag shift=%d through=%d" % (bool(e.state & Gdk.ModifierType.SHIFT_MASK), any(y > 60 for x, y in moved))))
for x in (bar, entry, area): box.pack_start(x, False, False, 0)
w.add(box); w.show_all(); w.move(100, 50)
GLib.timeout_add(500, lambda: say("ready"))
Gtk.main()
`;

async function desktop(t) {
  const x = spawn("Xvfb", ["-displayfd", "3", "-screen", "0", "1000x700x24"], {
    stdio: ["ignore", "ignore", "ignore", "pipe"],
  });
  const [n] = await once(x.stdio[3], "data");
  const DISPLAY = `:${String(n).trim()}`;
  const bus = spawn("dbus-daemon", ["--session", "--print-address", "--nofork"], {
    stdio: ["ignore", "pipe", "ignore"],
    env: { ...process.env, DISPLAY },
  });
  const [address] = await once(bus.stdout, "data");
  const env = { DISPLAY, DBUS_SESSION_BUS_ADDRESS: String(address).trim(), NO_AT_BRIDGE: "0" };
  const app = spawn("/usr/bin/python3", ["-c", APP], {
    env: { ...process.env, ...env },
    stdio: ["ignore", "pipe", "inherit"],
  });
  let said = "";
  app.stdout.on("data", (d) => (said += d));
  t.after(() => {
    app.kill();
    bus.kill();
    x.kill();
  });
  const saw = async (pattern) => {
    for (let k = 0; k < 100; k++) {
      if (pattern.test(said)) return;
      await new Promise((r) => setTimeout(r, 100));
    }
    assert.fail(`never ${pattern}: ${said}`);
  };
  await saw(/ready/);
  return { env, saw };
}

function computer(t, d, settings = {}, env = {}) {
  const s = server(t, ["--answering"], {
    settings: { computer: { enabled: true, max_width: 1000, ...settings } },
    env: { ...d.env, ...env },
  });
  const allowed = s.answer("y");
  const c = async (args) => {
    const r = await s.call("computer", args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  return { s, c, allowed };
}

const tree = async (c) => {
  let all = "";
  for (let k = 0; k < 20 && !all.includes("menu bar"); k++) all = await c({ action: "tree" });
  return all;
};
const middle = (all, pattern) => {
  const [, x, y] = all.match(new RegExp(`${pattern}[^\\n]*at (\\d+),(\\d+)`));
  return { x: Number(x), y: Number(y) };
};

test("menus run, elements are found by place and focus, text is selected and actions performed", async (t) => {
  const d = await desktop(t);
  const { s, c } = computer(t, d);
  const all = await tree(c);
  const items = await c({ action: "menu" });
  assert.match(items, /^File > Save$/m);
  assert.match(items, /^File > Print \(disabled\)$/m);
  await c({ action: "menu", text: "File > Save" });
  await d.saw(/menu Save/);

  const entry = all.match(/\[([\d.]+)\] text /)[1];
  const place = middle(all, "\\] text ");
  assert.match(await c({ action: "element_at", ...place }), new RegExp(`\\[${entry}\\] text`));
  await c({ action: "act", element: entry, act: "focus" });
  assert.match(await c({ action: "focused" }), new RegExp(`\\[${entry}\\] text`));
  await c({ action: "act", element: entry, act: "select_text", text: "one", prefix: "two " });
  await d.saw(/selected 8 11/);
  await c({ action: "act", element: entry, act: "select_text", text: "two", select: "end" });
  await d.saw(/caret 7\n/);
  const into = c({ action: "paste", element: entry, text: " pasted" });
  assert.match(await s.answer("y"), /paste this text into element .*:  pasted/);
  await into;
  // GTK selects a field's text when it is given the keyboard, so this replaces it.
  await d.saw(/text  pasted\n/);
  assert.match(await c({ action: "act", element: entry, act: "actions" }), /activate/);
  await c({ action: "act", element: entry, act: "perform", text: "activate" });
});

test("a drag follows its path with keys held, and HTML is pasted", async (t) => {
  const d = await desktop(t);
  const { c } = computer(t, d);
  const all = await tree(c);
  const area = middle(all, "drawing area");
  await c({
    action: "drag",
    keys: "shift",
    points: [
      [area.x - 100, area.y - 30],
      [area.x, area.y + 40],
      [area.x + 100, area.y - 30],
    ],
  });
  await d.saw(/drag shift=1 through=1/);
  await c({ action: "click", ...middle(all, "\\] text ") });
  await c({ action: "paste", html: "<b>bold</b>" });
  await d.saw(/html <b>bold<\/b>/);
  await c({ action: "paste", markdown: "# Head\n\n- **one**\n- [two](http://a)" });
  await d.saw(
    /html <h1>Head<\/h1><ul><li><strong>one<\/strong><\/li><li><a href="http:\/\/a">two<\/a>/,
  );
  // A click that names a command opens the menu there and chooses it.
  const chosen = await c({ action: "click", ...middle(all, "\\] text "), menu: "Select All" });
  assert.match(chosen, /ran Select All/);
  // An element of the tree opens its menu the same way.
  const line = all.split("\n").find((l) => /\] text /.test(l));
  const element = line.match(/\[([\d.]+)\]/)[1];
  assert.match(
    await c({ action: "act", element, act: "click", menu: "Select All" }),
    /ran Select All/,
  );
});

test("a script drives the desktop and can do nothing else", async (t) => {
  const d = await desktop(t);
  const { s, c } = computer(t, d);
  await tree(c);
  writeAllow(s);
  const run = async (text) => {
    const call = s.call("computer", { action: "run", text });
    await s.answer("y");
    return call;
  };
  const r = await run(`import re
all = wait(lambda: computer.tree() or None)
computer.menu(text="File > Close")
x, y = map(int, re.search(r"\\] text [^\\n]*at (\\d+),(\\d+)", all).groups())
computer.click(x=x, y=y)
print("at", computer.focused().strip())
len(computer.windows())>0`);
  assert.equal(r.bad, false, r.text);
  assert.match(r.text, /^at \[[\d.]+\] text/m);
  assert.match(r.text, /True/);
  await d.saw(/menu Close/);
  const out = await run(`import os
open(os.path.expanduser("~/.from-script"), "w").write("x")`);
  assert.equal(out.bad, true);
  assert.match(out.text, /PermissionError|Read-only|OSError/);
  assert.match((await run("computer.run(text='1')")).text, /does not run scripts/);
});

test("a script in JavaScript drives the desktop the same way", async (t) => {
  const d = await desktop(t);
  const { s, c } = computer(t, d);
  await tree(c);
  writeFileSync(join(s.root, "desk/leaves.json"), '{"ask":["node*"]}');
  const run = async (script) => {
    const call = s.call("computer", { action: "run", script });
    await s.answer("y");
    return call;
  };
  const r = await run(`const all = await wait(async () => (await computer.tree()) || null);
await computer.menu({ text: "File > Close" });
const [, x, y] = all.match(/\\] text [^\\n]*at (\\d+),(\\d+)/);
await computer.click({ x: Number(x), y: Number(y) });
console.log("at", (await computer.focused()).trim());
const both = await Promise.all([computer.windows(), computer.focused()]);
assert(both.length === 2);
try { await wait(() => false, { timeout: 100, interval: 20, label: "the thing" }) } catch (e) { console.log(e.message) }
return { windows: both[0].length > 0 };`);
  assert.equal(r.bad, false, r.text);
  assert.match(r.text, /^at \[[\d.]+\] text/m);
  assert.match(r.text, /\{"windows":true\}/);
  assert.match(r.text, /waited in vain for the thing/);
  await d.saw(/menu Close/);
  const out = await run(`const fs = await import("node:fs");
fs.writeFileSync(process.env.HOME + "/.from-script", "x");`);
  assert.equal(out.bad, true, out.text);
  assert.match((await run(`await computer.run({ script: "1" })`)).text, /does not run scripts/);
  assert.match((await s.call("computer", { action: "run" })).text, /needs script/);
});

function writeAllow(s) {
  writeFileSync(join(s.root, "desk/leaves.json"), '{"ask":["python3*"]}');
}

test("a ring shows where the agent points and is not in its pictures", async (t) => {
  const d = await desktop(t);
  const { s, c } = computer(t, d);
  await c({ action: "move", x: 700, y: 500 });
  const env = { ...process.env, ...d.env };
  const ring = () => execFileSync("xwininfo", ["-name", "agent-cursor"], { env }).toString();
  assert.match(ring(), /Absolute upper-left X: {2}684\n[^\n]*Absolute upper-left Y: {2}484/);
  assert.match(ring(), /IsViewable/);
  // The pointer itself is where it was sent, and the ring takes no clicks.
  assert.match(execFileSync("xdotool", ["getmouselocation"], { env }).toString(), /x:700 y:500/);
  await c({ action: "screenshot", path: "shot.jpg" });
  const red = execFileSync("convert", [
    join(s.src, "shot.jpg"),
    "-format",
    "%[fx:int(255*p{700,486}.r)] %[fx:int(255*p{700,486}.g)]",
    "info:",
  ]).toString();
  const [r, g] = red.split(" ").map(Number);
  assert.ok(!(r > 180 && g < 80), red);
  // It glides to the next place rather than jumping there.
  const watch = spawn(
    "bash",
    [
      "-c",
      'for k in $(seq 300); do xwininfo -name agent-cursor | awk "/upper-left X/{print \\$4}"; done',
    ],
    { env },
  );
  let places = "";
  watch.stdout.on("data", (d) => (places += d));
  await new Promise((r) => setTimeout(r, 100));
  await c({ action: "click", x: 100, y: 500 });
  watch.kill();
  const between = new Set(
    places
      .split("\n")
      .map(Number)
      .filter((x) => x > 90 && x < 680),
  );
  assert.ok(between.size >= 2, [...between].join(" "));
  assert.match(ring(), /Absolute upper-left X: {2}84\n/);
  // It goes by itself a moment after the last action.
  await c({ action: "move", x: 300, y: 300 });
  assert.match(ring(), /IsViewable/);
  await new Promise((r) => setTimeout(r, 2500));
  assert.match(ring(), /IsUnMapped/);
});

test("tools.agentCursorStyle picks the colour of the ring", async (t) => {
  const d = await desktop(t);
  const env = { ...process.env, ...d.env };
  for (const [style, dark] of [
    ["raster", false],
    ["umbra", true],
  ]) {
    const s = server(t, ["--answering"], {
      settings: { computer: { enabled: true }, tools: { agentCursorStyle: style } },
      env: d.env,
    });
    s.answer("y");
    const moved = await s.call("computer", { action: "move", x: 700, y: 500 });
    assert.equal(moved.bad, false, moved.text);
    const [r, g] = execFileSync(
      "bash",
      [
        "-c",
        "import -window root png:- | convert png:- -format '%[fx:int(255*p{700,486}.r)] %[fx:int(255*p{700,486}.g)]' info:",
      ],
      { env },
    )
      .toString()
      .split(" ")
      .map(Number);
    assert.equal(r < 80 && g < 80, dark, `${style}: ${r} ${g}`);
    assert.equal(r > 180 && g < 80, !dark, `${style}: ${r} ${g}`);
    s.child.kill();
    await once(s.child, "exit");
    await new Promise((done) => setTimeout(done, 500));
  }
});

test("pictures over a while, a video, and what is played", async (t) => {
  const d = await desktop(t);
  const sound = `/tmp/pulse-${process.pid}`;
  const PULSE = { PULSE_RUNTIME_PATH: sound, PULSE_SERVER: `unix:${sound}/native` };
  execFileSync(
    "pulseaudio",
    [
      "--start",
      "--exit-idle-time=-1",
      "-n",
      "--load=module-null-sink",
      `--load=module-native-protocol-unix socket=${sound}/native`,
    ],
    // A named server is one it will not start.
    { env: { ...process.env, PULSE_RUNTIME_PATH: sound } },
  );
  t.after(() => execFileSync("pulseaudio", ["--kill"], { env: { ...process.env, ...PULSE } }));
  const { s, c, allowed } = computer(t, d, {}, PULSE);
  const feed = c({ action: "frames", seconds: 2, count: 4, path: "shots" });
  await allowed;
  assert.match(await s.answer("y"), /take 4 pictures of your screen, at most 1280x720/);
  const said = await feed;
  assert.equal(readdirSync(join(s.src, "shots")).length, 4);
  const samples = JSON.parse(said.slice(said.indexOf("[")));
  assert.deepEqual(
    samples.map((x) => x.sequence),
    [1, 2, 3, 4],
  );
  assert.equal(samples[0].width, 1000);
  const small = c({ action: "frames", count: 2, fps: 15, max_width: 200, path: "small" });
  await s.answer("y");
  await small;
  assert.equal(
    execFileSync("identify", ["-format", "%wx%h", join(s.src, "small/frame-002.jpg")]).toString(),
    "200x140",
  );
  // With include_pixels each sample carries its bytes, within 8 MiB in all.
  const raws = c({
    action: "frames",
    count: 2,
    fps: 15,
    max_width: 200,
    max_height: 200,
    include_pixels: true,
    path: "raw",
  });
  await s.answer("y");
  const got = await raws;
  const [first] = JSON.parse(got.slice(got.indexOf("[")));
  assert.equal(first.format, "rgba");
  assert.equal(first.stride, first.width * 4);
  const bytes = Buffer.from(first.dataBase64, "base64");
  assert.equal(bytes.length, first.stride * first.height);
  assert.deepEqual(
    bytes,
    execFileSync("convert", [join(s.src, "raw/frame-001.jpg"), "-depth", "8", "rgba:-"]),
  );
  const big = await s.call("computer", {
    action: "frames",
    count: 100,
    include_pixels: true,
    path: "big",
  });
  assert.match(big.text, /more than 8 MiB/);
  await c({ action: "frames", seconds: 2, path: "screen.mp4" });
  assert.ok(statSync(join(s.src, "screen.mp4")).size > 500);

  // A tone, played while it listens.
  const tone = join(sound, "tone.wav");
  execFileSync("ffmpeg", [
    "-loglevel",
    "error",
    "-f",
    "lavfi",
    "-i",
    "sine=frequency=440:duration=60",
    tone,
  ]);
  const player = spawn("paplay", [tone], { env: { ...process.env, ...PULSE } });
  t.after(() => player.kill());
  const call = s.call("computer", { action: "record_audio", seconds: 3, path: "heard.wav" });
  await s.answer("y");
  const r = await call;
  assert.equal(r.bad, false, r.text);
  assert.ok(existsSync(join(s.src, "heard.wav")));
  const data = readFileSync(join(s.src, "heard.wav")).subarray(44);
  let loud = 0;
  for (let i = 0; i + 1 < data.length; i += 2) loud = Math.max(loud, Math.abs(data.readInt16LE(i)));
  assert.ok(loud > 1000, `loudest ${loud}`);
  const short = s.call("computer", {
    action: "record_audio",
    seconds: 30,
    max_bytes: 100_000,
    path: "cut.wav",
  });
  await s.answer("y");
  const began = Date.now();
  const cut = JSON.parse((await short).text);
  assert.ok(Date.now() - began < 20_000);
  assert.ok(cut.byteLength <= 100_000 && cut.byteLength > 50_000, `${cut.byteLength}`);
  assert.equal(statSync(join(s.src, "cut.wav")).size, cut.byteLength);
  const start = s.call("computer", {
    action: "record_audio_start",
    seconds: 60,
    path: "early.wav",
  });
  await s.answer("y");
  assert.equal((await start).bad, false, (await start).text);
  await new Promise((r) => setTimeout(r, 3000));
  const stopping = Date.now();
  const stopped = await s.call("computer", { action: "record_audio_stop" });
  assert.equal(stopped.bad, false, stopped.text);
  assert.ok(Date.now() - stopping < 15_000);
  const early = JSON.parse(stopped.text);
  assert.equal(early.path, "early.wav");
  assert.ok(early.byteLength > 44 && early.byteLength < 3_000_000, `${early.byteLength}`);
  assert.match(
    (await s.call("computer", { action: "record_audio_stop" })).text,
    /nothing is being recorded/,
  );
});

test("marks are drawn over a window, and a gesture takes a yes of its own", async (t) => {
  const d = await desktop(t);
  const env = { ...process.env, ...d.env };
  const { s, c } = computer(t, d);
  const window = execFileSync("xdotool", ["search", "--onlyvisible", "--name", "."], { env })
    .toString()
    .trim()
    .split("\n")[0];
  const refused = async (args, why) => {
    const r = await s.call("computer", { window, ...args });
    assert.ok(r.bad && why.test(r.text), `${JSON.stringify(args)}: ${r.text}`);
  };
  await refused({ action: "canvas", op: "create" }, /canvas_basis/);
  await refused({ action: "bring_to_current_space" }, /is for a Mac/);
  const [, wide, high] = (await c({ action: "canvas_basis", window })).match(
    /width (\d+) height (\d+)/,
  );
  const edit = (args) => c({ action: "canvas", window, ...args });
  const [, canvas] = (await edit({ op: "create" })).match(/canvas (\d+)/);
  const red = [255, 0, 0, 255];
  const box = { kind: "fill", x: 10, y: 10, width: 60, height: 40, color: red };
  const [, id] = (await edit({ op: "add", canvas: Number(canvas), mark: box })).match(/mark (\d+)/);
  const on = (args) => edit({ canvas: Number(canvas), ...args });
  await on({
    op: "addMany",
    marks: [
      { kind: "circle", center: [100, 100], radius: 20 },
      {
        kind: "polyline",
        points: [
          [0, 0],
          [30, 30],
        ],
      },
      { kind: "label", at: [40, 80], text: "here" },
      { kind: "arc", center: [50, 50], radius: 10, start: 0, sweep: 90 },
    ],
  });
  assert.match(await on({ op: "pick", at: [12, 45] }), new RegExp(`mark ${id}`));
  await on({ op: "select", ids: [Number(id)] });
  await on({ op: "copy" });
  await on({ op: "move", dx: 100, dy: 0 });
  assert.match(await on({ op: "paste", dx: 0, dy: 60 }), /marks \d+/);
  const below = Number(high) - 12;
  await on({ op: "preview", mark: { kind: "rect", x: 1, y: below, width: 8, height: 8 } });
  assert.match(await c({ action: "canvases", window }), /6 mark\(s\), a preview/);
  // What is not committed is drawn only when asked for.
  const corner = async (preview) => {
    const shown = await c({
      action: "render_canvas",
      window,
      canvas: Number(canvas),
      format: "rgba",
      include_pixels: true,
      preview,
    });
    const raw = JSON.parse(shown);
    const drawn = Buffer.from(raw.pixels, "base64");
    let marked = 0;
    for (let y = below; y < below + 9; y++)
      for (let x = 0; x < 9; x++) marked += drawn[(y * raw.width + x) * 4 + 3] > 0 ? 1 : 0;
    return marked;
  };
  assert.equal(await corner(false), 0);
  assert.ok((await corner(true)) > 0);
  await on({ op: "cancel" });
  await c({ action: "render_canvas", window, canvas: Number(canvas), path: "marks.png" });
  const pixel = (file, x, y) =>
    execFileSync("convert", [
      join(s.src, file),
      "-format",
      `%[pixel:p{${x},${y}}]`,
      "info:",
    ]).toString();
  assert.equal(
    execFileSync("identify", ["-format", "%wx%h", join(s.src, "marks.png")]).toString(),
    `${wide}x${high}`,
  );
  assert.match(pixel("marks.png", 130, 30), /^(red|srgba?\(255,0,0)/);
  assert.match(pixel("marks.png", 5, Number(high) - 5), /none|,0\)$/);
  await refused(
    { action: "canvas", op: "add", canvas: Number(canvas), mark: { kind: "blob" } },
    /kind is one of/,
  );

  const raw = JSON.parse(
    await c({
      action: "render_canvas",
      window,
      canvas: Number(canvas),
      format: "rgba",
      include_pixels: true,
    }),
  );
  const bytes = Buffer.from(raw.pixels, "base64");
  assert.equal(bytes.length, Number(wide) * Number(high) * 4);
  const at = (30 * Number(wide) + 130) * 4;
  assert.deepEqual([...bytes.subarray(at, at + 4)], [255, 0, 0, 255]);
  await refused(
    { action: "render_canvas", window, canvas: Number(canvas), format: "rgba" },
    /include_pixels/,
  );

  // Gone by itself after its time, and when the window moves.
  const gone = async (args, then) => {
    await c({ action: "present_canvas", window, canvas: Number(canvas), ...args });
    then?.();
    for (let i = 0; i < 40; i++) {
      await new Promise((r) => setTimeout(r, 100));
      try {
        execFileSync("xwininfo", ["-name", "agent-canvas"], { env, stdio: "ignore" });
      } catch {
        return;
      }
    }
    assert.fail(`still shown: ${JSON.stringify(args)}`);
  };
  await gone({ duration_ms: 1500 });
  await gone({ duration_ms: 60_000 }, () =>
    execFileSync("xdotool", ["windowmove", window, "150", "60"], { env }),
  );
  await c({ action: "present_canvas", window, canvas: Number(canvas), seconds: 30 });
  const shown = () => execFileSync("xwininfo", ["-name", "agent-canvas"], { env }).toString();
  assert.match(shown(), /IsViewable/);
  await refused({ action: "screenshot" }, /InputBusy/);
  await c({ action: "dismiss_canvas" });
  assert.throws(shown);
  await c({ action: "screenshot", path: "after.jpg" });

  const steps = [
    { op: "start", x: 20, y: 20 },
    { op: "holdKey", key: "shift" },
    { op: "moveRelative", x: 30, y: 5 },
  ];
  await refused({ action: "gesture", steps }, /acquire first/);
  assert.equal(await c({ action: "control", op: "state" }), "inactive");
  // Each of these asks the person for itself.
  const yes = async (args, asked) => {
    const call = c(args);
    assert.match(await s.answer("y"), asked);
    return call;
  };
  assert.equal(
    await yes({ action: "control", op: "acquire", text: "drag a thing" }, /drag a thing/),
    "active",
  );
  assert.match(
    await yes({ action: "gesture", window, steps }, /start at 20,20, holdKey shift/),
    /made: start at 20,20/,
  );
  // What the gesture held is let go.
  const held = execFileSync(
    "python3",
    [
      "-c",
      "import ctypes as C\nx=C.CDLL('libX11.so.6');x.XOpenDisplay.restype=C.c_void_p\nd=x.XOpenDisplay(None);k=(C.c_char*32)();x.XQueryKeymap.argtypes=[C.c_void_p,C.c_char_p];x.XQueryKeymap(d,k);print(sum(bytes(k)))",
    ],
    { env },
  ).toString();
  assert.equal(held.trim(), "0");
  assert.equal(await c({ action: "control", op: "release" }), "inactive");
  await refused({ action: "gesture", steps }, /acquire first/);
  await refused({ action: "viewer_screenshot", window, text: "look" }, /not a remote viewer/);
  // A program that says it is a viewer is taken for one.
  execFileSync("xprop", ["-id", window, "-f", "WM_CLASS", "8s", "-set", "WM_CLASS", "vncviewer"], {
    env,
  });
  const seen = await yes(
    { action: "viewer_screenshot", window, text: "look", path: "viewer.jpg" },
    /viewer window .*vncviewer/,
  );
  assert.match(seen, /"viewer":"vncviewer"/);
  assert.ok(statSync(join(s.src, "viewer.jpg")).size > 100);

  // One frame of the window, whose id places marks by the picture's pixels.
  const framed = await yes(
    { action: "capture_scoped", window, text: "draw on it", silent: true },
    /take a picture of window/,
  );
  const meta = JSON.parse(framed);
  assert.equal(meta.timestampKind, "read");
  assert.ok(meta.acquiredMs > 0 && meta.width === Number(wide));
  const next = await c({ action: "canvas", op: "create", basis: meta.observationId });
  const on2 = Number(/canvas (\d+)/.exec(next)[1]);
  await c({
    action: "canvas",
    op: "add",
    basis: meta.observationId,
    canvas: on2,
    mark: { kind: "fill", x: 10, y: 10, width: 4, height: 4, color: [0, 255, 0, 255] },
  });
  await c({ action: "render_canvas", window, canvas: on2, path: "placed.png" });
  assert.match(pixel("placed.png", 12, 12), /^(lime|#00FF00|srgba?\(0,255,0)/);

  // The picture and the tree from one call.
  const both = await s.call("computer", { action: "observe", window });
  assert.equal(both.part.type, "image");
  assert.match(both.text, /Orders/);
});

test("the person's Escape stops the input, and a key of theirs makes ours wait", async (t) => {
  const d = await desktop(t);
  const env = { ...process.env, ...d.env };
  const { s, c } = computer(t, d);
  const theirs = (key) => execFileSync("xdotool", ["key", key], { env });
  await c({ action: "wait", seconds: 1 });
  theirs("shift");
  const began = Date.now();
  await c({ action: "move", x: 50, y: 50 });
  assert.ok(Date.now() - began > 3500, `${Date.now() - began} ms`);
  const typing = s.call("computer", { action: "type", text: "word ".repeat(200) });
  await new Promise((r) => setTimeout(r, 1500));
  theirs("Escape");
  const stopped = await typing;
  assert.ok(stopped.bad && /UserIntervened/.test(stopped.text), stopped.text);
  const after = await s.call("computer", { action: "screenshot" });
  assert.ok(after.bad && /pressed Escape/.test(after.text), after.text);
});

test("where the person cannot be heard no input is sent, unless their settings accept that", async (t) => {
  const d = await desktop(t);
  // A folder where the listener writes its process number: it cannot start.
  const deaf = (s) =>
    mkdirSync(join(s.env.AGENT_STATE, "person", "pid", "taken"), { recursive: true });
  const first = computer(t, d);
  deaf(first.s);
  const refused = await first.s.call("computer", { action: "move", x: 40, y: 40 });
  assert.ok(refused.bad, refused.text);
  assert.match(refused.text, /no input is sent.*libXi.*computer\.unwatched_input true/);
  const second = computer(t, d, { unwatched_input: true });
  deaf(second.s);
  await second.c({ action: "move", x: 40, y: 40 });
});

test("a gesture stays held between steps, and a read-only run changes nothing", async (t) => {
  const d = await desktop(t);
  const env = { ...process.env, ...d.env };
  const { s, c } = computer(t, d);
  const window = (await c({ action: "windows" })).match(/^(\d+)/m)[1];
  const asked = (args) => {
    const call = s.call("computer", args);
    return s.answer("y").then(() => call);
  };
  const acquired = await asked({ action: "control", op: "acquire", text: "test" });
  assert.ok(!acquired.bad, acquired.text);
  const held = await asked({
    action: "gesture_start",
    window,
    steps: [
      { op: "startDrag", x: 5, y: 5 },
      { op: "holdKey", key: "shift" },
    ],
  });
  assert.match(held.text, /^held: /, held.text);
  const mask = () =>
    execFileSync(
      "python3",
      [
        "-c",
        "import ctypes as C\nx=C.CDLL('libX11.so.6');x.XOpenDisplay.restype=C.c_void_p\nd=x.XOpenDisplay(None);x.XDefaultRootWindow.argtypes=[C.c_void_p];x.XDefaultRootWindow.restype=C.c_ulong\nr,c=C.c_ulong(),C.c_ulong();i=[C.c_int() for _ in range(4)];m=C.c_uint()\nx.XQueryPointer.argtypes=[C.c_void_p,C.c_ulong]+[C.c_void_p]*7\nx.XQueryPointer(d,x.XDefaultRootWindow(d),C.byref(r),C.byref(c),*[C.byref(v) for v in i],C.byref(m));print(m.value & (1|256))",
      ],
      { env },
    )
      .toString()
      .trim();
  assert.equal(mask(), "257");
  const more = await asked({
    action: "gesture_advance",
    steps: [{ op: "moveRelative", x: 10, y: 0 }],
  });
  assert.match(more.text, /made: move by/, more.text);
  assert.match((await s.call("computer", { action: "gesture_finish" })).text, /finished/);
  assert.equal(mask(), "0");
  const script = "return `${args.word} ${(await computer.windows()).length > 0}`;";
  assert.match(
    await c({ action: "run", script, args: { word: "seen" }, read_only: true }),
    /seen true/,
  );
  const refused = await s.call("computer", {
    action: "run",
    script: "await computer.click({x:1,y:1})",
    read_only: true,
  });
  assert.ok(refused.bad && /read-only run may not click/.test(refused.text), refused.text);
});

test("what the desktop can do, the focused window and what changed are asked", async (t) => {
  const d = await desktop(t);
  const { c } = computer(t, d);
  assert.deepEqual(JSON.parse(await c({ action: "capabilities" })), {
    platform: "x11",
    capture: true,
    input: true,
    accessibility: true,
    clipboard: true,
    background_input: true,
  });
  assert.equal(JSON.parse(await c({ action: "features" })).gestures, true);
  const first = (await c({ action: "windows" })).match(/^(\d+)/m)[1];
  await c({ action: "focus", window: first });
  assert.equal(JSON.parse(await c({ action: "focused_window" })).focused, true);
  await c({ action: "tree_delta" });
  assert.equal(await c({ action: "tree_delta" }), "nothing changed");
  assert.equal(await c({ action: "close" }), "closed");
});

test("an element is clicked and typed at, and found by what it holds", async (t) => {
  const d = await desktop(t);
  const { c } = computer(t, d);
  await tree(c);
  assert.match(await c({ action: "find", value: "no such words" }), /nothing mentions/);
  const field = (await c({ action: "find", value: "one two", limit: 1 })).match(/^\[([\d.]+)\]/)[1];
  await c({ action: "act", element: field, act: "double_click" });
  await c({ action: "act", element: field, act: "type", text: "typed" });
  assert.match(await c({ action: "find", value: "typed" }), /text /);
});

test("the tree is narrowed and walked, and keys are held with the mouse", async (t) => {
  const d = await desktop(t);
  const { c } = computer(t, d);
  const role = "menu item";
  const found = (await c({ action: "find", role, limit: 1 })).split("\n");
  assert.equal(found.length, 1, found.join("|"));
  const id = found[0].match(/^\[([\d.]+)\]/)[1];
  const up = await c({ action: "act", element: id, act: "parent" });
  const parent = up.match(/^\[([\d.]+)\]/)[1];
  assert.match(
    await c({ action: "act", element: parent, act: "children" }),
    new RegExp(`\\[${id}\\]`),
  );
  const shallow = await c({ action: "tree", depth: 1 });
  assert.ok(
    shallow.split("\n").every((l) => l.length - l.trimStart().length <= 2),
    shallow,
  );
  assert.match(await c({ action: "hold", x: 40, y: 40, keys: "shift", seconds: 1 }), /held for 1/);
  assert.match(
    await c({ action: "hold", x: 40, y: 40, keys: "shift", seconds: 0.2 }),
    /held for 0\.2/,
  );
  assert.match(await c({ action: "windows", seconds: 2 }), /^\d+ /);
  assert.equal(await c({ action: "windows", app: "no-such-program" }), "");
  assert.match(await c({ action: "scroll", x: 40, y: 40, dy: 250, pixels: true }), /./);
});

test("act_on and expect on the desktop ask the judge", async (t) => {
  const picks = (body) => {
    const [system, asked] = body.messages.map((m) => m.content);
    if (system.includes('"holds"'))
      return { say: JSON.stringify({ holds: asked.includes("menu bar"), reason: "seen" }) };
    const line = asked.split("\n").find((l) => l.startsWith("[") && /text|entry/i.test(l));
    return { say: JSON.stringify({ index: line ? Number(line.slice(1, line.indexOf("]"))) : -1 }) };
  };
  const l = await lab(t, Array(2).fill(picks));
  const d = await desktop(t);
  const s = server(t, ["--answering"], {
    settings: {
      computer: { enabled: true },
      act: { enabled: "on" },
      // The role's first judge cannot be reached, so the next one answers.
      modelRoles: { judge: ["gone/none", "fake/weigher"] },
      providers: { gone: { url: "http://127.0.0.1:9/v1" }, fake: { url: l.url } },
    },
    env: d.env,
  });
  s.answer("y");
  const from = Date.now();
  const acted = await s.call("computer", { action: "act_on", text: "the entry", value: "judged" });
  assert.equal(acted.bad, false, acted.text);
  assert.ok(Date.now() - from < 20_000, "a judge that cannot be reached is not waited for");
  await d.saw(/text judged/);
  const held = await s.call("computer", { action: "expect", text: "there is a menu bar" });
  assert.match(held.text, /"holds":true/);
});

test("a decision model as the judge is asked typed questions, and auto offers it", async (t) => {
  const asked = [];
  const far = createServer(async (req, res) => {
    const body = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
    asked.push([req.url, req.headers.authorization, body]);
    const q = body.questions;
    const entry = q.pick
      ? Object.entries(q.pick.criteria).find(([, d]) => /text|entry/i.test(d))
      : null;
    const answers = q.pick
      ? { pick: { type: "choice", choice: entry ? entry[0] : "none" } }
      : { holds: { type: "noul", noul: 0.9 } };
    res.end(JSON.stringify({ answers }));
  });
  far.listen(0, "127.0.0.1");
  await once(far, "listening");
  t.after(() => far.close());
  const d = await desktop(t);
  const s = server(t, ["--answering"], {
    settings: {
      computer: { enabled: true },
      act: { enabled: "auto" },
      models: { judge: "typesafe/jev-latest" },
    },
    env: {
      ...d.env,
      TYPESAFE_API_KEY: "not-a-key",
      TYPESAFE_BASE_URL: `http://127.0.0.1:${far.address().port}`,
    },
  });
  s.answer("y");
  const acted = await s.call("computer", { action: "act_on", text: "the entry", value: "decided" });
  assert.equal(acted.bad, false, acted.text);
  await d.saw(/text decided/);
  const held = await s.call("computer", { action: "expect", text: "there is a menu bar" });
  assert.match(held.text, /"holds":true/);
  const [url, auth, body] = asked[0];
  assert.equal(url, "/v1/systemone");
  assert.equal(auth, "Bearer not-a-key");
  assert.equal(body.model, "jev-latest");
});
