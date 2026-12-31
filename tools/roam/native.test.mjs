// Uses a disposable HOME with the signed Blood Terminal.app in Applications.
// Only run this against a test HOME. All model calls go to loopback.
import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { lab } from "../agent/chat-bench.mjs";
import { BACKGROUND_CONTEXT as ctx } from "@earendil-works/pi-roam/v1";
import { MySignIns } from "@earendil-works/pi-roam/v1/sign-in";
import { SessionWorkspace } from "@earendil-works/pi-roam/v1/sessions";
import {
  testServer,
  owner,
  person,
  thingsStore,
  ROOT_CONVERSATION,
  TEST_MODEL_PROVIDER,
  testModelProvider,
} from "@earendil-works/pi-roam/v1/testing";
import { pair } from "./profiles.mjs";

const options = { skip: !process.env.BLOOD_AGENT_ROAM_TEST, timeout: 180000 };
test("native /roam follows the Agent model, transcript and tool policy", options, async (t) => {
  const l = await lab(t, [
    { say: "Prior answer" },
    {
      calls: [
        ["read", { path: "greet.txt" }],
        ["write", { path: "blocked.txt", content: "no" }],
        ["bash", { command: "cat greet.txt && printf no > denied-by-shell.txt" }],
      ],
    },
    { say: "Read safely" },
    { say: "Switched model" },
    { say: "Private after off" },
    { say: "Resumed natively" },
  ]);
  const first = await l.pipe(
    [
      "before linking",
      "/roam",
      "/plan",
      "inspect the file",
      "/roam say People only",
      "/model m-large",
      "/roam status",
      "continue please",
      "/roam history",
      "/roam off",
      "private after off",
      "",
    ].join("\n"),
  );
  assert.equal(first.code, 0, first.err);
  assert.match(first.out, /Pi Roam on · local/);
  assert.doesNotMatch(first.out, /disconnected/);
  assert.match(first.out, /m-large · plan mode/);
  assert.equal(l.asked.length, 5);
  assert.equal(l.asked[3].body.model, "m-large");
  assert.ok(!existsSync(join(l.src, "blocked.txt")));
  const results = l.asked[2].body.messages.filter((m) => m.role === "tool");
  assert.match(results[0].content, /hello/);
  assert.match(results[1].content, /plan mode/);
  assert.match(results[2].content, /hello/);
  assert.match(results[2].content, /permitted|denied/i);
  assert.ok(!existsSync(join(l.src, "denied-by-shell.txt")));
  assert.match(JSON.stringify(l.asked[3].body.messages), /Prior answer/);
  assert.doesNotMatch(JSON.stringify(l.asked), /People only|\/roam/);
  const second = await l.pipe("/roam\n/roam history\n/roam off\nkeep going\n", "--resume", "last");
  assert.equal(second.code, 0, second.err);
  assert.match(second.out, /Agent  Read safely/);
  assert.match(second.out, /People only/);
  assert.match(second.out, /Agent  Switched model/);
  assert.doesNotMatch(
    second.out,
    /Agent  (Private after off|Prior answer)|blocked.txt|denied-by-shell.txt|disconnected/,
  );
  assert.equal(l.asked.length, 6);
  assert.match(JSON.stringify(l.asked[5].body.messages), /Private after off/);
  const name = first.out.match(/local · (chat-[0-9-]+)/)[1];
  const session = join(homedir(), ".local/state/blood-roam/native", name, "session.json");
  assert.ok(existsSync(session));
  const turns = readFileSync(join(l.env.AGENT_STATE, name, "turns.jsonl"), "utf8");
  assert.doesNotMatch(turns, /People only|\/roam/);
});

test(
  "paired /roam enforces viewer permissions and separates the local chat",
  options,
  async (t) => {
    const server = await testServer({ plugins: [TEST_MODEL_PROVIDER] }, ctx);
    t.after(() => server.close(ctx));
    const author = await owner(server, ctx);
    const store = await thingsStore(server.host, ctx);
    const provider = await testModelProvider(
      server,
      { workspace: store.pi, by: author, script: ["unused"] },
      ctx,
    );
    const session = await store.makeWorkspace(
      {
        kind: SessionWorkspace.name,
        workspace: store.pi,
        name: "test",
        input: { model: { provider, model: "faux-1", thinking: "off" }, location: null },
        by: { kind: "person", person: author.person },
      },
      ctx,
    );
    const viewer = await person(server, { name: "Reader", in: [session], role: "viewer" }, ctx);
    const origin = "http://127.0.0.1:" + server.port;
    const l = await lab(t, [{ say: "Private reply" }]);
    for (const [key, user] of [
      ["host", author],
      ["reader", viewer],
    ]) {
      const client = await server.client(user, ctx);
      const link = await client.root(
        async (c) => (await (await c.get(MySignIns, {})).linkDevice({ origin }, c)).url,
        ctx,
      );
      await pair(key + process.pid, session, ROOT_CONVERSATION, link);
    }
    const result = await l.pipe(
      [
        "/roam join host" + process.pid,
        "/roam say Room greeting",
        "local question",
        "/roam off",
        "/roam join reader" + process.pid,
        "/roam say Forbidden text",
        "/roam history",
        "/roam off",
        "",
      ].join("\n"),
    );
    assert.equal(result.code, 0, result.err);
    assert.match(result.out, /Sent to Pi people/);
    const reader = result.out.split("Pi Roam paired · reader").at(-1);
    assert.match(reader, /Room greeting/);
    assert.match(reader, /read-only/);
    assert.doesNotMatch(reader, /Private reply|local question|Forbidden text/);
    assert.equal(l.asked.length, 1);
    assert.doesNotMatch(JSON.stringify(l.asked), /Room greeting|Forbidden text/);
  },
);

