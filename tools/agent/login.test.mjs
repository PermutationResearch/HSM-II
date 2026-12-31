// Signing in is done by the vendors' programs, here by stand-ins.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab, typing } from "./chat-bench.mjs";
import { rpc } from "./rpc-client.mjs";

async function signers(t) {
  const l = await lab(t, []);
  const bin = join(l.root, "bin");
  mkdirSync(bin);
  for (const name of ["claude", "codex", "omp", "gcloud", "aws"]) {
    writeFileSync(
      join(bin, name),
      `#!/bin/sh
case "$*" in
  "auth status") echo '{ "loggedIn": false }';;
  "login status") echo 'Logged in using ChatGPT';;
  *) echo "${name} $*" >> ${join(l.root, "did")}; [ -t 0 ] && echo "${name} has the terminal"; exit "\${CODE:-0}";;
esac
`,
    );
    chmodSync(join(bin, name), 0o755);
  }
  Object.assign(l.env, {
    PATH: `${bin}:${process.env.PATH}`,
    CLAUDE_BIN: join(bin, "claude"),
    OMP_BIN: join(bin, "omp"),
  });
  l.did = () => readFileSync(join(l.root, "did"), "utf8").trim().split("\n");
  l.run = (args, env = {}) =>
    spawnSync(BIN, args, { cwd: l.src, env: { ...l.env, ...env }, encoding: "utf8" });
  return l;
}

test("agent login and logout hand over to the program of each", async (t) => {
  const l = await signers(t);
  for (const name of ["claude", "anthropic", "codex", "omp", "vertex", "bedrock"])
    assert.equal(l.run(["login", name]).status, 0);
  for (const name of ["claude", "codex", "bedrock"])
    assert.equal(l.run(["logout", name]).status, 0);
  assert.deepEqual(l.did(), [
    "claude auth login",
    "claude auth login",
    "codex login",
    "omp login",
    "gcloud auth login",
    "aws sso login",
    "claude auth logout",
    "codex logout",
    "aws sso logout",
  ]);
  assert.equal(l.run(["login", "codex"], { CODE: "3" }).status, 3, "its failure is ours");
  const none = l.run(["login", "nowhere"]);
  assert.notEqual(none.status, 0);
  assert.match(none.stderr, /no provider nowhere/);
  assert.notEqual(l.run(["logout"]).status, 0);
  assert.match(l.run(["logout", "omp"]).stderr, /from its own chat/);
});

test("piped login lists local choices without launching account probes", async (t) => {
  const l = await signers(t);
  const { stdout, status } = l.run(["login"]);
  assert.equal(status, 0);
  assert.match(stdout, /codex.+installed/);
  assert.equal(existsSync(join(l.root, "did")), false);
  assert.doesNotMatch(stdout, /✓/);
});

test("explicit login --status asks vendor clients who is signed in", async (t) => {
  const l = await signers(t);
  const { stdout } = l.run(["login", "--status"]);
  assert.match(stdout, /· claude: agent login claude/);
  assert.match(stdout, /✓ codex\n/);
  assert.doesNotMatch(stdout, /✓ (bedrock|vertex)/);
});

test("a GUI launch can use the user's local omp without a shell PATH", async (t) => {
  const l = await signers(t);
  const local = join(l.root, ".local", "bin");
  mkdirSync(local, { recursive: true });
  writeFileSync(join(local, "omp"), readFileSync(l.env.OMP_BIN), { mode: 0o755 });
  const r = l.run(["login", "omp:openai-codex"], { HOME: l.root, PATH: l.root, OMP_BIN: "" });
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(l.did(), ["omp login openai-codex"]);
});

test("an explicit omp provider is a single login argument", async (t) => {
  const l = await signers(t);
  assert.equal(l.run(["login", "omp:openai-codex"], { CODE: "9" }).status, 9);
  for (const name of ["omp:", "omp:--help", "omp:a b"]) {
    const r = l.run(["login", name]);
    assert.notEqual(r.status, 0);
    assert.match(r.stderr, /omp:PROVIDER/);
  }
  assert.deepEqual(l.did(), ["omp login openai-codex"]);
});

