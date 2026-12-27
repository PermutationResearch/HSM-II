// Signing in is done by the vendors' programs, here by stand-ins.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab, typing } from "./chat-bench.mjs";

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

test("agent login alone tells who is signed in", async (t) => {
  const l = await signers(t);
  const { stdout } = l.run(["login"]);
  assert.match(stdout, /· claude: agent login claude/);
  assert.match(stdout, /✓ codex\n/);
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
  await s.see(/codex has the terminal/);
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
