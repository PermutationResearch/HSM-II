import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readdirSync, mkdirSync, rmSync, writeFileSync, readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { server } from "./hands-bench.mjs";

const binary = process.env.BTERM;
const options = { skip: !binary, timeout: 90000 };
async function profile(t) {
  const root = mkdtempSync("/private/tmp/bt-workspace-");
  const socket = join(root, "live");
  const env = {
    HOME: root,
    SHELL: "/bin/sh",
    PATH: process.env.PATH,
    XDG_CONFIG_HOME: join(root, "config"),
    HSM_TERM_SOCKET: socket,
    HSM_TERM_DIR: join(root, "term"),
    HSM_KEEP_DIR: join(root, "keep"),
  };
  const ctl = (...args) =>
    spawnSync(binary, ["ctl", ...args], { env, cwd: root, encoding: "utf8", timeout: 25000 });
  const app = spawn(binary, ["--headless", "--config", join(root, "isolated.toml")], {
    env,
    cwd: root,
    stdio: "ignore",
  });
  const done = once(app, "exit");
  t.after(async () => {
    if (app.exitCode === null) {
      ctl("quit", "--end-programs");
      const timer = setTimeout(() => app.kill(), 3000);
      await done;
      clearTimeout(timer);
    }
    rmSync(root, { recursive: true, force: true, maxRetries: 8 });
  });
  for (let i = 0; i < 80 && ctl("ls").status !== 0; i++) await delay(100);
  const command = (...args) => {
    const result = ctl(...args);
    assert.equal(result.status, 0, result.stderr + " " + (result.error ?? ""));
    return result.stdout.trim();
  };
  return {
    root,
    command,
    ctl,
    attached: {
      HOME: root,
      HSM_BTERM: binary,
      TERM_PROGRAM: "BloodTerminal",
      TERN_PANE_SOCKET: socket,
    },
  };
}

test(
  "Luau keeps closures, isolates sessions and applies real window changes",
  options,
  async (t) => {
    const { root, command, ctl } = await profile(t);
    const lua = (code, session = "first") => JSON.parse(command("lua", session, code));
    assert.equal(
      lua("local n=0; function nextNumber() n+=1; return n end; return nextNumber()"),
      1,
    );
    assert.deepEqual(lua("return nextNumber(), 4, true"), [2, 4, true]);
    assert.equal(lua("return nextNumber==nil", "other"), true);
    assert.equal(lua("return cx:configure({Appearance={pane_gap=12}}).current.pane_gap"), 12);
    assert.match(command("settings"), /pane_gap = 12\.0/);
    assert.equal(lua('return cx.settings:get("Appearance.pane_gap")'), 12);
    assert.equal(lua('return cx.settings:get("appearance").pane_gap'), 12);
    assert.equal(lua('return cx.settings:set("pane_gap",10)'), 10);
    assert.equal(lua("return cx.settings:set_many({Appearance={pane_gap=12}}).pane_gap"), 12);
    assert.equal(lua('return cx.settings:list("appearance").pane_gap'), 12);
    assert.ok(lua('return cx.settings:describe("pane_gap").type'));
    assert.ok(lua("return #cx.settings:themes()") > 0);
    assert.notEqual(
      ctl("lua", "first", "return cx.settings:set_many({pane_gap=9,unknown_key=true})").status,
      0,
    );
    assert.equal(lua('return cx.settings:get("pane_gap")'), 12);
    assert.ok(lua("return cx:inspect()").windows.length);
    assert.ok(lua("return #cx.actions:list()") > 0);
    assert.deepEqual(
      lua(`local a=cx.processes:start({"/bin/echo","one"})
    local b=cx.processes:start({"/bin/echo","two"})
    local result=await_all({b,a})
    return result[1].stdout,await(a).stdout`),
      ["two\n", "one\n"],
    );
    assert.deepEqual(lua('return tern.json.decode([[{"a":null,"b":[]}]])'), { a: null, b: [] });
    assert.notEqual(ctl("lua", "first", "local x={};x.a=x;return x").status, 0);
    assert.equal(lua("return nextNumber()"), 3);
    const folder = join(root, ".config/bterm/plugins/sample");
    mkdirSync(folder, { recursive: true });
    writeFileSync(
      join(folder, "plugin.json"),
      JSON.stringify({ name: "sample", window: "window.luau", capabilities: ["process"] }),
    );
    writeFileSync(
      join(folder, "window.luau"),
      `local tern=require("tern")
tern.carly.export("pair",{sig="()"},function(optional,cx,call) return optional==nil,42 end)
tern.carly.context(function(cx) return "Pane "..tostring(cx.session:focused()) end)
tern.carly.export("later",{sig="() -> string",doc="Read process output"},function(cx,call)
  tern.process.run({"/bin/echo","received"},function(r,fresh)
    assert(fresh.session:focused()==1)
    assert(call:reply(r.stdout))
    assert(call.cancelled and not call:reply("duplicate"))
  end)
  return call:wait(5000)
end)`,
    );
    assert.deepEqual(lua("return await(plugins.sample.pair())"), [true, 42]);
    const info = lua('return help("plugins.sample")');
    assert.equal(info.context, "Pane 1");
    assert.equal(info.exports.later.doc, "Read process output");
    assert.notEqual(ctl("lua", "first", "return plugins.sample.later()").status, 0);
    // Model a previously approved test plugin in the disposable fixture only.
    writeFileSync(join(root, ".config/bterm/plugins/.allowed-sample"), "process ");
    assert.equal(lua("return await(plugins.sample.later())"), "received\n");
    writeFileSync(
      join(folder, "window.luau"),
      `require("tern").carly.export("pair",{},function(cx,call) return "new" end)`,
    );
    assert.deepEqual(lua("return plugins.sample.pair(), nextNumber()"), ["new", 4]);
  },
);

