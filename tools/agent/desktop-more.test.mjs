// The desktop's screen reader tree, text reading, single windows and notices,
// with a GTK program on a real X server.
//   blood build -o agent && node --test desktop-more.test.mjs
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { once } from "node:events";
import { join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";
import { lab } from "./chat-bench.mjs";

const ON = { computer: { enabled: true, max_width: 800 } };

const APP = `
import gi, sys
gi.require_version("Gtk", "3.0")
from gi.repository import Gtk, GLib
w = Gtk.Window(title="Orders"); w.set_default_size(500, 300)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
entry = Gtk.Entry(); label = Gtk.Label(label="WAITING ORDER"); button = Gtk.Button(label="Send order")
button.connect("clicked", lambda b: (label.set_text("SENT " + entry.get_text().upper()), print("sent " + entry.get_text(), flush=True)))
entry.connect("changed", lambda e: print("text " + e.get_text(), flush=True))
for x in (entry, button, label): box.pack_start(x, False, False, 0)
w.add(box); w.show_all(); w.move(100, 50)
GLib.timeout_add(500, lambda: print("ready", flush=True))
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

function standIn(dir, name, body) {
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, name), `#!/bin/sh\n${body}\n`);
  chmodSync(join(dir, name), 0o755);
}

test("reads the tree and acts through it, reads text, one window, and in the background", async (t) => {
  const d = await desktop(t);
  const bin = join(process.env.HOME, `.notice-${process.pid}`);
  standIn(bin, "notify-send", `echo "$@" >> ${bin}/said`);
  const s = server(t, ["--answering"], {
    settings: ON,
    env: { ...d.env, PATH: `${bin}:${process.env.PATH}` },
  });
  s.answer("y");
  const c = async (args) => {
    const r = await s.call("computer", args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  let tree = "";
  for (let k = 0; k < 20 && !tree.includes("Send order"); k++) tree = await c({ action: "tree" });
  assert.match(tree, /frame 'Orders'/);
  const field = tree.match(/\[([\d.]+)\] text /)[1];
  const button = tree.match(/\[([\d.]+)\] (?:push )?button 'Send order'/)[1];
  await c({ action: "act", element: field, act: "set_text", text: "two pizzas" });
  await d.saw(/text two pizzas/);
  await c({ action: "act", element: button, act: "press" });
  await d.saw(/sent two pizzas/);
  assert.match(readFileSync(join(bin, "said"), "utf8"), /now using your screen/);
  assert.equal(readFileSync(join(bin, "said"), "utf8").trim().split("\n").length, 1);

  const read = await c({ action: "ocr" });
  assert.match(read, /\d+,\d+ .*SENT TWO PIZZAS/);
  const id = (await c({ action: "windows" })).match(/(\d+) {2}Orders/)[1];
  const shot = await s.call("computer", { action: "screenshot", window: id });
  const jpeg = Buffer.from(shot.part.data, "base64");
  const frame = jpeg.indexOf(Buffer.from([0xff, 0xc0]));
  assert.equal(jpeg.readUInt16BE(frame + 7), 500);
  const inside = await c({ action: "ocr", window: id });
  const [, x, y] = inside.match(/(\d+),(\d+) {2}.*Send order/);
  await c({ action: "act", element: field, act: "set_text", text: "again" });
  await c({ action: "click", window: id, x: Number(x), y: Number(y) });
  await d.saw(/sent again/);
  await c({ action: "act", element: field, act: "focus" });
  await c({ action: "act", element: field, act: "set_text", text: "" });
  await c({ action: "type", window: id, background: true, text: "quiet" });
  await d.saw(/text quiet/);
  assert.match(await c({ action: "displays" }), /Monitors: 1/);
  const screen = (await c({ action: "displays" })).match(/\+\*?(\S+)/)[1];
  await c({ action: "screenshot", display: screen });
  assert.match(
    (await s.call("computer", { action: "act", element: "9.9", act: "press" })).text,
    /no element 9\.9/,
  );
  spawnSync("rm", ["-rf", bin]);
});

test("on Wayland it uses grim, ydotool and wtype", async (t) => {
  const bin = join(process.env.HOME, `.way-${process.pid}`);
  for (const name of ["ydotool", "wtype"]) standIn(bin, name, `echo "${name} $@" >> ${bin}/log`);
  standIn(bin, "grim", `echo "grim $1 $2" >> ${bin}/log; convert -size 40x30 xc:red jpg:"$3"`);
  t.after(() => spawnSync("rm", ["-rf", bin]));
  const s = server(t, ["--answering"], {
    settings: ON,
    env: { DISPLAY: "", WAYLAND_DISPLAY: "wayland-1", PATH: `${bin}:${process.env.PATH}` },
  });
  s.answer("y");
  const shot = await s.call("computer", { action: "screenshot" });
  assert.equal(shot.part.type, "image", shot.text);
  for (const args of [
    { action: "click", x: 5, y: 6 },
    { action: "type", text: "hi" },
    { action: "key", keys: "ctrl+s" },
    { action: "scroll", dy: 2 },
  ]) {
    const r = await s.call("computer", args);
    assert.equal(r.bad, false, r.text);
  }
  const log = readFileSync(join(bin, "log"), "utf8");
  assert.match(log, /grim -t jpeg/);
  assert.match(log, /ydotool mousemove --absolute -x 5 -y 6\nydotool click 0xC0/);
  assert.match(log, /wtype -\n/);
  assert.match(log, /wtype -M ctrl -k s/);
  assert.match(log, /ydotool mousemove --wheel -x 0 -y -2/);
});

test("/computer on lets the chat start without being asked", async (t) => {
  const l = await lab(t, [{ calls: [["computer", { action: "wait" }]] }, { say: "done." }]);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify(ON));
  const r = await l.type([
    ["›", "/computer on\r"],
    ["may see and drive", "wait a moment\r"],
    ["done.", "/quit\r"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(JSON.stringify(l.asked[1].body.messages), /waited/);
  assert.doesNotMatch(r.out, /Let the model see your screen/);
});

test("running programs are listed, and one is started with a file", async (t) => {
  const d = await desktop(t);
  const data = mkdtempSync(join(tmpdir(), "apps-"));
  t.after(() => rmSync(data, { recursive: true, force: true }));
  const got = join(data, "got");
  standIn(data, "viewer", `echo "$@" > ${got}`);
  mkdirSync(join(data, "applications"));
  for (const [id, name] of [
    ["orders", "Orders"],
    ["idle-viewer", "Idle Viewer"],
  ])
    writeFileSync(
      join(data, "applications", `${id}.desktop`),
      `[Desktop Entry]\nType=Application\nName=${name}\nExec=${join(data, "viewer")} %f\n`,
    );
  const { s, c } = await computer(t, d, { XDG_DATA_HOME: data });
  writeFileSync(join(s.root, "src/note.txt"), "a note");
  assert.match(await c({ action: "apps", name: "idle" }), /idle-viewer {2}Idle Viewer/);
  const running = await c({ action: "apps", running: true });
  assert.match(running, /orders {2}Orders/);
  assert.doesNotMatch(running, /idle-viewer/);
  assert.match(
    await c({ action: "launch", name: "Idle Viewer", path: "note.txt" }),
    /started Idle Viewer/,
  );
  for (let k = 0; k < 100 && !existsSync(got); k++) await new Promise((r) => setTimeout(r, 100));
  assert.match(readFileSync(got, "utf8"), /src\/note\.txt/);

  standIn(data, "gtk-launch", "exit 9");
  const failing = server(t, ["--answering"], {
    settings: ON,
    env: { ...d.env, XDG_DATA_HOME: data, PATH: `${data}:${process.env.PATH}` },
  });
  failing.answer("y");
  const result = await failing.call("computer", { action: "launch", name: "Idle Viewer" });
  assert.ok(result.bad);
  assert.match(result.text, /gtk-launch exited with status 9/);
});

async function computer(t, d, more = {}) {
  const s = server(t, ["--answering"], { settings: ON, env: { ...d.env, ...more } });
  s.answer("y");
  const c = async (args) => {
    const r = await s.call("computer", args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  let tree = "";
  for (let k = 0; k < 20 && !tree.includes("Send order"); k++) tree = await c({ action: "tree" });
  return { s, c, tree };
}

/** The size of a JPEG the tool gave. */
async function sized(s, args) {
  const r = await s.call("computer", args);
  assert.equal(r.part.type, "image", r.text);
  const jpeg = Buffer.from(r.part.data, "base64");
  const frame = jpeg.indexOf(Buffer.from([0xff, 0xc0]));
  return [jpeg.readUInt16BE(frame + 7), jpeg.readUInt16BE(frame + 5)];
}

test("a click reaches a window that is behind; a display's picture is clicked and read", async (t) => {
  const d = await desktop(t);
  const { s, c, tree } = await computer(t, d);
  const field = tree.match(/\[([\d.]+)\] text /)[1];
  await c({ action: "act", element: field, act: "set_text", text: "from behind" });
  const id = (await c({ action: "windows", name: "orders" })).match(/(\d+) {2}Orders/)[1];
  const [, x, y] = (await c({ action: "ocr", window: id })).match(/(\d+),(\d+) {2}.*Send order/);
  const cover = spawn(
    "xterm",
    ["-title", "Cover", "-geometry", "160x50+0+0", "-e", "sleep", "60"],
    {
      env: { ...process.env, ...d.env },
      stdio: "ignore",
    },
  );
  t.after(() => cover.kill());
  for (let k = 0; k < 50 && !(await c({ action: "windows" })).includes("Cover"); k++)
    await new Promise((r) => setTimeout(r, 100));
  assert.doesNotMatch(await c({ action: "ocr" }), /Send order/);
  const said = await c({ action: "click", window: id, x: +x, y: +y, background: true });
  assert.match(said, /pressed (?:push )?button 'Send order'/);
  await d.saw(/sent from behind/);
  assert.match(await c({ action: "windows" }), /Cover/);
  cover.kill();
  await new Promise((r) => setTimeout(r, 500));

  // Two displays, side by side; a place in the picture of one is a place on it.
  const xrandr = (...w) => spawnSync("xrandr", w, { env: { ...process.env, ...d.env } });
  xrandr("--setmonitor", "west", "700/185x700/185+0+0", "screen");
  xrandr("--setmonitor", "east", "300/79x700/185+700+0", "none");
  assert.match(await c({ action: "displays" }), /east/);
  assert.deepEqual(await sized(s, { action: "screenshot", display: "west" }), [700, 700]);
  assert.deepEqual(await sized(s, { action: "screenshot", display: "east" }), [300, 700]);
  await c({ action: "move", display: "east", x: 10, y: 20 });
  const at = spawnSync("xdotool", ["getmouselocation"], { env: { ...process.env, ...d.env } });
  assert.match(at.stdout.toString(), /x:710 y:20 /);
  const [, u, v] = (await c({ action: "ocr", display: "west" })).match(
    /(\d+),(\d+) {2}.*Send order/,
  );
  await c({ action: "act", element: field, act: "set_text", text: "by display" });
  await c({ action: "click", display: "west", x: +u, y: +v });
  await d.saw(/sent by display/);

  assert.deepEqual(await sized(s, { action: "zoom", x: 0, y: 0, to_x: 200, to_y: 80 }), [250, 100]);
  assert.match(await c({ action: "find", text: "send order" }), /button 'Send order'/);
  await c({ action: "act", element: field, act: "focus" });
  await c({ action: "act", element: field, act: "set_text", text: "" });
  const before = Date.now();
  await c({ action: "hold", keys: "shift", seconds: 1 });
  assert.ok(Date.now() - before >= 1000);
  await c({ action: "hold", x: 5, y: 5, seconds: 1 });

  const apps = join(s.root, "share/applications");
  mkdirSync(apps, { recursive: true });
  writeFileSync(
    join(apps, "note-taker.desktop"),
    `[Desktop Entry]\nType=Application\nName=Note Taker\nExec=touch ${s.root}/started\n`,
  );
  const other = await computer(t, d, { XDG_DATA_HOME: join(s.root, "share") });
  assert.match(await other.c({ action: "apps", name: "note" }), /note-taker {2}Note Taker/);
  await other.c({ action: "launch", name: "Note Taker" });
  for (let k = 0; k < 50 && !existsSync(join(s.root, "started")); k++)
    await new Promise((r) => setTimeout(r, 100));
  assert.ok(existsSync(join(s.root, "started")));
});

test("on Wayland the tree and the windows come from what programs tell screen readers", async (t) => {
  const d = await desktop(t);
  const { c, tree } = await computer(t, d, { DISPLAY: "", WAYLAND_DISPLAY: "wayland-1" });
  assert.match(tree, /frame 'Orders'/);
  assert.match(await c({ action: "windows" }), /^\d+\.\d+ {2}.*Orders$/m);
  const button = tree.match(/\[([\d.]+)\] (?:push )?button 'Send order'/)[1];
  await c({ action: "act", element: button, act: "press" });
  await d.saw(/sent/);
});

test("by setting, pictures are as large as omp's, and smaller for Claude", async (t) => {
  const x = spawn("Xvfb", ["-displayfd", "3", "-screen", "0", "4096x2560x24"], {
    stdio: ["ignore", "ignore", "ignore", "pipe"],
  });
  t.after(() => x.kill());
  const [n] = await once(x.stdio[3], "data");
  const env = { DISPLAY: `:${String(n).trim()}` };
  const size = async (settings, more) => {
    const s = server(t, ["--answering", ...more], {
      settings,
      env,
    });
    const shot = s.call("computer", { action: "screenshot" });
    await s.answer("y");
    const { bad, text, part } = await shot;
    assert.equal(part.type, "image", `${bad} ${text}`);
    const png = Buffer.from(part.data, "base64");
    return png[0] === 0x89 ? `${png.readUInt32BE(16)}x${png.readUInt32BE(20)}` : jpegSize(png);
  };
  const omp = { computer: { enabled: true }, defaults: { set: "omp" } };
  const other = ["--engine", "local", "--model=qwen"];
  assert.equal(await size({ computer: { enabled: true } }, other), "1280x800");
  assert.equal(await size(omp, other), "3840x2400");
  assert.equal(await size(omp, ["--engine", "claude"]), "1280x800");
});

function jpegSize(jpeg) {
  let at = 2;
  while (jpeg[at + 1] < 0xc0 || jpeg[at + 1] > 0xc2) at += 2 + jpeg.readUInt16BE(at + 2);
  return `${jpeg.readUInt16BE(at + 7)}x${jpeg.readUInt16BE(at + 5)}`;
}

test("on a Mac a program is opened behind or in front, and a window brought to this Space", async (t) => {
  const d = await desktop(t);
  const mac = mkdtempSync(join(tmpdir(), "mac-"));
  t.after(() => rmSync(mac, { recursive: true, force: true }));
  for (const [name, body] of [
    ["open", `echo "$@" >> "$(dirname "$0")/opened"`],
    ["space", `echo "window $1 is on this Space now"`],
  ])
    writeFileSync(join(mac, name), `#!/bin/sh\n${body}\n`, { mode: 0o755 });
  const s = server(t, ["--answering"], {
    settings: { computer: { enabled: true } },
    env: { ...d.env, AGENT_MAC_STAND_IN: mac },
  });
  s.answer("y");
  const ok = async (args) => {
    const r = await s.call("computer", args);
    assert.equal(r.bad, false, r.text);
    return r.text;
  };
  await ok({ action: "launch", name: "TextEdit", path: "a.txt" });
  await ok({ action: "launch", name: "TextEdit", activate: true });
  await ok({ action: "launch", name: "TextEdit", path: "a.txt", reveal: true });
  const [behind, front, shown] = readFileSync(join(mac, "opened"), "utf8").split("\n");
  assert.match(behind, /^-g -a TextEdit \/.*a\.txt$/);
  assert.equal(front, "-a TextEdit");
  assert.match(shown, /^-R \/.*a\.txt$/);
  assert.equal(
    await ok({ action: "bring_to_current_space", window: "12" }),
    "window 12 is on this Space now\n",
  );
});
