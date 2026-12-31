import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { server } from "./hands-bench.mjs";
import { lab, typing } from "./chat-bench.mjs";

const tool = "terminal_settings";
const attached = (program, socket) => ({
  TERM_PROGRAM: "BloodTerminal",
  HSM_BTERM: program,
  TERN_PANE_SOCKET: socket,
  BTERM_OMP_HOME: "1",
  BTERM_OMP_TSP: "1",
});
const listed = async (s) => (await s.raw("tools/list", {})).tools.find((x) => x.name === tool);

function fixture(t) {
  const root = mkdtempSync("/tmp/bt-settings-");
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const file = join(root, "values");
  const exe = join(root, "test bterm");
  writeFileSync(file, 'chat_style = "reader"\nfold_work = true\nshell = "private"\n');
  writeFileSync(
    exe,
    `#!/bin/sh
[ "$HSM_TERM_SOCKET" = "${root}/live" ] && [ "$1" = ctl ] || exit 3
case "$2" in
  settings) cat "${file}" ;;
  theme) echo "Blood Dark *" ;;
  rename-tab) echo "$3" ;;
  configure) echo "$3" >> "${root}/writes" ;; # intentionally ignores the setting
  *) exit 4 ;;
esac
`,
    { mode: 0o755 },
  );
  return attached(exe, join(root, "live"));
}

test("the display is a direct tool even with OMP command mounting", async (t) => {
  const env = fixture(t);
  const s = server(t, ["--answering"], { env, settings: { tools: { commands: true } } });
  const spec = await listed(s);
  assert.deepEqual(spec.inputSchema.properties.patch.properties.chat_style.enum, [
    "reader",
    "spine",
    "console",
  ]);
  const before = await s.call(tool);
  assert.equal(before.bad, false, before.text);
  assert.deepEqual(JSON.parse(before.text), {
    current: { chat_style: "reader", fold_work: true },
    themes: ["Blood Dark"],
  });
  for (const patch of [
    { shell: "anything" },
    { chat_style: "spine", thought_lines: 6 },
    { chat_style: "spine", theme: "absent" },
    { fold_work: "true" },
    { chat_style: "spine", tabs: "side" },
  ])
    assert.equal((await s.call(tool, { patch })).bad, true);
  assert.deepEqual(
    JSON.parse((await s.call(tool, { patch: { fold_work: true } })).text).changed,
    [],
  );
  const ignored = await s.call(tool, { patch: { chat_style: "spine" } });
  assert.equal(ignored.bad, true);
  assert.match(ignored.text, /did not take effect.*reader/);
  assert.equal(readFileSync(join(env.TERN_PANE_SOCKET, "../writes"), "utf8"), "chat_style\n");
});

test("plan mode can inspect but cannot change the display", async (t) => {
  const s = server(t, ["--answering", "--looking"], { env: fixture(t) });
  assert.equal((await s.call(tool)).bad, false);
  assert.match((await s.call(tool, { patch: { fold_work: false } })).text, /plan mode/);
});

test("no display control for unattended, isolated, detached or restricted agents", async (t) => {
  const env = fixture(t);
  for (const [args, extra] of [
    [[], {}],
    [["--answering"], { AGENT_PROJECT_MODE: "isolated" }],
    [["--answering"], { TERN_PANE_SOCKET: "" }],
    [["--answering", "--tools=read"], {}],
  ]) {
    const s = server(t, args, { env: { ...env, ...extra } });
    assert.equal(await listed(s), undefined);
    assert.ok(!(await s.raw("tools/list", {})).tools.some((t) => t.name === "terminal_control"));
    assert.equal((await s.call(tool, { patch: { fold_work: false } })).bad, true);
  }
});

test("OMP gets the attached profile even with a filtered MCP environment", async (t) => {
  const l = await lab(t, []);
  const env = fixture(t);
  const omp = join(l.root, "omp");
  writeFileSync(
    omp,
    `#!/usr/bin/env node
const { readFileSync, writeFileSync } = require("node:fs");
const { spawnSync } = require("node:child_process");
const s = JSON.parse(readFileSync(".omp/mcp.json")).mcpServers.agent;
const input = JSON.stringify({ id: 1, method: "tools/call", params: { name: "terminal_settings", arguments: {} } }) + "\\n";
const r = spawnSync(s.command, s.args, { env: { HOME: process.env.HOME, PATH: process.env.PATH, ...s.env }, input });
writeFileSync(${JSON.stringify(join(l.root, "result"))}, r.stdout);
console.log(JSON.stringify({type:"message_end",message:{role:"assistant",content:[{type:"text",text:"Profile read."}]}}));
`,
    { mode: 0o755 },
  );
  Object.assign(l.env, env, { OMP_BIN: omp });
  const ui = await typing(
    t,
    l,
    "chat",
    "--engine",
    "omp",
    "--model",
    "some/model",
    "--say",
    "read settings",
  );
  await ui.see(/Profile read\./);
  const result = JSON.parse(readFileSync(join(l.root, "result"))).result;
  assert.equal(result.isError, false, result.content[0].text);
  assert.equal(JSON.parse(result.content[0].text).current.chat_style, "reader");
  ui.type("/quit\r");
});