test(
  "live MCP tools require approval, edit canvas in a batch and return a real picture",
  options,
  async (t) => {
    const { root, command, attached } = await profile(t);
    const file = join(root, "demo.canvas");
    const s = server(t, ["--answering"], {
      env: attached,
      settings: { tools: { commands: true } },
    });
    const names = (await s.raw("tools/list", {})).tools.map((x) => x.name);
    for (const key of [
      "terminal_lua",
      "canvas_read",
      "canvas_edit",
      "canvas_shot",
      "canvas_history",
    ])
      assert.ok(names.includes(key), key);
    const invoke = async (name, input, answer = "y", bad = false) => {
      const result = s.call(name, input);
      assert.ok((await s.answer(answer)).includes(name));
      const output = await result;
      assert.equal(output.bad, bad, output.text.slice(0, 300));
      return output;
    };
    await invoke("terminal_lua", { code: "return 2" }, "n", true);
    assert.equal(
      JSON.parse((await invoke("terminal_lua", { code: "value=99; return value" })).text),
      99,
    );
    assert.equal(JSON.parse((await invoke("terminal_lua", { code: "return value+1" })).text), 100);
    const ops = [
      {
        op: "add",
        shape: { id: "box", kind: "rect", x: 12, y: 13, w: 80, h: 50, fill: "#dc3545" },
      },
      { op: "add", shape: { id: "label", kind: "text", x: 3, y: 44, text: "Hi" } },
      { op: "align", ids: ["label", "box"], edge: "left" },
      { op: "group", ids: ["box", "label"], group: "pair" },
      { op: "move", id: "pair", dx: 20, dy: 15 },
      { op: "rotate", id: "box", degrees: 30 },
      { op: "style", id: "label", style: { fontSize: 20, color: "#334455" } },
      { op: "text", id: "label", text: "Blood" },
      { op: "order", id: "box", where: "front" },
    ];
    const receipt = JSON.parse((await invoke("canvas_edit", { file, ops, open: true })).text);
    assert.ok(receipt.pane, JSON.stringify(receipt));
    assert.deepEqual(JSON.parse(command("canvases")), [file]);
    assert.deepEqual(JSON.parse(command("lua", "board", "return cx.boards:list()")), [file]);
    const before = readFileSync(file, "utf8");
    const view = JSON.parse((await invoke("canvas_read", { file })).text);
    assert.equal(view.items[0].x, 23);
    assert.equal(view.items[0].text, "Blood");
    assert.equal(view.items[1].rotation, 30);
    assert.equal(view.history.past.length, 1);
    await invoke(
      "canvas_edit",
      {
        file,
        ops: [
          { op: "delete", id: "label" },
          { op: "delete", id: "missing" },
        ],
      },
      "y",
      true,
    );
    assert.equal(readFileSync(file, "utf8"), before);
    const png = await invoke("canvas_shot", { file, area: { x: 0, y: 0, w: 160, h: 120 } });
    assert.equal(png.part.type, "image", png.text.slice(0, 120));
    assert.equal(Buffer.from(png.part.data, "base64").readUInt32BE(16), 320);
    await invoke("canvas_history", { file, action: "undo" });
    assert.deepEqual(JSON.parse(readFileSync(file)).items, []);
    await invoke("canvas_history", { file, action: "redo" });
    assert.equal(JSON.parse(readFileSync(file)).items.length, 2);
    const read = JSON.parse(command("lua", "board", `return cx:canvas_read("${file}")`));
    assert.equal(read.items[1].id, "box");
    await invoke("canvas_edit", {
      file,
      ops: [
        { op: "ungroup", id: "pair" },
        { op: "resize", id: "box", w: 150, h: 80 },
        { op: "retype", id: "box", kind: "ellipse" },
        { op: "delete", id: "label" },
      ],
    });
    const final = JSON.parse(readFileSync(file)).items;
    assert.equal(final.length, 1);
    assert.equal(final[0].kind, "ellipse");
    assert.equal(final[0].w, 150);
    assert.equal(final[0].group, undefined);
    const folder = join(root, "term", "canvas");
    const pages = readdirSync(folder).map((view) =>
      readFileSync(join(folder, view, "canvas.html"), "utf8"),
    );
    assert.ok(pages.some((page) => page.includes('"kind":"ellipse"')));
  },
);