test("/login gives the terminal to it and comes back", async (t) => {
  const l = await signers(t);
  const s = await typing(t, l, "chat", l.src, "--url", l.url, "--model", "m");
  await s.see(/›/);
  s.type("/login codex\r");
  // The child prints before exiting. Wait for Agent to reclaim the PTY.
  await s.see(/codex has the terminal[\s\S]*›/);
  s.type("hello\r");
  await s.see(/ok/);
  assert.deepEqual(l.did(), ["codex login"]);
});

test("slash login filters and cancels without spawning a vendor, then hands over the selection", async (t) => {
  const l = await signers(t);
  const s = await typing(t, l, "chat", l.src, "--url", l.url, "--model", "m");
  await s.see(/›/);
  s.type("/login\r");
  await s.see(/Sign in to a provider/);
  s.type("\x1b");
  await s.see(/Ask a question/);
  s.type("/login\r");
  await s.see(/Sign in to a provider/);
  s.type("codex\r");
  await s.see(/codex has the terminal/);
  assert.deepEqual(l.did(), ["codex login"]);
  s.type("/quit\r");
});

test("terminal login searches by vendor and does not probe clients before a choice", async (t) => {
  const l = await signers(t);
  const ui = await typing(t, l, "login");
  await ui.see(/OpenAI · Codex CLI · installed/);
  assert.equal(existsSync(join(l.root, "did")), false);
  ui.type("openai\r");
  await ui.see(/codex has the terminal/);
  assert.deepEqual(l.did(), ["codex login"]);
});

test("slash picker shows missing clients and reports command failures in chat", async (t) => {
  const l = await signers(t);
  l.env.CLAUDE_BIN = join(l.root, "absent");
  l.env.CODE = "7";
  const ui = await typing(t, l, "chat", l.src, "--url", l.url, "--model", "m");
  await ui.see(/Ask a question/);
  ui.type("/login\r");
  await ui.see(/Claude Code · not installed/);
  ui.type("anthropic\r");
  await ui.see(/retry \/login claude/);
  assert.equal(existsSync(join(l.root, "did")), false);
  ui.type("/login codex\r");
  await ui.see(/account command failed for codex/);
  assert.deepEqual(l.did(), ["codex login"]);
  ui.type("/quit\r");
});

test("an unsigned default subscription can be connected from chat without sending a prompt", async (t) => {
  const l = await signers(t);
  l.env.AGENT_KEYCHAIN = join(import.meta.dirname, "keychain-bench.pl");
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({
      providers: { plan: { url: l.url, oauth: true } },
      modelRoles: { default: "plan/demo" },
    }),
  );
  const ui = await typing(t, l);
  await ui.see(/No model connected/);
  ui.type("/login\r");
  await ui.see(/plan +OAuth discovery · browser sign-in/);
  ui.type("\x1b");
  await ui.see(/Ask a question/);
  ui.type("hello\r");
  await ui.see(/sign in first with agent login plan/);
  assert.equal(l.asked.length, 0);
  assert.equal(existsSync(join(l.root, "did")), false);
});

test("RPC reports local readiness and refuses unavailable clients or insecure OAuth", async (t) => {
  const l = await signers(t);
  l.env.CLAUDE_BIN = join(l.root, "missing");
  l.env.AGENT_KEYCHAIN = join(import.meta.dirname, "keychain-bench.pl");
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({
      providers: {
        // Keep the unsigned plan separate from the chat's active model endpoint.
        plan: { url: `${l.url}/plan`, oauth: true },
        unsafe: { url: "http://invalid.example/v1", oauth: true },
      },
      disabledProviders: ["vertex"],
    }),
  );
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  const { providers } = await c.data("get_login_providers");
  const ready = new Map(providers.map((p) => [p.id, p.available]));
  assert.equal(ready.get("claude"), false);
  assert.equal(ready.get("codex"), true);
  assert.equal(ready.get("plan"), true);
  assert.equal(ready.get("unsafe"), false);
  assert.equal(ready.has("vertex"), false);
  for (const providerId of ["claude", "unsafe", "vertex"]) {
    assert.equal((await c.call("login", { providerId })).success, false);
  }
  const { accounts } = await c.data("get_logout_accounts", { providerId: "plan" });
  assert.equal(accounts[0].active, false);
  assert.equal(existsSync(join(l.root, "did")), false);
  assert.equal(await c.close(), 0, c.errors());
});
