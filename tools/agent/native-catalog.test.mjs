import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { lab, typing } from "./chat-bench.mjs";

const imported = {
  providers: [{ id: "foreign", accounts: 1 }],
  models: [{ id: "foreign/remote" }],
};

async function catalog(t, settings) {
  const l = await lab(t, []);
  l.env = {
    HOME: l.root,
    PATH: process.env.PATH,
    AGENT_CONFIG: l.env.AGENT_CONFIG,
    AGENT_STATE: l.env.AGENT_STATE,
    AGENT_KEYCHAIN: "/usr/bin/false",
    BTERM_OMP_HOME: "1",
    TERM_PROGRAM: "BloodTerminal",
  };
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({
      ompImport: imported,
      ...settings(l.url),
    }),
  );
  return l;
}

function savedModel(l) {
  return JSON.parse(readFileSync(join(l.env.AGENT_STATE, l.state()[0], "chat.json"), "utf8")).model;
}

test("an OMP-only implicit default opens disconnected and lets the picker choose a local model", async (t) => {
  const l = await catalog(t, (url) => ({
    modelRoles: { default: "foreign/remote" },
    providers: { studio: { url, models: ["small"] } },
  }));
  const ui = await typing(t, l, "chat");
  await ui.see(/No provider connected/);
  await ui.see(/Ask a question/);
  ui.type("/model\r");
  await ui.see(/foreign\/remote \| Disabled/);
  ui.type("studio");
  await ui.see(/> studio\/small/);
  ui.type("\r");
  await ui.see(/Ask a question/);
  assert.equal(savedModel(l), "studio/small");
  ui.type("/quit\r");
  assert.equal(l.asked.length, 0);
});

test("local cycling refuses a missing key before saving a replacement model", async (t) => {
  const l = await catalog(t, (url) => ({
    providers: {
      studio: { url, models: ["small"] },
      unlinked: { url: "https://unlinked.invalid/v1", models: ["large"] },
    },
    chat: { cycle: ["studio/small", "unlinked/large"] },
  }));
  const ui = await typing(t, l, "chat", "--model", "studio/small");
  await ui.see(/Ask a question/);
  ui.type("/model next\r");
  await ui.see(/no key for unlinked/);
  assert.equal(savedModel(l), "studio/small");
  ui.type("/quit\r");
  assert.equal(l.asked.length, 0);
});

test("disabled imported rows do not suppress discovery on the active local server", async (t) => {
  const l = await catalog(t, (url) => ({ providers: { studio: { url } } }));
  const ui = await typing(t, l, "chat", "--model", "studio/m");
  await ui.see(/Ask a question/);
  ui.type("/model\r");
  await ui.see(/foreign\/remote \| Disabled/);
  await ui.see(/studio\/m-large \| Available/);
  ui.type("\x1b");
  await ui.see(/Ask a question/);
  ui.type("/quit\r");
  assert.equal(l.asked.length, 0);
});

test("native reasoning choice overrides the alias for this chat and survives resume", async (t) => {
  const id = "foreign/remote";
  const l = await catalog(t, (url) => ({
    ompImport: { ...imported, models: [{ id, thinking: ["low", "high"] }] },
    models: { [id]: { model: "m", url, think: "high" } },
  }));
  const first = await typing(t, l, "chat", "--model", id);
  await first.see(/Ask a question/);
  first.type("/model\r");
  await first.see(/Scope: [^\r\n]*\|high\|/);
  first.type("\x1b[96;2~\r");
  await first.see(/Ask a question/);
  const session = l.state()[0];
  const file = (name) => join(l.env.AGENT_STATE, session, name);
  const effort = () => JSON.parse(readFileSync(file("chat.json"), "utf8")).think;
  assert.equal(effort(), "low");
  first.type("hello\r");
  await first.see(/Ask a question/);
  assert.equal(l.asked[0].body.reasoning_effort, "low");
  first.type("/quit\r");
  for (let i = 0; i < 200 && existsSync(file("open")); i++)
    await new Promise((resolve) => setTimeout(resolve, 25));
  assert.ok(!existsSync(file("open")));
  const resumed = await typing(t, l, "chat", "--resume", session);
  await resumed.see(/Ask a question/);
  resumed.type("/model\r");
  await resumed.see(/Scope: [^\r\n]*\|low\|/);
  // The model supports neither medium nor max.
  resumed.type("\x1b[96;6~\r");
  await resumed.see(/Ask a question/);
  assert.equal(effort(), "low");
  resumed.type("again\r");
  await resumed.see(/Ask a question/);
  assert.equal(l.asked.at(-1).body.reasoning_effort, "low");
  resumed.type("/quit\r");
});