test(
  "a listening TSP program gets negotiated edits, selection, undo and send",
  options,
  async (t) => {
    const { root, command, ctl } = await profile(t);
    const program = join(root, "listener.cjs");
    const events = join(root, "events");
    writeFileSync(events, "");
    writeFileSync(
      program,
      String.raw`
    const fs=require("node:fs");
    const send=(kind,data)=>process.stdout.write("\x1b_tsp;"+kind+";"+JSON.stringify(data)+"\x1b\\");
    process.stdin.setRawMode(true);
    process.stdin.setEncoding("utf8");
    let buffer="";
    process.stdin.on("data",part=>{
      fs.appendFileSync("bytes",JSON.stringify(part)+"\n");
      buffer+=part;
      while(buffer.includes("\x1b\\")) {
        const end=buffer.indexOf("\x1b\\");
        const data=buffer.slice(0,end); buffer=buffer.slice(end+2);
        const packet=data.match(/\x1b_tsp;[er];(.+)$/);
        if(packet) fs.appendFileSync("events",packet[1]+"\n");
      }
    });
    send("q",{q:"hello",v:[1],features:["edit","send","undo"]});
    send("o",{id:"form"});
    send("f",{sf:"form",s:1,ops:[
      ["add","main","form",null,{id:"main",k:"col",c:[
        {id:"field",k:"input",p:{text:"A😀B",hold:["space"],typeahead:true}},
        {id:"compose",k:"input",p:{text:"",sendable:true}}
      ]}],["focus","field"]
    ]});
  `,
    );
    const heard = () =>
      readFileSync(events, "utf8")
        .trim()
        .split("\n")
        .filter(Boolean)
        .map((x) => JSON.parse(x));
    const wait = async (check) => {
      for (let i = 0; i < 100; i++) {
        if (check(heard())) return;
        await delay(80);
      }
      assert.fail(JSON.stringify(heard()).slice(0, 600) + " " + command("text", "1").slice(-160));
    };
    const tsp = (...args) => command("tsp", "1", ...args);
    tsp("listen", "on");
    command("type", "1", `cd '${root}' && '${process.execPath}' '${program}'`, "--enter");
    await wait((list) => list.some((e) => e.ev === "ack"));
    assert.ok(heard().some((e) => e.r === "hello" && e.features.includes("hold")));
    assert.notEqual(ctl("tsp", "1", "select", "field", "1", "2").status, 0);
    tsp("select", "field", "1", "3");
    assert.equal(JSON.parse(tsp("state", "field")).anchor, 1);
    assert.notEqual(ctl("tsp", "1", "send", "field", "wrong field").status, 0);
    tsp("undo", "field");
    tsp("edit", "field", "1", "3", "ok");
    tsp("focus", "compose");
    tsp("send", "compose", "a new prompt");
    await wait((list) => list.some((e) => e.ev === "send"));
    assert.deepEqual(
      heard()
        .filter((e) => e.ev && e.ev !== "ack")
        .map((e) => e.ev),
      ["undo", "edit", "focus", "send"],
    );
    assert.equal(heard().find((e) => e.ev === "edit").len, 4);
    command("press", "space");
    await wait((list) => list.some((e) => e.ev === "hold" && e.on));
    assert.ok(command("view", "1").includes("A😀 B"));
    const bytes = () =>
      readFileSync(join(root, "bytes"), "utf8")
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line))
        .join("");
    const outside = () => bytes().replace(/\x1b_tsp;[er];[^\x1b]+\x1b\\/g, "");
    assert.equal(outside(), "");
    command("press", "left");
    await wait((list) => list.some((e) => e.ev === "hold" && !e.on) && outside() === " ");
    assert.deepEqual(
      heard()
        .filter((e) => e.ev === "hold")
        .map((e) => e.on),
      [true, false],
    );
  },
);

test(
  "window tasks validate checks, persist state and support plugin actions",
  options,
  async (t) => {
    const { root, command, ctl } = await profile(t);
    const lua = (code, session = "tasks") => JSON.parse(command("lua", session, code));
    const id = lua(
      'return tern.carly.schedule({title="Silent",when="in 2s",check=[[return function(ev,cx,state) if ev.ev=="time" then return false end end]]})',
    );
    assert.equal(id, 1);
    assert.deepEqual(lua("return tern.carly.tasks()", "separate"), []);
    assert.equal(lua("return tern.carly.pause(1)"), true);
    assert.equal(lua('return cx:action("carly_tasks")[1].paused'), true);
    assert.equal(lua("return tern.carly.resume(1)"), true);
    assert.notEqual(
      ctl(
        "lua",
        "tasks",
        'return tern.carly.schedule({title="bad",when="every 5s",prompt="should fail"})',
      ).status,
      0,
    );
    assert.notEqual(
      ctl(
        "lua",
        "tasks",
        'return tern.carly.schedule({title="bad",when="in 1h",check="return function() __host() end"})',
      ).status,
      0,
    );
    await delay(3100);
    const [task] = lua("return tern.carly.tasks()");
    assert.equal(task.done, true);
    assert.equal(task.runs.at(-1).outcome, "quiet");
    assert.deepEqual(lua("return tern.carly.cancel(1),tern.carly.cancel(1)"), [true, false]);
    const folder = join(root, ".config/bterm/plugins/remind");
    mkdirSync(folder, { recursive: true });
    writeFileSync(
      join(folder, "plugin.json"),
      JSON.stringify({ name: "remind", window: "window.luau", capabilities: ["process"] }),
    );
    writeFileSync(
      join(folder, "window.luau"),
      'local t=require("tern"); t.command({id="start",title="Start",run=function(cx) return cx.carly.schedule({title="plugin",when="in 2h",prompt="review"}) end}); t.carly.export("ping",function(cx,call) return true end)',
    );
    writeFileSync(join(root, ".config/bterm/plugins/.allowed-remind"), "process ");
    assert.equal(lua('return cx:action("plugin.remind.start")'), 2);
    assert.equal(lua("return tern.carly.tasks()[1].by"), "plugin:remind");
    assert.equal(lua("cached=plugins.remind.ping; return cached()"), true);
    writeFileSync(join(root, ".config/bterm/plugins/.allowed-remind"), "");
    assert.notEqual(ctl("lua", "tasks", "return cached()").status, 0);
    assert.equal(lua("return tern.carly.cancel(2)"), true);
    assert.equal(lua("return tern.carly.heartbeat(600)"), 600);
    assert.equal(lua('return tern.carly.tasks("all")[1].id'), 0);
    assert.equal(lua("return tern.carly.heartbeat(0)"), 0);
    assert.deepEqual(lua("return tern.carly.pending()"), []);
    writeFileSync(
      join(folder, "window.luau"),
      'local t=require("tern");local n=0; t.on("command_finished",function(ev,cx) if ev.id=="plugin.remind.test" then n+=1 end end);t.command({id="test",run=function(cx) return "done" end});t.carly.export("count",function(cx,call) return n end)',
    );
    lua('return cx.plugins:reload("remind")');
    assert.equal(lua('return cx:action("plugin.remind.test")'), "done");
    assert.equal(lua("return plugins.remind.count()"), 1);
  },
);

