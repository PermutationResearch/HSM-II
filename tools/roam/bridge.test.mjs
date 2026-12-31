import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm, stat, symlink, writeFile } from "node:fs/promises";
import { join, dirname } from "node:path";
import { setTimeout as wait } from "node:timers/promises";
import { settings } from "./configure.mjs";
import { promptOf, provider } from "./provider.mjs";

test("model choices accept provider IDs but no commands or embedded credentials", () => {
  for (const engine of ["codex", "omp", "claude", "local"])
    assert.equal(settings({ engine, model: "vendor/custom:fast" }).model, "vendor/custom:fast");
  for (const url of [
    "https://key@some.invalid/v1",
    "http://remote.invalid",
    "https://example.org/?token=bad",
  ])
    assert.throws(() => settings({ engine: "local", model: "test", url }));
  assert.throws(() => settings({ engine: "acp:command" }));
  assert.throws(() => settings({ engine: "codex", model: "--help" }));
});

test("Pi metadata, tools and system prompts stay out of model input", () => {
  const turns = [
    { role: "system", content: "private" },
    { role: "tool", content: "secret" },
    {
      role: "user",
      content: [
        { type: "text", text: '<sender kind="person" name="private"/>' },
        { type: "text", text: "hi" },
      ],
    },
  ];
  assert.equal(promptOf(turns), "hi");
  const next = promptOf([
    ...turns,
    { role: "assistant", content: "reply" },
    { role: "user", content: "continue" },
  ]);
  assert.match(next, /reply/);
  assert.doesNotMatch(next, /secret|private/);
});

test("the loopback provider rejects anonymous calls", async (t) => {
  const api = await provider({ engine: "codex" }, process.cwd(), () => {});
  t.after(() => api.close());
  const res = await fetch(api.models.providers.blood.baseUrl + "/chat/completions", {
    method: "POST",
    body: "{}",
  });
  assert.equal(res.status, 403);
});

