import { setTimeout as wait } from "node:timers/promises";
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { MySignIns } from "@earendil-works/pi-roam/v1/sign-in";
import { BACKGROUND_CONTEXT as context, Question, Request } from "@earendil-works/pi-roam/v1";
import { SessionWorkspace } from "@earendil-works/pi-roam/v1/sessions";
import {
  agentAsks,
  testServer,
  owner,
  person,
  thingsStore,
  ROOT_CONVERSATION,
  TEST_MODEL_PROVIDER,
  testModelProvider,
} from "@earendil-works/pi-roam/v1/testing";
import { follow } from "./adapter.mjs";
import { pane } from "./pane.mjs";
import { pair, profile } from "./profiles.mjs";

test("a real Pi worker streams people chat and ends the viewer's access", async (t) => {
  const server = await testServer({ plugins: [TEST_MODEL_PROVIDER] }, context);
  t.after(() => server.close(context));
  const author = await owner(server, context);
  const store = await thingsStore(server.host, context);
  const provider = await testModelProvider(
    server,
    {
      workspace: store.pi,
      by: author,
      script: ["Review complete"],
    },
    context,
  );
  const session = await store.makeWorkspace(
    {
      kind: SessionWorkspace.name,
      workspace: store.pi,
      name: "Blood test",
      input: { model: { provider, model: "faux-1", thinking: "off" }, location: null },
      by: { kind: "person", person: author.person },
    },
    context,
  );
  const reader = await person(server, { name: "Reader", in: [session], role: "viewer" }, context);
  const target = { session, conversation: ROOT_CONVERSATION };
  const host = await server.client(author, context);
  const viewer = await server.client(reader, context);
  const home = await mkdtemp(join(tmpdir(), "pair-"));
  t.after(() => rm(home, { recursive: true, force: true }));
  const origin = "http://127.0.0.1:" + server.port;
  const link = await viewer.root(async (ctx) => {
    const mine = await ctx.get(MySignIns, {});
    return (await mine.linkDevice({ origin }, ctx)).url;
  }, context);
  await pair("review", session, ROOT_CONVERSATION, link, home);
  await assert.rejects(pair("again", session, ROOT_CONVERSATION, link, home), /refused/);
  const paired = await profile("review", home);
  const frames = [];
  const ready = Promise.withResolvers();
  const updated = Promise.withResolvers();
  const answered = Promise.withResolvers();
  const ac = new AbortController();
  t.after(() => ac.abort());
  let viewAction;
  const watching = follow(
    paired,
    (frame) => {
      frames.push(frame);
      ready.resolve();
      if (frame.lines.some((line) => line.includes("Hello from Pi"))) updated.resolve();
      if (frame.lines.includes("Agent  Review complete")) answered.resolve();
    },
    ac.signal,
    {
      controls(fn) {
        viewAction = fn;
      },
    },
  ).then(
    () => undefined,
    (e) => e,
  );
  const early = watching.then((e) => {
    throw e ?? Error("Feed closed too early");
  });
  await Promise.race([ready.promise, early]);
  assert.equal(frames.at(-1).send, false);
  assert.equal(await viewAction({ op: "submit", text: "denied" }), false);
  assert.equal(await viewAction({ op: "stop" }), false);
  const linkFor = (client) => () =>
    client.root(
      async (ctx) => (await (await ctx.get(MySignIns, {})).linkDevice({ origin }, ctx)).url,
      context,
    );
  const native =
    process.env.BTERM &&
    (await pane(
      t,
      {
        ...target,
        origin,
        token: paired.token,
      },
      linkFor(viewer),
    ));
  const ownerLink = await host.root(
    async (ctx) => (await (await ctx.get(MySignIns, {})).linkDevice({ origin }, ctx)).url,
    context,
  );
  await pair("writer", session, ROOT_CONVERSATION, ownerLink, home);
  const writer = await profile("writer", home);
  const editor =
    process.env.BTERM && (await pane(t, { ...target, origin, token: writer.token }, linkFor(host)));
  let frame, dispatch;
  const writing = follow(
    writer,
    (update) => {
      frame = update;
    },
    ac.signal,
    {
      controls(fn) {
        dispatch = fn;
      },
    },
  ).catch((e) => {
    if (!ac.signal.aborted) throw e;
  });
  async function until(check) {
    for (let i = 0; i < 200; i++) {
      if (frame && check(frame)) return;
      await wait(40);
    }
    assert.fail("Unexpected view " + JSON.stringify(frame));
  }
  await until((f) => f.send && f.here >= 2);
  if (editor) {
    await editor.shows("Agent / follow-up");
    editor.type("\x02");
    await editor.shows("Enter conversation number");
    editor.type(ROOT_CONVERSATION, "--enter");
    await editor.shows("Agent / follow-up");
    editor.type("\t");
    await editor.shows("People");
    editor.handoff("Hello from Pi");
    await editor.shows("Hello from Pi");
    assert.equal(frames.at(-1).lines.at(-1), "No messages yet");
    editor.type("", "--enter");
  } else assert.ok(await dispatch({ op: "submit", text: "Hello from Pi", to: "people" }));
  await Promise.race([updated.promise, early]);
  assert.equal(frames.at(-1).state, "idle");
  if (native) {
    await native.shows("Hello from Pi");
    await native.reopen();
  }
  if (editor) {
    await editor.shows("Hello from Pi");
    editor.type("\t");
    await editor.shows("Agent / follow-up");
    editor.type("Check my draft", "--enter");
  } else assert.ok(await dispatch({ op: "submit", text: "Check my draft", to: "agent" }));
  await Promise.race([answered.promise, early]);
  assert.ok(frames.at(-1).lines.some((line) => line.endsWith("Check my draft")));
  if (native) await native.shows("Review complete");
  const id = await agentAsks(
    server.host,
    session,
    Question,
    {
      input: { question: "Ready to continue?" },
      why: "Test request",
    },
    context,
  );
  await until((f) => f.request === id);
  assert.equal(await dispatch({ op: "grant", request: id }), false);
  assert.ok(await dispatch({ op: "inspect", request: id }));
  assert.ok(frame.question);
  assert.equal(await dispatch({ op: "answer", request: "expired", text: "no" }), false);
  assert.ok(await dispatch({ op: "answer", request: id, text: "yes" }));
  await host.root(async (ctx) => {
    const ref = await ctx.get(Request, { request: id });
    assert.equal((await ref.read({}, ctx)).outcome.kind, "resolved");
  }, context);
  await until((f) => !f.request);
  assert.ok(await dispatch({ op: "conversations" }));
  assert.ok(frame.lines.some((line) => line.includes("Main")));
  assert.ok(await dispatch({ op: "choose", text: ROOT_CONVERSATION }));
  await until((f) => f.mode === "chat" && f.conversation === ROOT_CONVERSATION);
  assert.ok(await dispatch({ op: "history" }));
  assert.ok(frame.lines.includes("Agent  Review complete"));
  assert.ok(await dispatch({ op: "back" }));
  if (editor) {
    editor.type("\x10");
    await editor.shows("Reader");
    editor.type("\x1b");
    await editor.shows("Agent / follow-up");
  }
  assert.ok(await dispatch({ op: "terminals" }));
  assert.ok(frame.lines.some((line) => line.includes("ready · use")));
  assert.ok(await dispatch({ op: "select", text: "new 1", channel: frame.channel }));
  await until((f) => f.lines.some((line) => line.startsWith("1  ")));
  assert.ok(await dispatch({ op: "select", text: "1", channel: frame.channel }));
  await until((f) => f.mode === "shell" && f.send);
  assert.ok(
    await dispatch({ op: "type", text: "printf 'BLOOD_%s\\n' SHELL", channel: frame.channel }),
  );
  await until((f) => f.lines.some((line) => line.includes("BLOOD_SHELL")));
  assert.ok(await viewAction({ op: "terminals" }));
  const list = frames.at(-1);
  assert.equal(await viewAction({ op: "select", text: "new 1", channel: list.channel }), false);
  assert.ok(await viewAction({ op: "select", text: "1", channel: list.channel }));
  await until(() => frames.at(-1).lines.some((line) => line.includes("BLOOD_SHELL")));
  const shell = frames.at(-1);
  assert.equal(shell.send, false);
  assert.equal(await viewAction({ op: "type", channel: shell.channel, text: "denied" }), false);
  assert.ok(await viewAction({ op: "back" }));
  if (editor) {
    editor.type("\x14");
    await editor.shows("Machine 1");
    editor.type("1", "--enter");
    await editor.shows("BLOOD_SHELL");
    editor.type("\x1b");
    await editor.shows("Agent / follow-up");
  }
  assert.ok(await dispatch({ op: "back" }));
  assert.ok(await dispatch({ op: "terminals" }));
  assert.ok(await dispatch({ op: "select", text: "close 1", channel: frame.channel }));
  assert.ok(await dispatch({ op: "back" }));
  const elevation = await agentAsks(
    server.host,
    session,
    { name: "pi.things.elevation" },
    { input: {}, why: "Check an explicit denial" },
    context,
  );
  await until((f) => f.request === elevation);
  assert.equal(await viewAction({ op: "inspect", request: elevation }), false);
  if (editor) {
    await editor.shows("Ctrl-G review");
    editor.type("\x07");
    await editor.shows("grant Admin");
    editor.type("\x0e");
    await editor.shows("Agent / follow-up");
  } else {
    assert.ok(await dispatch({ op: "inspect", request: elevation }));
    assert.ok(await dispatch({ op: "decline", request: elevation }));
  }
  await until((f) => !f.request);
  const file = join(home, "sample.txt");
  await writeFile(file, "attachment content");
  assert.equal(await viewAction({ op: "attach" }), false);
  if (editor) {
    editor.type("\x06");
    await editor.shows("Enter uploads to Pi");
    editor.type(file, "--enter");
    await editor.shows("Attached @sample.txt");
    editor.type("\t");
    await editor.shows("People");
    editor.type("for review", "--enter");
  } else {
    assert.ok(await dispatch({ op: "attach" }));
    assert.ok(await dispatch({ op: "upload", text: file }));
    assert.ok(await dispatch({ op: "submit", text: "for review", to: "people" }));
  }
  await until(() => frames.at(-1).lines.some((line) => line.includes("@sample.txt for review")));
  await store.setRole(
    {
      workspace: session,
      party: { kind: "person", person: reader.person },
      role: "none",
      source: { kind: "manual" },
      by: { kind: "plugin", plugin: "pi.testing" },
    },
    context,
  );
  await watching;
  if (native)
    assert.doesNotMatch(await native.shows("access ended"), /Hello from Pi|Review complete/);
  assert.equal(ac.signal.aborted, false);
  const denied = [];
  await assert.rejects(follow(paired, (frame) => denied.push(frame), ac.signal));
  assert.deepEqual(denied, []);
  ac.abort();
  await writing;
});