test("TSP widgets validate values and emit typed events over the raw PTY", options, async (t) => {
  const { root, command, ctl } = await profile(t);
  const program = join(root, "listener.cjs");
  const events = join(root, "events");
  writeFileSync(events, "");
  writeFileSync(
    program,
    String.raw`
    const fs=require("node:fs");
    const send=(kind,data)=>process.stdout.write("\x1b_tsp;"+kind+";"+JSON.stringify(data)+"\x1b\\");
    process.stdin.setRawMode(true);
    process.stdin.setEncoding("utf8");
    let buffer="";
    process.stdin.on("data",part=>{
      fs.appendFileSync("bytes",JSON.stringify(part)+"\n");
      buffer+=part;
      while(buffer.includes("\x1b\\")) {
        const end=buffer.indexOf("\x1b\\");
        const data=buffer.slice(0,end); buffer=buffer.slice(end+2);
        const packet=data.match(/\x1b_tsp;[er];(.+)$/);
        if(packet && JSON.parse(packet[1]).id==="enabled") send("f",{sf:"form",s:2,ops:[["set","enabled",{value:true}]]});
        if(packet) fs.appendFileSync("events",packet[1]+"\n");
      }
    });
    send("q",{q:"hello",v:[1],features:["edit","send","undo"]});
    send("o",{id:"form"});
    send("f",{sf:"form",s:1,ops:[
      ["add","main","form",null,{id:"main",k:"col",c:[
        {id:"enabled",k:"switch",p:{label:"Enabled",value:false}},
        {id:"locked",k:"switch",p:{disabled:true}},
        {id:"level",k:"slider",p:{min:0,max:20,step:5,value:10,input:true,label:"LightLevel"}},
        {id:"range",k:"slider",p:{min:0,max:20,step:5,value:[5,15]}},
        {id:"when",k:"date",p:{value:"2024-02-29"}},
        {id:"cal",k:"calendar",p:{value:"2024-03-01"}},
        {id:"code",k:"otp",p:{length:6,value:"123"}},
        {id:"options",k:"menu",p:{items:[{id:"add",label:"Add"},{id:"remove",label:"Remove"}]}},
        {id:"words",k:"input",p:{text:"alpha beta gamma"}},
        {id:"language",k:"select",p:{options:["en",{value:"fr",label:"French"}],value:"en"}},
        {id:"views",k:"tabs",p:{tabs:[{id:"a",label:"One"},{id:"b",label:"Two"}]}}
      ]}],["focus","level"]
    ]});
  `,
  );
  const heard = () =>
    readFileSync(events, "utf8")
      .trim()
      .split("\n")
      .filter(Boolean)
      .map((x) => JSON.parse(x));
  const wait = async (check) => {
    for (let i = 0; i < 100; i++) {
      if (check(heard())) return;
      await delay(80);
    }
    assert.fail(JSON.stringify(heard()).slice(0, 600) + " " + command("text", "1").slice(-160));
  };
  const tsp = (...args) => command("tsp", "1", ...args);
  tsp("listen", "on");
  command("type", "1", `cd '${root}' && '${process.execPath}' '${program}'`, "--enter");
  await wait((list) => list.some((e) => e.ev === "ack"));
  assert.ok(heard().some((e) => e.r === "hello" && e.features.includes("hold")));
  const kinds = heard().find((e) => e.r === "hello").kinds;
  for (const k of ["switch", "slider", "select", "tabs", "menu", "date", "otp", "calendar"])
    assert.ok(kinds.includes(k));
  assert.equal(JSON.parse(tsp("state", "enabled")).value, false);
  for (const [field, value] of [
    ["locked", "true"],
    ["enabled", "foo"],
    ["level", "11"],
    ["level", "25"],
    ["language", "xy"],
    ["views", "c"],
  ])
    assert.notEqual(ctl("tsp", "1", "change", field, value).status, 0);
  assert.deepEqual(JSON.parse(tsp("state", "range")).value, [5, 15]);
  assert.equal(JSON.parse(tsp("state", "code")).value, null);
  assert.equal(JSON.parse(tsp("state", "when")).value, "2024-02-29");
  for (const [id, value] of [
    ["range", "[15,5]"],
    ["range", "[5,12]"],
    ["when", "2023-02-29"],
    ["cal", "2026-04-31"],
    ["code", "6"],
    ["options", "invalid"],
  ])
    assert.notEqual(ctl("tsp", "1", "change", id, value).status, 0);
  assert.notEqual(ctl("tsp", "1", "change", "cal", '["2024-04-30","2024-02-29"]').status, 0);
  tsp("change", "cal", '["2024-02-29","2024-03-02"]');
  tsp("next", "cal");
  tsp("previous", "cal");
  tsp("change", "range", "[0,20]");
  tsp("change", "when", "2028-02-29");
  tsp("change", "code", "4");
  tsp("change", "options", "remove");
  tsp("next", "enabled");
  tsp("change", "language", "fr");
  tsp("next", "views");
  command("press", "right");
  await wait((list) => list.some((e) => e.id === "level" && e.value === 15));
  assert.equal(JSON.parse(tsp("state", "enabled")).value, true);
  assert.deepEqual(heard().find((e) => e.id === "range").value, [0, 20]);
  assert.equal(heard().find((e) => e.id === "when").value, "2028-02-29");
  assert.equal(heard().find((e) => e.id === "code").act, "focus");
  assert.equal(heard().find((e) => e.id === "options").act, "remove");
  const inspect = (code) => JSON.parse(command("lua", "form", code));
  assert.equal(inspect("return cx.session:surface(1).sf"), "form");
  assert.equal(inspect('return cx.tsp:state(1,"level").value'), 10);
  const [x] = command("bounds").split(" ").map(Number);
  const y = (key) => {
    const i = command("view", "1")
      .split("\n")
      .findIndex((t) => t.includes(key));
    assert.ok(i >= 0, command("view", "1"));
    return command("row", String(i));
  };
  assert.deepEqual(heard().find((e) => e.id === "cal" && Array.isArray(e.value)).value, [
    "2024-02-29",
    "2024-03-02",
  ]);
  for (const month of ["2024-02", "2024-04"])
    assert.ok(heard().some((e) => e.id === "cal" && e.act === "month" && e.value === month));
  command("click", String(x + 12), y(" 04  05 "));
  await wait((list) =>
    list.some((e) => e.ev === "change" && e.id === "cal" && e.value === "2024-03-04"),
  );
  const slider = y("LightLevel");
  command("drag", String(x + 35), slider, String(x + 130), slider);
  await wait(
    (list) =>
      list.some((e) => e.ev === "input" && e.id === "level") &&
      list.filter((e) => e.ev === "change" && e.id === "level").length >= 2,
  );
  const text = y("alpha beta");
  for (let i = 0; i < 2; i++) command("click", String(x + 25), text);
  const word = JSON.parse(tsp("state", "words"));
  assert.equal(word.cursor - word.anchor, 5);
  command("click", String(x + 25), text);
  const line = JSON.parse(tsp("state", "words"));
  assert.equal(line.cursor - line.anchor, 16);
  assert.ok(heard().some((e) => e.ev === "change" && e.id === "enabled" && e.value === true));
  assert.ok(heard().some((e) => e.ev === "change" && e.id === "language" && e.value === "fr"));
  assert.ok(heard().some((e) => e.ev === "select" && e.id === "views" && e.item === "b"));
});

