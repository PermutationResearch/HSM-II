// Run with LUAU_DIR pointing at the same Luau binary as ctl.test.mjs.
// Exercise the embedded supervisor itself, including calls made between renders.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";

function embedded(name) {
  const source = readFileSync(new URL(name, import.meta.url), "utf8");
  return source.split('r##"')[1].split('"##')[0];
}
const host = embedded("bt_luau_host.blood");
const prelude = embedded("bt_luau.blood");
const bundle = embedded("bt_luau_bundle.blood");
const skip = !process.env.LUAU_DIR && "set LUAU_DIR to run Luau plugin checks";

async function run(
  t,
  source,
  { caps = "", args = ["command", "go"], files = {}, events = "", mount = false, input = "" } = {},
) {
  const root = mkdtempSync(path.join(tmpdir(), "luau-plugin-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(path.join(root, "main.luau"), source);
  for (const [name, body] of Object.entries(files)) writeFileSync(path.join(root, name), body);
  const proc = spawn("python3", ["-I", "-c", host, prelude, bundle, "main.luau", ...args], {
    cwd: root,
    env: {
      HOME: root,
      PATH: process.env.LUAU_DIR + ":" + process.env.PATH,
      BTERM_CAPS: caps,
      BTERM_UI_SURFACE: mount ? "1" : "0",
      BTERM_EVENTS: events,
    },
    timeout: 15_000,
  });
  let out = "";
  let error = "";
  proc.stdout.on("data", (chunk) => (out += chunk));
  proc.stderr.on("data", (chunk) => (error += chunk));
  proc.stdin.end(input);
  const [status] = await once(proc, "close");
  assert.equal(status, 0, error);
  return out.trim();
}

test("timers cancel, rearm and run in a window context", { skip }, async (t) => {
  const text = await run(
    t,
    `
    tern.command({id="go",run=function()
      local bad = tern.timer(-1, function() error("cancelled") end)
      bad:cancel()
      bad:cancel()
      local thenMs = tern.now()
      tern.timer(30, function(cx)
        assert(tern.now() - thenMs >= 30)
        cx:toast("ok","tick")
        tern.timer(0, function() print("again") end)
      end)
      print("started")
    end})
  `,
  );
  assert.equal(text, "started\nok: tick\nagain");
});

test("independent children deliver lines, raw bytes and exits in order", { skip }, async (t) => {
  const text = await run(
    t,
    String.raw`
    tern.command({id="go",run=function()
      local first, second, buffer, got = nil, nil, "", {}
      first = tern.process.spawn({"sh","-c","cat; printf warn >&2"},{
        stdout=function(line) table.insert(got,line) end,
        exit=function(e)
          assert(e.status == 0 and e.pid == first.pid and e.stderr == "warn")
          assert(table.concat(got,",") == "first,last")
          print("one")
        end})
      second = tern.process.spawn({"cat"},{ split="chunks",
        stdout=function(s) buffer ..= s end,
        exit=function(e)
          assert(e.status == 0 and e.pid ~= first.pid and buffer == "a\0b")
          print("two")
        end})
      first:write("first\r\n")
      second:write("a\0b")
      second:close_stdin()
      first:write("last")
      first:close_stdin()
      assert(not pcall(function() first:write("closed") end))
      local sleeper = tern.process.spawn({"sleep","20"},{exit=function(e)
        assert(e.status == -1)
        print("stopped")
      end})
      sleeper:kill("kill")
    end})
  `,
    { caps: "process" },
  );
  assert.deepEqual(text.split("\n").sort(), ["one", "stopped", "two"]);
});

test("spawn and stream require separate grants", { skip }, async (t) => {
  const text = await run(
    t,
    `
    tern.command({id="go",run=function()
      local ok, why = pcall(tern.process.spawn, {"cat"})
      assert(not ok and string.find(why, "tern.process was not allowed",1,true))
      local ok2, why2 = pcall(tern.fetch, "http://127.0.0.1/", {stream=function() end})
      assert(not ok2 and string.find(why2, "tern.network was not allowed",1,true))
      print("denied")
    end})
  `,
  );
  assert.equal(text, "denied");
});

test("streaming HTTP invokes callbacks before EOF and honors stop", { skip }, async (t) => {
  let count = 0;
  const server = createServer((req, res) => {
    count++;
    res.writeHead(201, { "X-Test": "ok" });
    res.write("hello");
    if (req.url === "/all") setTimeout(() => res.end("world"), 150);
  });
  t.after(() => server.close());
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const text = await run(
    t,
    `
    tern.command({id="go",run=function()
      local url = "http://127.0.0.1:${server.address().port}"
      local head, data = nil, ""
      tern.fetch(url.."/all", {stream=function(bytes, h, cx)
        assert(h.status==201 and h.headers["x-test"]=="ok" and cx)
        assert(head==nil or head==h)
        head=h
        data ..= bytes
      end}):next(function(r)
        assert(data=="helloworld" and r.body=="" and not r.error)
        print("all")
      end)
      tern.fetch(url.."/stop", {timeout_ms=3000,stream=function(bytes)
        assert(bytes=="hello")
        return false
      end}, function(r)
        assert(r.error=="stopped" and not r.timed_out and r.body=="")
        print("stopped")
      end)
    end})
  `,
    { caps: "network" },
  );
  assert.deepEqual(text.split("\n").sort(), ["all", "stopped"]);
  assert.equal(count, 2);
});

test("restricted UI modules and clicks update the host model", { skip }, async (t) => {
  const files = {
    "ui.luau": `
      assert(tern == nil and getfenv == nil and loadstring == nil and print == nil)
      assert(not pcall(require, "hidden"))
      local label = require("label")
      assert(label == require("label"))
      return {
        mount=function(ui,model)
          ui.el("inc","","button")
          ui.bind("inc","click")
          ui.text("inc",label(model.n))
        end,
        event=function(ui,ev) ui.send(ev.key,"increase","1") end,
        update=function(ui,model) ui.text("inc",label(model.n)) end,
      }
    `,
    "label.luau": 'return function(n) return "Count "..n end',
  };
  const text = await run(
    t,
    `
    tern.block.define("count",{
      init=function() return {n=0} end,
      model=function(s) return {n=s.n} end,
      event=function(s,ev)
        assert(ev.ev=="increase" and ev.key=="inc")
        s.n += tonumber(ev.value)
      end,
    })
  `,
    { args: ["ui-service", "count", "ui.luau", '["label.luau"]'], files, events: "inc\ninc" },
  );
  assert.match(text, /\[1\] Count 2$/);
});

test(
  "service-less bundles receive arguments without executing an unrestricted entry",
  { skip },
  async (t) => {
    const text = await run(
      t,
      `
    assert(tern == nil)
    return {mount=function(ui,m)
      ui.el("a","","p")
      ui.text("a",m.kind.." "..m.args[1])
    end}
  `,
      { args: ["ui-block", "hello", "main.luau", "[]", "world"] },
    );
    assert.match(text, /hello world$/);
  },
);

test("scoped styling, menu and confirmation preserve keyed interaction", { skip }, async (t) => {
  const result = await run(
    t,
    `
    return {
      mount=function(ui)
        ui.el("submit","","button")
        ui.text("submit","Change")
        ui.class("submit","accent")
        ui.bind("submit","click")
      end,
      event=function(ui,e)
        if e.ev=="click" then ui.menu(e.key,{{id="apply",label="Apply"}})
        elseif e.ev=="menu" and e.value=="apply" then ui.confirm(e.key,{title="Proceed?"})
        else ui.text(e.key,e.ev) end
      end,
    }
  `,
    {
      args: [
        "ui-block",
        "dialog",
        "main.luau",
        JSON.stringify({ modules: [], styles: ["style.css"] }),
      ],
      files: { "style.css": ".accent {color: #12ab34; font-weight: bold}" },
      events: "submit\nchoice:1\nchoice:2",
    },
  );
  assert.ok(result.includes("\x1b[38;2;18;171;52;1mcancel\x1b[0m"));
});

test("pane metadata needs both an entry declaration and approval", { skip }, async (t) => {
  const program = `return {
    mount=function(ui)
      ui.el("status","","p")
      ui.cap("session","panes")
    end,
    reply=function(ui,ticket,ok,value)
      assert(ticket==1 and not ok)
      ui.text("status",value)
    end,
  }`;
  for (const [caps, capabilities, why] of [
    ["", ["session"], "capability not available"],
    ["session", [], "capability not available"],
    ["session", ["session"], "no local terminal"],
  ]) {
    const text = await run(t, program, {
      caps,
      args: ["ui-block", "hello", "main.luau", JSON.stringify({ modules: [], capabilities })],
    });
    assert.ok(text.includes(why), text);
  }
});

test(
  "bundle canvas draws PNG graphics with named actions and keyboard slider events",
  { skip },
  async (t) => {
    const result = await run(
      t,
      `
  return {
    mount=function(ui)
      ui.el("plot","","canvas")
      ui.attr("plot","width",64)
      ui.attr("plot","height",32)
      ui.canvas("plot",{
        {kind="rect",x=0,y=0,width=64,height=32,fill="#091124"},
        {kind="clip",x=0,y=0,width=20,height=16,items={
          {kind="path",points={{0,0},{18,12}},stroke="white",region="zoom"}
        }},
        {kind="transform",x=20,y=4,items={{kind="text",text="Plot"}}}
      })
      ui.el("slider","","slider")
      ui.slider("slider",{label="Scale",steps={"1x","2x","4x"}})
      ui.focus("slider")
      ui.el("log","","p")
    end,
    event=function(ui,e)
      if e.ev=="hit" then ui.text("log",e.value) end
    end
  }
  `,
      {
        args: ["ui-block", "plot", "main.luau", "[]"],
        events: "key:End\nkey:ArrowLeft\nplot=zoom",
      },
    );
    assert.match(result, /Scale  2x/);
    assert.match(result, /zoom$/);
    const frame = result.match(/\x1b_Ga=T,f=100,q=2,m=0;([A-Za-z0-9+/=]+)/);
    if (frame) {
      const png = Buffer.from(frame[1], "base64");
      assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], [64, 32]);
    } else {
      assert.match(result, /Canvas needs Pillow/);
      t.diagnostic("Install Pillow for pixel checks");
    }
  },
);

test(
  "a native pane consumes acknowledgements and dispatches only its own button",
  { skip },
  async (t) => {
    const event = (msg) => "\x1b_tsp;e;" + JSON.stringify(msg) + "\x1b\\";
    const click = { sf: "plugin", id: "button1", act: "1", ev: "action" };
    const text = await run(
      t,
      `
    return {
      mount=function(ui)
        ui.el("run","","button")
        ui.bind("run","click")
        ui.text("run","Run")
      end,
      event=function(ui, ev)
        assert(ev.key=="run" and ev.ev=="click")
        ui.text("run","Done")
      end,
    }
  `,
      {
        args: ["ui-block", "hello", "main.luau", "[]"],
        mount: true,
        input:
          event({ ev: "ack", sf: "plugin", s: 1 }) +
          event({ ...click, sf: "other" }) +
          event(click),
      },
    );
    const frames = [...text.matchAll(/\x1b_tsp;f;([^\x1b]+)\x1b\\/g)].map((m) => JSON.parse(m[1]));
    assert.deepEqual(
      frames.map((f) => [f.s, f.ops[0][2].c[0].p.text]),
      [
        [1, "1  Run"],
        [2, "1  Done"],
      ],
    );
    assert.match(text, /tsp;x;/);
  },
);