test(
  "Blood Agent palette opens real Pi, changes model, and reopens its transcript",
  {
    skip: !process.env.BLOOD_ROAM_BRIDGE_TEST,
    timeout: 230000,
  },
  async (t) => {
    const bin = process.env.BTERM,
      keep = join(dirname(bin), "keep");
    const root = await mkdtemp("/tmp/brg-");
    const env = {
      HOME: root,
      PATH: join(root, "bin") + ":/usr/bin:/bin:/usr/sbin:/sbin",
      SHELL: "/bin/sh",
      PS1: "$ ",
      HSM_TERM_DIR: join(root, "term"),
      HSM_KEEP_DIR: join(root, "keep"),
      AGENT_API_KEY: "fixture-key",
      AGENT_CONFIG: join(root, "config"),
      AGENT_STATE: join(root, "state"),
      AGENT_KEYCHAIN: join(import.meta.dirname, "../agent/keychain-bench.pl"),
    };
    const opts = { env, cwd: root, encoding: "utf8", timeout: 6000 };
    const ctl = (...args) => spawnSync(bin, ["ctl", ...args], opts).stdout?.trim() || "";
    const calls = [];
    const mock = createServer(async (req, res) => {
      const body = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
      calls.push({
        path: req.url,
        model: body.model,
        auth: req.headers.authorization,
        text: JSON.stringify(body.messages),
      });
      const answer = body.model === "first" ? "Amber signal" : "Azure signal";
      if (body.stream) {
        res.writeHead(200, { "content-type": "text/event-stream" });
        res.end(
          "data: " +
            JSON.stringify({
              choices: [
                { index: 0, delta: { role: "assistant", content: answer }, finish_reason: "stop" },
              ],
            }) +
            "\n\ndata: [DONE]\n\n",
        );
      } else
        res.end(
          JSON.stringify({
            choices: [{ message: { role: "assistant", content: answer }, finish_reason: "stop" }],
          }),
        );
    }).listen(0, "127.0.0.1");
    await once(mock, "listening");
    const url = "http://127.0.0.1:" + mock.address().port + "/v1";
    const agent = join(root, ".local/bin/blood-agent");
    await mkdir(dirname(agent), { recursive: true });
    await symlink(process.env.AGENT_BIN, agent);
    if (process.env.BLOOD_ROAM_TEST_CACHE) {
      await mkdir(join(root, "Library"), { recursive: true });
      await symlink(process.env.BLOOD_ROAM_TEST_CACHE, join(root, "Library/Caches"));
    }
    // The installed guarded Agent must pass the selected ID all the way to
    // each engine. Replace only the final vendor command in this temporary HOME.
    const replies = {
      codex: { type: "item.completed", item: { type: "agent_message", text: "Codex signal" } },
      claude: { type: "result", subtype: "success", result: "Claude signal", session_id: "test" },
      omp: {
        type: "message_end",
        message: { role: "assistant", content: [{ type: "text", text: "OMP signal" }] },
      },
    };
    await mkdir(join(root, "bin"));
    for (const [engine, reply] of Object.entries(replies)) {
      await writeFile(
        join(root, "bin", engine),
        `#!/bin/sh
while [ "$#" -ge 2 ]; do
  if [ "$1" = "--model" ] && [ "$2" = "vendor/${engine}:fast" ]; then
    if [ "${engine}" = codex ]; then echo '{"type":"thread.started","thread_id":"fixture"}'; fi
    echo '${JSON.stringify(reply)}'
    exit 0
  fi
  shift
done
exit 2
`,
        { mode: 0o700 },
      );
    }
    const app = spawn(bin, ["--headless"], { ...opts, timeout: 0, stdio: "ignore" });
    t.after(async () => {
      mock.close();
      if (app.exitCode === null) {
        const done = once(app, "exit");
        ctl("quit");
        await done;
      }
      const list = spawnSync(keep, ["list", "--json"], opts);
      for (const k of JSON.parse(list.stdout || "[]")) spawnSync(keep, ["end", k.name], opts);
      if (process.env.BLOOD_ROAM_TEST_CACHE) await rm(join(root, "Library/Caches"));
      await rm(root, { recursive: true, force: true, maxRetries: 10 });
    });
    async function shows(pane, expected, seconds = 25) {
      const until = Date.now() + seconds * 1000;
      let view = "";
      do {
        view = ctl("view", pane);
        if (view.includes(expected)) return;
        if (view.includes("Ctrl-Q close") && view.includes("failed")) break;
        await wait(150);
      } while (Date.now() < until);
      assert.fail(
        "Missing " + expected + " in " + pane + "; " + view.slice(-490) + "; calls=" + calls.length,
      );
    }
    const pane = "1.2";
    const enter = (value) => ctl("type", pane, value, "--enter");
    await shows("1.1", "$");
    ctl("do", "chat_roam_agent");
    await shows(pane, "Conversation name");
    enter("team");
    await shows(pane, "Engine number");
    enter("4");
    await shows(pane, "Model ID");
    enter("first");
    await shows(pane, "API base URL");
    enter(url);
    await shows(pane, "No messages yet", 95);
    const link = "bterm://chat/roam-agent/team";
    assert.equal(ctl("copy-link"), link);
    enter("remember amber");
    await shows(pane, "Amber signal", 40);
    await shows(pane, "Pi Roam   idle");
    const file = join(root, ".config/blood-roam/agents/team.json");
    assert.equal((await stat(file)).mode & 0o777, 0o600);
    assert.deepEqual(JSON.parse(await readFile(file)), { engine: "local", model: "first", url });
    ctl("type", pane, "\x0c");
    await shows(pane, "Engine number or name [local]");
    enter("");
    await shows(pane, "Model ID [first]");
    enter("second");
    await shows(pane, "Model ID [first] > second");
    await shows(pane, "API base URL [" + url + "]");
    enter("");
    await shows(pane, "Amber signal", 40);
    await shows(pane, "local / second");
    enter("continue");
    await shows(pane, "Azure signal", 40);
    await shows(pane, "Pi Roam   idle");
    assert.deepEqual(
      calls.map((r) => r.model),
      ["first", "second"],
    );
    assert.match(calls[1].text, /remember amber/);
    for (const r of calls) {
      assert.equal(r.path, "/v1/chat/completions");
      assert.equal(r.auth, "Bearer fixture-key");
      assert.doesNotMatch(r.text, /<sender kind=|<identity>/);
    }
    ctl("type", pane, "\x11");
    for (let i = 0; i < 75 && ctl("ls").includes(pane + "  "); i++) await wait(100);
    ctl("open", link);
    await shows("1.3", "Azure signal", 40);
    assert.equal(calls.length, 2);
    let previous = "local";
    for (const [engine, answer] of [
      ["codex", "Codex"],
      ["claude", "Claude"],
      ["omp", "OMP"],
    ]) {
      ctl("type", "1.3", "\x0c");
      await shows("1.3", "Engine number or name [" + previous + "]");
      ctl("type", "1.3", engine, "--enter");
      await shows("1.3", "Model ID or - for provider default >");
      const model = "vendor/" + engine + ":fast";
      ctl("type", "1.3", model, "--enter");
      await shows("1.3", engine + " / " + model, 40);
      await shows("1.3", "Azure signal", 40);
      ctl("type", "1.3", "route test", "--enter");
      await shows("1.3", answer + " signal", 40);
      await shows("1.3", "Pi Roam   idle");
      previous = engine;
    }
    assert.equal(calls.length, 2);
    ctl("type", "1.3", "\x11");
  },
);
