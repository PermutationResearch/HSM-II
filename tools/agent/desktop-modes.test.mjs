// The person's choices for the desktop: the size of a picture, which display it
// shows, and whether input to one window takes the mouse and keyboard.
//   blood build -o agent && node --test desktop-modes.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";

const APP = `
import gi
gi.require_version("Gtk", "3.0")
from gi.repository import Gtk, GLib
def say(x): print(x, flush=True)
w = Gtk.Window(title="Orders"); w.set_default_size(300, 200)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
entry = Gtk.Entry(); button = Gtk.Button(label="Send order")
entry.connect("changed", lambda e: say("text " + e.get_text()))
button.connect("clicked", lambda b: say("sent"))
for x in (entry, button): box.pack_start(x, False, False, 0)
w.add(box); w.show_all(); w.move(100, 50)
o = Gtk.Window(title="Other"); o.set_default_size(100, 100); o.show_all(); o.move(600, 400)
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
  const sh = (...w) =>
    execFileSync(w[0], w.slice(1), { env: { ...process.env, ...env } }).toString();
  return { env, saw, sh };
}

function computer(t, d, settings = {}) {
  const s = server(t, ["--answering"], {
    settings: { computer: { enabled: true, max_width: 1000, ...settings } },
    env: d.env,
  });
  s.answer("y");
  const call = (args) => s.call("computer", args);
  const c = async (args) => {
    const r = await call(args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  const size = async (args = {}) => {
    await c({ action: "screenshot", path: "shot.jpg", ...args });
    return execFileSync("identify", ["-format", "%wx%h", join(s.src, "shot.jpg")]).toString();
  };
  const window = async () => (await c({ action: "windows", name: "Orders" })).split(" ")[0];
  return { s, c, call, size, window };
}

test("max_height holds a picture down, and x and y mean the smaller picture", async (t) => {
  const d = await desktop(t);
  const { c, size } = computer(t, d, { max_height: 350 });
  assert.equal(await size(), "500x350");
  await c({ action: "move", x: 100, y: 100 });
  assert.match(d.sh("xdotool", "getmouselocation"), /x:200 y:200/);
});

test("computer.display shows the focused window's display, all of them, or a named one", async (t) => {
  const d = await desktop(t);
  d.sh("xrandr", "--setmonitor", "left", "500/100x700/100+0+0", "screen");
  d.sh("xrandr", "--setmonitor", "right", "500/100x700/100+500+0", "none");
  const listed = d.sh("xrandr", "--listmonitors");
  d.sh("xdotool", "search", "--sync", "--onlyvisible", "--name", "Orders", "windowfocus");
  const active = computer(t, d);
  assert.equal(await active.size(), "500x700", listed);
  await active.c({ action: "move", x: 10, y: 20 });
  assert.match(d.sh("xdotool", "getmouselocation"), /x:10 y:20/);
  assert.equal(await computer(t, d, { display: "all" }).size(), "1000x700");
  const right = computer(t, d, { display: "right" });
  assert.equal(await right.size(), "500x700");
  await right.c({ action: "move", x: 10, y: 20 });
  assert.match(d.sh("xdotool", "getmouselocation"), /x:510 y:20/);
  const wrong = await computer(t, d, { display: "nowhere" }).call({ action: "screenshot" });
  assert.match(wrong.text, /there is no display nowhere/);
});

test("takeover refuse never takes the mouse; fallback stays behind where it can", async (t) => {
  const d = await desktop(t);
  const refuse = computer(t, d, { takeover: "refuse" });
  const id = await refuse.window();
  const before = d.sh("xdotool", "getmouselocation");
  for (const args of [
    { action: "move", x: 5, y: 5 },
    { action: "click", x: 5, y: 5 },
    { action: "focus", window: id },
  ])
    assert.match((await refuse.call(args)).text, /takeover is refuse/);
  assert.equal(d.sh("xdotool", "getmouselocation"), before);

  const usual = computer(t, d);
  await usual.c({ action: "screenshot", window: id });
  // The button, where the window's own picture shows it.
  const at = d.sh("xdotool", "getwindowgeometry", "--shell", id);
  const [, wide] = at.match(/WIDTH=(\d+)/);
  const behind = await usual.c({
    action: "click",
    window: id,
    x: Math.floor(Number(wide) / 2),
    y: 62,
  });
  assert.match(behind, /behind/);
  await d.saw(/sent/);
  assert.equal(d.sh("xdotool", "getmouselocation"), before);
  d.sh("xdotool", "search", "--sync", "--onlyvisible", "--name", "Other", "windowfocus");
  const other = d.sh("xdotool", "getwindowfocus");
  const typed = await usual.c({ action: "type", window: id, text: "abc" });
  assert.match(typed, /brought forward.*has the keyboard again/);
  await d.saw(/text abc/);
  assert.equal(d.sh("xdotool", "getwindowfocus"), other);

  const always = computer(t, d, { takeover: "always" });
  assert.match(await always.c({ action: "click", window: id, x: 20, y: 20 }), /brought forward/);
  const bad = await computer(t, d, { takeover: "sometimes" }).call({ action: "move", x: 1, y: 1 });
  assert.match(bad.text, /fallback, refuse, foreground or always/);
});