test(
  "document edits, SQLite results and plugin bindings survive separate window calls",
  options,
  async (t) => {
    const { root, command, ctl } = await profile(t);
    const lua = (code) => JSON.parse(command("lua", "data", code));
    const bad = (code) => assert.notEqual(ctl("lua", "data", code).status, 0);
    assert.equal(lua('return cx.session:resolve("1.1")'), 1);
    assert.equal(lua('b=cx.layout:split(1,"right"); return cx.session:pane(b).focused'), true);
    assert.equal(lua('return cx.layout:move(b,1,"swap")'), true);
    assert.equal(lua("cx.layout:focus(1); return cx.session:focused()"), 1);
    assert.equal(lua("return #cx.session:tabs()[1].panes"), 2);
    assert.equal(lua("return cx:window_key()"), "1");
    assert.equal(lua('cx.layout:name_tab(1,"Data"); return cx.layout:move_to_new_tab(b)'), 2);
    assert.equal(lua("cx.layout:order_tab(2,1); return cx.layout:move_to_tab(b,2)"), true);
    assert.equal(lua("return cx.layout:park(b)"), true);
    assert.equal(lua("return cx.layout:unpark(b)"), true);
    lua("for _,p in cx.session:panes() do if p.pane~=1 then b=p.pane end end; return b");
    assert.equal(lua("cx.layout:close(b); a=cx.layout:new_tab(); return #cx.session:tabs()"), 2);
    assert.equal(lua("cx.layout:close(a); return #cx.session:panes()"), 1);
    const path = join(root, "notes.md");
    const text = "# Start\n## Detail\n~~~\n# Ignore\n~~~\n# End\n";
    writeFileSync(path, text);
    assert.deepEqual(
      lua(`p=${JSON.stringify(path)}; return await(cx.docs:outline(p))`).map((h) => h.title),
      ["Start", "Detail", "End"],
    );
    assert.deepEqual(lua('return await(cx.docs:edit(p,{heading="Start",append="é wow\\n"}))'), {
      from: 6,
      to: 6,
    });
    assert.equal(lua('return await(cx.docs:search(p,"wow"))[1].column'), 3);
    assert.equal(lua("return await(cx.docs:read(p,{from=6,lines=1}))"), "é wow\n");
    assert.equal(lua('return await(cx.docs:edit(p,{line=1,insert="first\\n"})).from'), 1);
    lua('return await(cx.docs:edit(p,{find="wow",replace="new"}))');
    lua('return await(cx.docs:append(p,"done"))');
    assert.equal(lua("return await(cx.docs:save(p))"), true);
    bad('return await(cx.docs:edit(p,{heading="Missing",append="oops"}))');
    assert.equal(
      readFileSync(path, "utf8"),
      "first\n" + text.replace("# End", "é new\n# End") + "done",
    );
    const db = join(root, "test.db");
    assert.equal(
      spawnSync("/usr/bin/sqlite3", [
        db,
        "create table t(n, b, x); insert into t values(9007199254740993,X'00FF',NULL);",
      ]).status,
      0,
    );
    assert.deepEqual(
      lua(`f=${JSON.stringify(db)}; db=await(cx.db:open(f)); return await(cx.db:tables(db))`),
      ["t"],
    );
    assert.match(lua('return await(cx.db:schema(db,"t"))'), /CREATE TABLE/i);
    assert.deepEqual(lua('return await(cx.db:query(db,"SELECT * FROM t"))'), {
      columns: ["n", "b", "x"],
      rows: [[{ integer: "9007199254740993" }, { blob: [0, 255] }, null]],
    });
    assert.deepEqual(lua('return await(cx.db:query(db,"SELECT n FROM t",{limit=0})).rows'), []);
    bad('return await(cx.db:exec(db,"DELETE FROM t"))');
    bad('rw=await(cx.db:open(f,{read_only=false})); return await(cx.db:query(rw,"DELETE FROM t"))');
    assert.equal(
      lua(
        'await(cx.db:exec(rw,"BEGIN")); await(cx.db:exec(rw,"DELETE FROM t")); return await(cx.db:exec(rw,"ROLLBACK"))',
      ),
      null,
    );
    assert.equal(
      lua(
        'return cx.db:query(db,"SELECT count(*) FROM t"):next(function(r,err,ctx) assert(not err and ctx.db); return r.rows[1][1] end)',
      ),
      1,
    );
    const dir = join(root, ".config/bterm/plugins/data");
    mkdirSync(dir, { recursive: true });
    writeFileSync(
      join(dir, "plugin.json"),
      JSON.stringify({ name: "data", window: "window.luau", capabilities: ["fs"] }),
    );
    writeFileSync(
      join(dir, "window.luau"),
      `local t=require("tern")
    t.command({id="off",available=function() return false end,run=function() error("unreachable") end})
    t.command({id="read",keys={"cmd+r"},run=function(c)
        if not c.docs then return "blocked" end
        return c.docs:read(${JSON.stringify(path)},{lines=1}):next(function(s,e,ctx) assert(ctx.db); return s end)
    end})
    t.bind("cmd+k",function(c) return 23 end)`,
    );
    const grant = join(dir, "../.allowed-data");
    writeFileSync(grant, "fs ");
    assert.equal(lua('return cx.plugins:key("data","cmd+r")'), "first\n");
    assert.equal(lua('return cx.plugins:key("data","cmd+k")'), 23);
    assert.equal(lua('return help("plugins.data").commands.off'), null);
    bad('return cx:action("plugin.data.off")');
    writeFileSync(grant, "");
    assert.equal(lua('return cx.plugins:key("data","cmd+r")'), "blocked");
  },
);

