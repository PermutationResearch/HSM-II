import assert from "node:assert/strict";
import { PassThrough } from "node:stream";
import { test } from "node:test";
import { createFleetController, openFleetView, terminalText } from "./fleet-view.mjs";

test("fleet navigates live transcripts, steers selected child and confirms stopping", async () => {
  const calls = [];
  const rows = [{ id: "main", name: "main", main: true, status: "idle" },
    { id: "child", name: "review", depth: 1, status: "running" }];
  const runtime = { fleet: async () => structuredClone(rows),
    agentTranscript: async id => [{ role: "assistant", text: `${id} says hello\x1b[2J` }],
    controlAgent: async call => { calls.push(call); if (call.action === "stop") rows[1].status = "stopped"; },
  };
  const controller = createFleetController(runtime);
  await controller.refresh();
  await controller.key("", { name: "down" });
  await controller.key("", { name: "return" });
  assert.match(controller.render(), /child says hello/);
  assert.doesNotMatch(controller.render(), /\x1b/);
  await controller.key("", { name: "return" });
  await controller.key("revise it", {});
  await controller.key("", { name: "return" });
  assert.equal(calls[0].action, "steer"); assert.equal(calls[0].id, "child"); assert.equal(calls[0].message, "revise it");
  await controller.key("x", {});
  assert.equal(calls.length, 1, "first x requests confirmation without stopping");
  await controller.key("x", {});
  assert.equal(calls[1].action, "stop");
  assert.match(controller.render(), /stopped/);
  await controller.key("", { name: "escape" });
  assert.equal(await controller.key("", { name: "escape" }), "exit");
});

test("fleet screen restores terminal state and detaches keyboard handlers on exit", async () => {
  const input = new PassThrough(); input.isTTY = true; input.isRaw = false;
  input.setRawMode = raw => { input.isRaw = raw; };
  const output = { isTTY: true, columns: 60, rows: 20, write: value => { rendered += value; } };
  let rendered = "";
  let ready;
  const painted = new Promise(resolve => { ready = resolve; });
  const runtime = { fleet: async () => { ready(); return [{ id: "main", name: "main", main: true, status: "idle" }]; } };
  const screen = openFleetView(runtime, { input, output, interval: 5 });
  await painted;
  await new Promise(resolve => setImmediate(resolve));
  input.emit("keypress", "", { name: "escape" });
  await screen;
  assert.equal(input.isRaw, false);
  assert.equal(input.listenerCount("keypress"), 0);
  assert.match(rendered, /FleetView/);
  assert.ok(rendered.endsWith("\x1b[?25h\x1b[?1049l"));
  input.destroy();
});

test("terminal transcript strips escape sequences and unsafe controls", () => {
  assert.equal(terminalText("a\x1b[2Jb\x1b]52;c;payload\x07c\x00d"), "abcd");
});

test("empty-prompt arrows open the fleet without consuming typed chat", async () => {
  const { installFleetShortcut } = await import("./fleet-view.mjs");
  const input = new PassThrough(); let opened = 0; let resumed = 0;
  const readline = { line: "draft", pause() {}, resume() { resumed++; }, prompt() {} };
  const shortcut = installFleetShortcut({}, readline, { input, open: async () => { opened++; } });
  input.emit("keypress", "", { name: "down" });
  assert.equal(opened, 0);
  readline.line = "";
  input.emit("keypress", "", { name: "down" });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(opened, 1); assert.equal(resumed, 1);
  await shortcut.close(); assert.equal(input.listenerCount("keypress"), 0); input.destroy();
});