test(
  "Blood Terminal runs /roam in the active Agent editor",
  {
    skip: !process.env.BLOOD_AGENT_ROAM_TEST || !process.env.BTERM,
    timeout: 150000,
  },
  async (t) => {
    const { spawn, spawnSync } = await import("node:child_process");
    const { setTimeout: delay } = await import("node:timers/promises");
    const { once } = await import("node:events");
    let close = async () => {};
    t.after(() => close());
    const l = await lab(t, [
      { say: "Alpha answer" },
      { say: "Beta answer" },
      { say: "Kept private" },
    ]);
    const env = {
      ...l.env,
      HSM_TERM_DIR: join(l.root, "term"),
      HSM_KEEP_DIR: join(l.root, "keep"),
      AGENT_INSIDE: "1",
      AGENT_OVERLAY: JSON.stringify({
        providers: { studio: { url: l.url, models: ["small", "large"] } },
      }),
    };
    const bin = process.env.BTERM;
    const opts = { env, cwd: l.src, encoding: "utf8", timeout: 6000 };
    const ctl = (...args) => spawnSync(bin, ["ctl", ...args], opts).stdout?.trim() || "";
    const app = spawn(bin, ["--headless", "--cols", "116", "--rows", "38"], {
      ...opts,
      timeout: 0,
      stdio: "ignore",
    });
    close = async () => {
      if (app.exitCode === null) {
        const quit = once(app, "exit");
        ctl("quit");
        await quit;
      }
      const keep = join(bin, "..", "keep");
      const list = spawnSync(keep, ["list", "--json"], opts);
      for (const item of JSON.parse(list.stdout || "[]")) spawnSync(keep, ["end", item.name], opts);
    };
    for (let i = 0; i < 100 && !ctl("ls"); i++) await delay(120);
    const id = ctl(
      "new-tab",
      "--",
      "/usr/bin/env",
      "AGENT_INSIDE=1",
      "AGENT_OVERLAY=" + env.AGENT_OVERLAY,
      process.env.AGENT_BIN,
      "chat",
      l.src,
      "--model",
      "studio/small",
    );
    assert.match(id, /^\d+\.\d+$/);
    const send = (text) => ctl("type", id, text, "--enter");
    async function until(label, check) {
      for (let i = 0; i < 200; i++) {
        if (check()) return;
        await delay(100);
      }
      assert.fail("Agent editor did not reach " + label);
    }
    const shot = async (name) => {
      await delay(500);
      if (process.env.TEST_SHOT) ctl("picture", process.env.TEST_SHOT + "-" + name + ".png");
    };
    const turns = () => {
      const file = join(l.env.AGENT_STATE, l.state()[0] ?? "", "turns.jsonl");
      return existsSync(file) ? readFileSync(file, "utf8") : "";
    };
    await until("first model", () => ctl("bar", id).includes("model studio/small"));
    send("first message");
    await until("first reply", () => turns().includes("Alpha answer"));
    await shot("one");
    send("/roam");
    const name = l.state()[0];
    await until("Pi sign-in", () =>
      existsSync(join(homedir(), ".local/state/blood-roam/native", name, "session.json")),
    );
    await shot("two");
    send("/model studio/large");
    await until("second model", () => ctl("bar", id).includes("model studio/large"));
    send("second message");
    await until("second reply", () => turns().includes("Beta answer"));
    await shot("three");
    send("/roam history");
    await delay(700);
    await shot("history");
    send("/roam off");
    await delay(700);
    await shot("off");
    send("third message");
    await until("final reply", () => turns().includes("Kept private"));
    await shot("final");
    assert.deepEqual(l.state(), [name]);
    assert.deepEqual(
      l.asked.map((x) => x.body.model),
      ["small", "large", "large"],
    );
    assert.match(JSON.stringify(l.asked[2].body.messages), /Alpha answer/);
    assert.doesNotMatch(JSON.stringify(l.asked), /\/roam|Pi Roam/);
    send("/quit");
    await delay(500);
  },
);