test(
  "window API uses actual divider geometry, snapshots, alerts, sessions and key overrides",
  options,
  async (t) => {
    const { command, ctl } = await profile(t);
    const lua = (code) => JSON.parse(command("lua", "suite", code));
    const bad = (code) => assert.notEqual(ctl("lua", "suite", code).status, 0);
    assert.equal(lua("return cx.session:sessions()[1].active"), true);
    assert.equal(lua("return cx.session:find_session(cx.session:pane(1).session)"), 1);
    assert.equal(lua('return cx.session:find_tab("1")'), 1);
    assert.equal(lua("return cx.session:selection(1)==nil"), true);
    assert.equal(lua("return cx.session:clear_alert(1)"), true);
    assert.equal(lua("return cx.session:clear_alert(999)"), false);
    assert.equal(
      lua('p=cx.layout:split(1,"right"); tree=cx.session:layout(1); return tree.root.split'),
      "right",
    );
    assert.equal(lua("return cx.layout:set_ratio(1,tree.root.id,0.3)"), true);
    assert.ok(Math.abs(lua("return cx.session:layout(1).root.ratio") - 0.3) < 0.001);
    assert.equal(lua('snap=cx.layout:snapshot(); return cx.layout:resize(p,"right",3)'), true);
    assert.ok(lua("return cx.session:layout(1).root.ratio") > 0.3);
    assert.equal(
      lua('cx.layout:even(1); cx.layout:color_tab(1,"blue"); return cx.session:layout(1).color'),
      "Blue",
    );
    assert.equal(lua("return cx.session:layout(1).root.ratio"), 0.5);
    assert.equal(lua("return cx.layout:restore(snap)"), true);
    assert.ok(Math.abs(lua("return cx.session:layout(1).root.ratio") - 0.3) < 0.001);
    assert.equal(lua("return cx.session:layout(1).color"), "");
    assert.equal(
      lua(
        "local result,err=cx.layout:arrange({tabs={{blocks={1,1}}}}); return not result and err~=nil",
      ),
      true,
    );
    assert.equal(
      lua('return cx.layout:arrange({tabs={{name="Workspace",tab=1,blocks={}}}})[1].name'),
      "Workspace",
    );
    assert.equal(lua("cx.layout:close(p); local ok=cx.layout:restore(snap); return ok"), false);
    assert.equal(lua('return cx.layout:tab({name="Pair",ratio=0.4,split="down",{}, {}})'), 2);
    assert.equal(lua("return cx.session:layout(2).root.split"), "down");
    assert.equal(lua('return cx.settings:bind("ctrl+shift+y","new_tab")'), true);
    assert.equal(lua('return cx.settings:keybinds()["ctrl+shift+y"]'), "new_tab");
    assert.equal(
      lua('cx.settings:unbind("ctrl+shift+y"); return #cx.settings:keybinds()["ctrl+shift+y"]'),
      0,
    );
    assert.equal(
      lua('cx.settings:reset("ctrl+shift+y"); return cx.settings:keybinds()["ctrl+shift+y"]==nil'),
      true,
    );
    assert.equal(lua('cx:toast("info","visible"); return true'), true);
    assert.match(command("toast"), /visible/);
    bad('return cx:toast("??","ignored")');
    assert.equal(lua('return await(cx:prompt({placeholder="Headless"}))==nil'), true);
    assert.equal(lua('return await(cx:pick({items={{label="One"}}}))==nil'), true);
    assert.equal(
      lua('return await(cx:pick({items={{label="One",callback=function() end}}}))==nil'),
      true,
    );
    bad("return cx:pick({items={}})");
    bad('return cx:pick({items={{detail="Missing label"}}})');
    assert.equal(lua('return cx:notify({title="Test"})'), false);
    assert.equal(lua('return cx:notify({title="Test",body="headless"})'), false);
    assert.equal(lua('return cx:remove_notification("one")'), false);
    assert.equal(lua('return cx:copy("untouched")'), false);
    assert.equal(
      lua('return cx.layout:rename_session(cx.session:sessions()[1].id,"Renamed")'),
      true,
    );
    assert.equal(lua("return cx.session:sessions()[1].name"), "Renamed");
    assert.equal(lua('return cx.layout:tab({split="right",{split="down",{},{}},{}})'), 3);
    assert.equal(lua("return cx.session:layout(3).root[1].split"), "down");
    assert.deepEqual(
      lua('floated=cx.session:focused(); return cx.layout:float(floated,nil,"bl")'),
      [true, null],
    );
    assert.equal(command("pip-corner").trim(), "top left");
    assert.deepEqual(lua("return cx.layout:dock(floated)"), [true, null]);
  },
);