test(
  "a native chat changes the running Blood display and can undo it",
  { skip: !process.env.BTERM },
  async (t) => {
    const root = mkdtempSync("/tmp/bt-chat-");
    const binary = process.env.BTERM;
    const env = {
      HOME: root,
      PATH: process.env.PATH,
      SHELL: "/bin/sh",
      XDG_CONFIG_HOME: join(root, "config"),
      HSM_TERM_SOCKET: join(root, "live"),
      HSM_TERM_DIR: join(root, "state"),
      HSM_KEEP_DIR: join(root, "keep"),
    };
    const ctl = (...words) =>
      spawnSync(binary, ["ctl", ...words], { cwd: root, env, encoding: "utf8", timeout: 4000 });
    writeFileSync(join(root, "private.toml"), '# Keep this comment\nchat_style = "reader"\n');
    const app = spawn(binary, ["--headless", "--config", join(root, "private.toml")], {
      cwd: root,
      env,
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
      rmSync(root, { recursive: true, force: true, maxRetries: 5 });
    });
    for (let i = 0; i < 80 && ctl("settings").status !== 0; i++) await delay(75);
    const config = join(root, "private.toml");
    const original = readFileSync(config, "utf8");
    for (const pair of [
      ["thought_lines", "8"],
      ["bogus", "1"],
      ["theme", "absent"],
      ["chat_style", "reader"],
    ]) {
      assert.notEqual(ctl("configure", "chat_style", "spine", ...pair).status, 0);
      assert.equal(readFileSync(config, "utf8"), original);
    }
    const before = ctl("settings").stdout;
    assert.match(before, /chat_style = "reader"/);
    const profile = server(t, ["--answering"], { env: attached(binary, env.HSM_TERM_SOCKET) });
    const fields = (await listed(profile)).inputSchema.properties.patch.properties;
    const reported = JSON.parse((await profile.call(tool)).text).current;
    assert.deepEqual(Object.keys(reported).sort(), Object.keys(fields).sort());
    const patch = {};
    for (const [key, spec] of Object.entries(fields)) {
      if (spec.type === "boolean") patch[key] = !reported[key];
      else if (spec.enum) patch[key] = spec.enum.find((v) => v !== reported[key]);
      else if (key === "theme") patch[key] = "Blood Light";
      else patch[key] = spec.maximum !== reported[key] ? spec.maximum : spec.minimum;
    }
    assert.equal(Object.keys(patch).length, 40);
    const l = await lab(t, [{ calls: [[tool, { patch }]] }, { say: "Display updated." }]);
    Object.assign(l.env, attached(binary, env.HSM_TERM_SOCKET), {
      HSM_TERM_SOCKET: join(root, "wrong"),
    });
    const ui = await typing(
      t,
      l,
      "chat",
      "--engine",
      "local",
      "--model",
      "m",
      "--url",
      l.url,
      "--say",
      "customize chat",
    );
    await ui.see(/Display updated\./);
    assert.ok(l.asked[0].body.tools.some((x) => x.function.name === tool));
    const receipt = JSON.parse(l.asked[1].body.messages.find((m) => m.role === "tool").content);
    assert.deepEqual(receipt.changed.sort(), Object.keys(patch).sort());
    assert.match(ctl("settings").stdout, /chat_style = "spine"/);
    const s = server(t, ["--answering"], { env: l.env });
    assert.match(readFileSync(config, "utf8"), /^# Keep this comment/);
    const query = s.call("terminal_control", { words: ["settings", "get", "interface_layout"] });
    assert.match(await s.answer("yes"), /interface_layout/);
    assert.equal((await query).text, `interface_layout = "${patch.interface_layout}"`);
    assert.match(
      (await s.call("terminal_control", { words: ["settings", "catalog", "interface_layout"] }))
        .text,
      /interface_layout/,
    );
    assert.match((await s.call("terminal_control", { words: ["help"] })).text, /configure KEY/);
    const undo = await s.call(tool, receipt.undo);
    assert.equal(undo.bad, false, undo.text);
    assert.equal(ctl("settings").stdout, before);
    ui.type("/quit\r");
  },
);

test("TERN_TSP=0 keeps the first and next reply in the terminal", async (t) => {
  const l = await lab(t, [{ say: "First visible." }, { say: "Still visible." }]);
  Object.assign(l.env, {
    TERM_PROGRAM: "BloodTerminal",
    BTERM_OMP_HOME: "1",
    BTERM_OMP_TSP: "1",
    TERN_TSP: "0",
  });
  const ui = await typing(
    t,
    l,
    "chat",
    "--engine",
    "local",
    "--model",
    "m",
    "--url",
    l.url,
    "--say",
    "first",
  );
  await ui.see(/First visible\./);
  assert.doesNotMatch(ui.all(), /_tsp;[of];/);
  ui.type("second\r");
  await ui.see(/Still visible\./);
  assert.doesNotMatch(ui.all(), /_tsp;[of];/);
  ui.type("/quit\r");
});

test("live workspace commands are scoped, confirmed individually and passed literally", async (t) => {
  const env = fixture(t);
  const s = server(t, ["--answering"], { env, settings: { tools: { commands: true } } });
  const control = (...words) => s.call("terminal_control", { words });
  assert.ok((await s.raw("tools/list", {})).tools.some((t) => t.name === "terminal_control"));
  for (const words of [
    [],
    ["--control", "/tmp/other"],
    ["--file", "/tmp/script"],
    ["account", "login"],
  ]) {
    assert.equal((await control(...words)).bad, true);
  }
  const title = "Window $(echo unexpected)";
  const get = control("settings", "get", "chat_style");
  assert.match(await s.answer("yes"), /chat_style/);
  assert.equal((await get).text, 'chat_style = "reader"');
  assert.equal((await control("settings")).bad, true);
  const denied = control("rename-tab", title);
  assert.match(await s.answer("n"), /rename-tab/);
  assert.match((await denied).text, /declined/);
  const allowed = control("rename-tab", title);
  assert.match(await s.answer("y"), /rename-tab/);
  assert.equal((await allowed).text.trim(), title);
  const plan = server(t, ["--answering", "--looking"], { env });
  assert.match(
    (await plan.call("terminal_control", { words: ["rename-tab", title] })).text,
    /plan mode/,
  );
});
