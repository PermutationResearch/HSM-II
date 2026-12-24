// The desktop's screen reader tree, text reading, single windows and notices,
// with a GTK program on a real X server.
//   blood build -o agent && node --test desktop-more.test.mjs
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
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