test(
  "live panels, keyed view changes, plugin events, annotations, notes and native whiteboards",
  options,
  async (t) => {
    const { command, ctl, root } = await profile(t);
    const lua = (code) => JSON.parse(command("lua", "panels", code));
    const bad = (code) => assert.notEqual(ctl("lua", "panels", code).status, 0);
    assert.equal(
      lua(
        'pane=cx.canvas:open({title="Outline",md="# One\\nFirst\\n# Two\\nSecond",focus=false}); return cx.session:focused()',
      ),
      1,
    );
    assert.equal(lua("return cx.canvas:list()[1].title"), "Outline");
    assert.equal(lua('return cx.canvas:reveal(pane,{anchor="#two"})'), true);
    assert.equal(lua('return cx.canvas:reveal(pane,{heading="Unknown"})'), false);
    await delay(350);
    assert.match(command("view", "2"), /Second/);
    assert.doesNotMatch(command("view", "2"), /First/);
    assert.equal(
      lua(
        'cx.canvas:set(pane,{view={k="col",c={{key="summary",k="text",p={text="Old"}}}}}); cx.canvas:set(pane,{set={summary={k="text",p={text="New"}}}}); return cx.canvas:get(pane).view.c[1].p.text',
      ),
      "New",
    );
    bad('return cx.canvas:set(pane,{set={["unknown.child"]=false}})');
    assert.equal(
      lua(
        'return cx.session:annotate(pane,{id="a",ranges={{node="summary",from=0,to=3}},badge="Check"})',
      ),
      true,
    );
    assert.equal(lua("return cx.session:annotations(pane)[1].badge"), "Check");
    assert.equal(lua("return cx.session:view(pane).annotations[1].id"), "a");
    assert.equal(lua('return cx.session:unannotate(pane,"a")'), true);
    bad('return cx.session:annotate(pane,{id="a",ranges={{node="x",from=5,to=1}}})');
    assert.equal(lua("return cx.session:surface(pane).sf"), "canvas");
    const dir = join(root, ".config/bterm/plugins/panels");
    mkdirSync(dir, { recursive: true });
    writeFileSync(
      join(dir, "plugin.json"),
      JSON.stringify({ name: "panels", window: "window.luau" }),
    );
    writeFileSync(
      join(dir, "window.luau"),
      `local t=require("tern")
    local last=""
    t.block({id="meter",title="Meter",render=function(args,c) return args[1] end})
    t.on("canvas_action",function(ev,c) last=ev.act end)
    t.carly.export("last",function(c,call) return last end)`,
    );
    assert.equal(lua("return cx.session:block_types()[3].kind"), "panels.meter");
    assert.equal(
      lua(
        'pluginPane=cx:new_block("panels.meter",{"hello"},"tab"); return cx.canvas:get(pluginPane).owner',
      ),
      "panels",
    );
    assert.equal(
      lua(
        'cx.session:event(pluginPane,{ev="action",id="foo",act="go"}); return plugins.panels.last()',
      ),
      "go",
    );
    assert.ok(lua('return cx.docs:new_note("Memo","Draft")') > 0);
    assert.ok(lua('w=await(cx.whiteboard:open({how="tab"})); return w') > 0);
    assert.equal(
      lua(
        'added=cx.whiteboard:edit(w,{{op="add",ref="a",type="rect",x=1,y=2,w=50,h=40},{op="move",id="a",dx=5,dy=4}}); return added.shapes[1].x',
      ),
      6,
    );
    assert.equal(lua("return cx.whiteboard:read(w,{ids={added.refs.a}}).shapes[1].y"), 6);
    bad('return cx.whiteboard:edit(w,{{op="delete",id=added.refs.a},{op="delete",id="missing"}})');
    assert.equal(lua("return #cx.whiteboard:read(w).shapes"), 1);
    assert.equal(
      lua('return cx.whiteboard:edit(w,{{op="delete",id=added.refs.a}}).removed[1]==added.refs.a'),
      true,
    );
  },
);

