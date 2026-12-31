import test from "node:test";
import assert from "node:assert/strict";
import vm from "node:vm";
import { readFileSync } from "node:fs";

test("canvas input handlers preserve selection, history, grouping and zoom anchor", () => {
  const source = readFileSync(new URL("bt_canvas.blood", import.meta.url), "utf8")
    .split("<script>")[1]
    .split("</script>")[0];
  const handlers = {},
    buttons = [],
    saves = [];
  const element = () => ({
    style: {},
    dataset: {},
    setAttribute() {},
    appendChild() {},
    addEventListener(k, f) {
      handlers[k] = f;
    },
    classList: { toggle() {} },
  });
  const bar = {
    appendChild(b) {
      buttons.push(b);
    },
    querySelectorAll() {
      return buttons;
    },
  };
  const ctx = vm.createContext({
    crypto,
    structuredClone,
    window: {
      webkit: { messageHandlers: { canvas: { postMessage: (s) => saves.push(JSON.parse(s)) } } },
    },
    document: {
      getElementById: (id) => (id === "bar" ? bar : element()),
      createElementNS: element,
      createElement: element,
    },
    addEventListener: (k, f) => (handlers[k] = f),
  });
  const run = (s) => vm.runInContext(s, ctx);
  run(source);
  run("doc.items=[0,50].map(x=>({kind:'rect',x,y:1,w:20,h:20}))");
  buttons.find((b) => b.id === "select").onclick();
  function click(i, shiftKey = false) {
    handlers.pointerdown({
      target: { closest: () => ({ dataset: { i } }) },
      clientX: 0,
      clientY: 0,
      button: 0,
      shiftKey,
    });
    handlers.pointerup({});
  }
  click(0);
  click(1, true);
  assert.equal(run("history.past.length"), 0);
  const key = (key, opts = {}) => handlers.keydown({ key, preventDefault() {}, ...opts });
  key("g", { metaKey: true });
  key("ArrowRight", { shiftKey: true });
  assert.deepEqual(
    saves.at(-1).items.map((it) => it.x),
    [10, 60],
  );
  assert.ok(saves.at(-1).items[0].group);
  key("z", { metaKey: true });
  assert.deepEqual(
    saves.at(-1).items.map((it) => it.x),
    [0, 50],
  );
  handlers.wheel({ preventDefault() {}, clientX: 80, clientY: 25, deltaY: -80, ctrlKey: true });
  assert.equal(run("at({clientX:80,clientY:25}).join(',')"), "80,25");
  key("0", { metaKey: true });
  const touch = (id, x) => ({
    pointerId: id,
    pointerType: "touch",
    button: 0,
    clientX: x,
    clientY: 100,
    target: {},
  });
  handlers.pointerdown(touch(1, 100));
  handlers.pointerdown(touch(2, 200));
  handlers.pointermove(touch(2, 300));
  assert.equal(run("zoom"), 2);
  assert.equal(run("at({clientX:200,clientY:100})[0]"), 150);
});
