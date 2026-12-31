import test from "node:test";
import assert from "node:assert/strict";
import { cp, mkdtemp, readFile, rm, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { setTimeout as wait } from "node:timers/promises";
import { BACKGROUND_CONTEXT as context } from "@earendil-works/pi-roam/v1";
import { Things } from "@earendil-works/pi-roam/v1/server";
import { MySignIns } from "@earendil-works/pi-roam/v1/sign-in";
import { AgentConversation, SessionWorkspace } from "@earendil-works/pi-roam/v1/sessions";
import {
  owner,
  person,
  ROOT_CONVERSATION,
  testServer,
  TEST_MODEL_PROVIDER,
  thingsStore,
} from "@earendil-works/pi-roam/v1/testing";
import { pair, profile } from "./profiles.mjs";
import { outbox } from "./outbox.mjs";
import { follow } from "./adapter.mjs";

// Hold the scripted model's first answer long enough to enqueue two senders.
// The published fixture's default is to finish immediately.
async function slowProvider(home) {
  const plugin = join(home, "slow-provider");
  await cp(TEST_MODEL_PROVIDER, plugin, { recursive: true });
  const manifest = join(plugin, "plugin.json");
  const metadata = JSON.parse(await readFile(manifest));
  await writeFile(manifest, JSON.stringify({ ...metadata, name: "blood.slow", version: "1.0.0" }));
  const contract = join(plugin, "contract.ts");
  await writeFile(
    contract,
    (await readFile(contract, "utf8")).replaceAll("pi.test-model-provider", "blood.slow"),
  );
  const worker = join(plugin, "worker.ts");
  const source = await readFile(worker, "utf8");
  const start = "faux.setResponses([answerOf(";
  assert.ok(source.includes(start));
  await writeFile(
    worker,
    source
      .replace(
        start,
        "faux.setResponses([async () => { await new Promise(resolve => setTimeout(resolve, 2500)); return answerOf(",
      )
      .replace('?? "ok")]);', '?? "ok"); }]);'),
  );
  return plugin;
}

test("Pi scopes retries, withdrawals and stopped messages to each person", async (t) => {
  const home = await mkdtemp(join(tmpdir(), "delivery-"));
  t.after(() => rm(home, { recursive: true, force: true }));
  const server = await testServer({ plugins: [await slowProvider(home)] }, context);
  t.after(() => server.close(context));
  const store = await thingsStore(server.host, context);
  const author = await owner(server, context);
  const { thing: provider } = await server.host.root(
    async (ctx) =>
      (await ctx.get(Things, {})).make(
        {
          kind: "blood.slow.faux",
          workspace: store.pi,
          name: "Slow",
          input: {},
          by: { kind: "person", person: author.person },
        },
        ctx,
      ),
    context,
  );
  const session = await store.makeWorkspace(
    {
      kind: SessionWorkspace.name,
      workspace: store.pi,
      name: "Queue",
      input: { model: { provider, model: "faux-1", thinking: "off" }, location: null },
      by: { kind: "person", person: author.person },
    },
    context,
  );
  const guest = await person(
    server,
    { name: "Guest", in: [session], role: "participant" },
    context,
  );
  const target = { session, conversation: ROOT_CONVERSATION };
  const origin = "http://127.0.0.1:" + server.port;
  const controller = new AbortController();
  t.after(() => controller.abort());
  async function connect(name, who) {
    const client = await server.client(who, context);
    const link = await client.root(
      async (ctx) => (await (await ctx.get(MySignIns, {})).linkDevice({ origin }, ctx)).url,
      context,
    );
    await pair(name, session, ROOT_CONVERSATION, link, home);
    const credentials = await profile(name, home);
    const device = { client, credentials };
    device.closed = follow(
      credentials,
      (view) => {
        device.view = view;
      },
      controller.signal,
      {
        controls(fn) {
          device.act = fn;
        },
      },
    ).catch((error) => {
      device.error = error;
    });
    device.until = async (check) => {
      for (let i = 0; i < 160; i++) {
        if (device.error) throw device.error;
        if (device.view && check(device.view)) return;
        await wait(35);
      }
      assert.fail("Unexpected state for " + name + " " + JSON.stringify(device.view));
    };
    await device.until((v) => v.send && v.stop);
    return device;
  }
  const alice = await connect("owner", author);
  const bob = await connect("guest", guest);
  const journal = join(home, "pending");
  const first = await outbox(alice.credentials, journal);
  let original;
  const submit = (device, message) =>
    device.client.root(
      async (ctx) => (await ctx.get(AgentConversation, target)).submit(message, ctx),
      context,
    );
  await assert.rejects(
    first.send({ op: "submit", text: "from Alice", to: "people" }, async (message) => {
      original = message;
      await submit(alice, message);
      throw Error("reply lost");
    }),
    /reply lost/,
  );
  assert.equal((await stat(journal)).mode & 0o777, 0o600);
  await assert.rejects(outbox(bob.credentials, journal), /identity/);
  const restarted = await outbox(alice.credentials, journal);
  await restarted.send({ op: "retry" }, async (message) => {
    assert.deepEqual(message, original);
    await submit(alice, message);
  });
  await submit(bob, { ...original, parts: ["from Bob"] });
  await bob.until((v) => v.lines.some((line) => line.endsWith("from Bob")));
  assert.equal(bob.view.lines.filter((line) => line.endsWith("from Alice")).length, 1);
  assert.equal(bob.view.state, "idle");
  assert.equal(bob.view.lines.length, 2);
  const send = (device, text) => device.act({ op: "submit", text });
  assert.ok(await send(alice, "begin"));
  await alice.until((v) => v.state === "working");
  assert.ok(await send(bob, "withdraw me"));
  await bob.until((v) => v.queued);
  const item = bob.view.queued;
  assert.equal(await alice.act({ op: "withdraw", item }), false);
  assert.ok(await bob.act({ op: "withdraw", item }));
  await bob.until((v) => !v.queued);
  assert.ok(await send(bob, "guest draft"));
  assert.ok(await send(alice, "owner draft"));
  await alice.until((v) => v.queued);
  await bob.until((v) => v.queued && v.state === "working");
  assert.ok(await bob.act({ op: "stop" }));
  await alice.until((v) => v.item);
  await bob.until((v) => v.item);
  assert.notEqual(alice.view.item, bob.view.item);
  assert.equal(await bob.act({ op: "take", item: alice.view.item }), false);
  for (const [device, words] of [
    [bob, "guest draft"],
    [alice, "owner draft"],
  ]) {
    assert.ok(await device.act({ op: "take", item: device.view.item }));
    assert.equal(device.view.draft, words);
  }
  controller.abort();
  await Promise.all([alice.closed, bob.closed]);
});