test(
  "Native TSP gestures dispatch swipes, reorder, drop and reversed date ranges on release",
  options,
  async (t) => {
    const { root, command, ctl } = await profile(t);
    const program = join(root, "listener.cjs");
    const events = join(root, "events");
    writeFileSync(events, "");
    writeFileSync(
      program,
      String.raw`
    const fs=require("node:fs");
    const send=(kind,data)=>process.stdout.write("\x1b_tsp;"+kind+";"+JSON.stringify(data)+"\x1b\\");
    process.stdin.setRawMode(true);
    process.stdin.setEncoding("utf8");
    let buffer="";
    process.stdin.on("data",part=>{
      fs.appendFileSync("bytes",JSON.stringify(part)+"\n");
      buffer+=part;
      while(buffer.includes("\x1b\\")) {
        const end=buffer.indexOf("\x1b\\");
        const data=buffer.slice(0,end); buffer=buffer.slice(end+2);
        const packet=data.match(/\x1b_tsp;[er];(.+)$/);

        if(packet) fs.appendFileSync("events",packet[1]+"\n");
      }
    });
    send("q",{q:"hello",v:[1],features:["edit","send","undo"]});
    send("o",{id:"form"});
    send("f",{sf:"form",s:1,ops:[
      ["add","main","form",null,{id:"main",k:"col",c:[
        {id:"cal",k:"calendar",p:{range:true,value:"2024-03-01"}},
        {id:"deck",k:"col",p:{actions:{swipe:{right:"accept",left:"reject"}}},c:[
          {id:"card",k:"text",p:{text:"SwipeCard",actions:{click:"read"}}}]},
        {id:"layers",k:"col",p:{drag:"reorder"},c:[
          {id:"first",k:"text",p:{text:"LayerOne"}},
          {id:"second",k:"text",p:{text:"LayerTwo"}}]},
        {id:"dest",k:"text",p:{text:"TargetSlot",drop:"transfer"}},
        {id:"choice",k:"select",p:{options:["en",{value:"fr",disabled:true},"de"],value:"en"}},
        {id:"menu",k:"menu",p:{items:[{id:"hide",hidden:true},{id:"flag",checked:false},{id:"freeze",disabled:true}]}},
        {id:"interval",k:"slider",p:{label:"SpanTest",min:0,max:20,step:5,value:[5,15],input:true}}
      ]}],["focus","choice"]
    ]});
  `,
    );
    const heard = () =>
      readFileSync(events, "utf8")
        .trim()
        .split("\n")
        .filter(Boolean)
        .map((x) => JSON.parse(x));
    const wait = async (check) => {
      for (let i = 0; i < 100; i++) {
        if (check(heard())) return;
        await delay(80);
      }
      assert.fail(JSON.stringify(heard()).slice(0, 600) + " " + command("text", "1").slice(-160));
    };
    const tsp = (...args) => command("tsp", "1", ...args);
    tsp("listen", "on");
    command("type", "1", `cd '${root}' && '${process.execPath}' '${program}'`, "--enter");
    await wait((list) => list.some((e) => e.ev === "ack"));
    const [x] = command("bounds").split(" ").map(Number);
    const y = (key) => {
      const i = command("view", "1")
        .split("\n")
        .findIndex((t) => t.includes(key));
      assert.ok(i >= 0, command("view", "1"));
      return command("row", String(i));
    };
    const drag = (a, b, u, v) => command("drag", String(x + a), y(b), String(x + u), y(v));
    command("press", "down");
    await wait((rows) => rows.some((e) => e.id === "choice" && e.value === "de"));
    for (const [id, val] of [
      ["choice", "fr"],
      ["menu", "hide"],
      ["menu", "freeze"],
    ])
      assert.notEqual(ctl("tsp", "1", "change", id, val).status, 0);
    tsp("change", "menu", "flag");
    await wait((rows) =>
      rows.some((e) => e.id === "menu" && e.act === "flag" && e.checked === true),
    );
    drag(12, " 11  12 ", 12, " 04  05 ");
    await wait((rows) => rows.some((e) => e.id === "cal"));
    assert.deepEqual(
      heard()
        .filter((e) => e.id === "cal")
        .map((e) => e.value),
      [["2024-03-04", "2024-03-11"]],
    );
    drag(12, "SwipeCard", 40, "SwipeCard");
    drag(12, "SwipeCard", 285, "SwipeCard");
    await wait((rows) => rows.some((e) => e.id === "deck"));
    assert.deepEqual(
      heard()
        .filter((e) => ["deck", "card"].includes(e.id))
        .map((e) => e.act),
      ["accept"],
    );
    command("click", String(x + 15), y("SwipeCard"));
    await wait((rows) => rows.some((e) => e.id === "card" && e.act === "read"));
    drag(12, "LayerOne", 12, "LayerTwo");
    await wait((rows) => rows.some((e) => e.id === "layers"));
    assert.deepEqual(
      heard()
        .filter((e) => e.id === "layers")
        .map((e) => [e.act, e.item, e.value]),
      [["reorder", "first", 1]],
    );
    drag(12, "LayerTwo", 12, "TargetSlot");
    await wait((rows) =>
      rows.some((e) => e.id === "dest" && e.act === "transfer" && e.item === "second"),
    );
    drag(12, "SpanTest", 240, "SpanTest");
    await wait((rows) => rows.some((e) => e.id === "interval" && e.ev === "change"));
    assert.deepEqual(heard().find((e) => e.id === "interval" && e.ev === "change").value, [15, 15]);
    assert.deepEqual(JSON.parse(tsp("state", "interval")).value, [5, 15]);
  },
);
