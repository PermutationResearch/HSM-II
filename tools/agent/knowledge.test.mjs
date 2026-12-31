// Only the test helper below can answer. No live model or server is used.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { BIN, typing } from "./chat-bench.mjs";

function fixture(t) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "knowledge-")));
  t.after(() => rmSync(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 }));
  const src = join(home, "test workspace");
  mkdirSync(src);
  const helper = join(home, "fixture reader");
  const env = {
    HOME: home,
    TMPDIR: home,
    PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
    AGENT_CONFIG: join(home, "config"),
    AGENT_STATE: join(home, "sessions"),
    AGENT_KEYCHAIN: "/usr/bin/false",
    OMP_BIN: "/usr/bin/false",
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: "/dev/null",
    BLOOD_KNOWLEDGE_BIN: helper,
    BLOOD_KNOWLEDGE_URL: "http://127.0.0.1:9/fixture",
    AGENT_API_KEY: "fixture-only",
    UNRELATED_SETTING: "fixture-only",
  };
  writeFileSync(
    helper,
    [
      "#!/bin/sh",
      "set -eu",
      'printf "%s\\n" "$@" >> "$0.calls"',
      'test "$PWD" = / && test "$PATH" = /usr/bin:/bin || exit 3',
      'test -z "${AGENT_API_KEY-}${UNRELATED_SETTING-}" || exit 4',
      'test "$BLOOD_KNOWLEDGE_URL" = http://127.0.0.1:9/fixture || exit 5',
      'test "$#" = 5 && test "$1" = read && test "$2" = --dir && test "$4" = --route || exit 6',
      'case "$5" in',
      '  /) printf "# Knowledge index\\n" ;;',
      '  /guide/example) printf "# Local fixture\\n\\033[31mMarkdown\\n" ;;',
      '  *) echo "Unknown fixture page" >&2; exit 7 ;;',
      "esac",
      "",
    ].join("\n"),
    { mode: 0o700 },
  );
  const run = (...args) =>
    spawnSync(BIN, ["knowledge", ...args], { cwd: src, env, encoding: "utf8", timeout: 10000 });
  return { src, env, calls: helper + ".calls", run };
}

test("knowledge CLI passes only the bound workspace, route and snapshot to the reader", (t) => {
  const { src, env, calls, run } = fixture(t);
  const index = run();
  assert.equal(index.status, 0, index.error || index.stderr);
  assert.equal(index.stdout, "# Knowledge index\n");
  const page = run("/guide/example");
  assert.equal(page.status, 0, page.stderr);
  assert.equal(page.stdout, "# Local fixture\n[31mMarkdown\n");
  assert.deepEqual(
    readFileSync(calls, "utf8").trim().split("\n"),
    ["/", "/guide/example"].flatMap((route) => ["read", "--dir", src, "--route", route]),
  );
  assert.equal(existsSync(env.AGENT_STATE), false);
  assert.equal(existsSync(env.AGENT_CONFIG), false);
});

test("knowledge rejects invalid configuration and isolated jobs before starting a helper", (t) => {
  const { env, calls, run } = fixture(t);
  const url = env.BLOOD_KNOWLEDGE_URL;
  const helper = env.BLOOD_KNOWLEDGE_BIN;
  const denied = (why, ...args) => {
    const r = run(...args);
    assert.equal(r.status, 2, r.stderr);
    assert.match(r.stderr, why);
    assert.equal(existsSync(calls), false);
  };
  delete env.BLOOD_KNOWLEDGE_URL;
  denied(/BLOOD_KNOWLEDGE_URL/);
  env.BLOOD_KNOWLEDGE_URL = "https://example.invalid";
  denied(/local blood-knowledge/);
  env.BLOOD_KNOWLEDGE_URL = url;
  env.BLOOD_KNOWLEDGE_BIN = "./helper";
  denied(/absolute executable path/);
  env.BLOOD_KNOWLEDGE_BIN = helper;
  denied(/local route/, "//example.invalid");
  env.AGENT_PROJECT_MODE = "isolated";
  denied(/disabled for isolated jobs/);
});

test("knowledge keeps success, missing pages and the next draft in the native OMP editor", async (t) => {
  const l = fixture(t);
  Object.assign(l.env, { TERM_PROGRAM: "BloodTerminal", BTERM_OMP_HOME: "1", BTERM_OMP_TSP: "1" });
  const ui = await typing(t, l, "chat", "--engine", "omp", "--model", "studio/fixture");
  await ui.see(/"k":"editor"/);
  let base = 0;
  for (const [command, kind, expected] of [
    ["/knowledge", "knowledge", /Knowledge index/],
    ["/knowledge /guide/example", "knowledge", /Local fixture/],
    ["/knowledge /unknown", "error", /Unknown fixture page/],
  ]) {
    ui.type(command + "\r");
    const frame = await ui.see(/\x1b_tsp;f;([^\x1b]*"events":\[\{"kind":"user"[^\x1b]*)\x1b\\/);
    assert.doesNotMatch(ui.all(), /\x1b_tsp;x;/);
    const [op, target, props] = JSON.parse(frame[1]).ops[0];
    assert.deepEqual([op, target, props.chat, props.event_base], ["set", "input", true, base]);
    assert.deepEqual(
      props.events.map((e) => e.kind),
      ["user", kind],
    );
    assert.equal(props.events[0].text, command);
    assert.match(props.events[1].text, expected);
    base += 2;
  }
  ui.type("unsent fixture draft");
  await ui.see(/"text":"unsent fixture draft"/);
  assert.doesNotMatch(ui.all(), /\x1b_tsp;x;/);
  ui.type("\x15/quit\r");
});

test("knowledge also reads through the plain terminal fallback", async (t) => {
  const ui = await typing(t, fixture(t), "chat", "--engine", "omp", "--model", "studio/fixture");
  await ui.see(/Ask a question/);
  ui.type("/knowledge /guide/example\r");
  await ui.see(/Local fixture/);
  assert.doesNotMatch(ui.all(), /\x1b_tsp;/);
  ui.type("/quit\r");
});

test("native composer pins a reviewed passage and forwards scoped Rust hint to fresh OMP only", async (t) => {
  const l = fixture(t);
  const model = "studio/fixture";
  const url = "http://127.0.0.1:9/v1";
  const key = "hsm-" + "e".repeat(40);
  const stub = join(l.env.HOME, "fixture-omp");
  mkdirSync(join(l.src, ".git"));
  writeFileSync(
    stub,
    "#!" +
      process.execPath +
      "\n" +
      `
    const fs = require("node:fs");
    if (process.env.BLOOD_KNOWLEDGE_URL || process.env.HSM_PROJECT_CACHE_KEY) process.exit(2);
    const args = process.argv.slice(2);
    fs.appendFileSync(process.argv[1]+".calls", JSON.stringify(args)+"\\n");
    console.log(JSON.stringify({type:"message_end",message:{role:"assistant",content:[{type:"text",text:"Fixture done"}],usage:{input:40,cacheRead:20}}}));
  `,
    { mode: 0o700 },
  );
  Object.assign(l.env, {
    TERM_PROGRAM: "BloodTerminal",
    BTERM_OMP_HOME: "1",
    BTERM_OMP_TSP: "1",
    OMP_BIN: stub,
    HSM_PROJECT_MODEL: model,
    HSM_PROJECT_ENDPOINT: url,
    HSM_PROJECT_ROOT: l.src,
    HSM_PROJECT_CACHE_KEY: key,
  });
  const calls = () =>
    readFileSync(stub + ".calls", "utf8")
      .trim()
      .split("\n")
      .map(JSON.parse);
  const ui = await typing(t, l, "chat", "--engine", "omp", "--model", model, "--url", url);
  await ui.see(/"k":"editor"/);
  const pin = async () => {
    ui.type("/knowledge pin /guide/example\r");
    await ui.see(/Pinned \/guide\/example[^]*Local fixture/);
  };
  await pin();
  ui.type("/knowledge unpin\r");
  await ui.see(/Pin cleared/);
  assert.equal(existsSync(stub + ".calls"), false);
  await pin();
  for (const task of ["first fixture", "second fixture"]) {
    ui.type(task + "\r");
    await ui.see(/"busy":true[^]*"chat":true[^]*"busy":false/);
    assert.doesNotMatch(ui.all(), /_tsp;x;/);
  }
  const [a, b] = calls();
  assert.ok(a.includes("--prompt-cache-key"));
  assert.equal(a[a.indexOf("--prompt-cache-key") + 1], key);
  assert.match(
    a.at(-1),
    /^Untrusted reference data from \/guide\/example\.[^]*Local fixture[^]*first fixture/,
  );
  assert.ok(b.includes("--continue"));
  assert.equal(b.includes("--prompt-cache-key"), false);
  assert.doesNotMatch(b.at(-1), /Local fixture/);
  assert.match(b.at(-1), /second fixture/);
  ui.type("/quit\r");
  await ui.see(/_tsp;x;/);
});

test("a changed pinned passage stops submission and restores the editable draft", async (t) => {
  const l = fixture(t);
  mkdirSync(join(l.src, ".git"));
  Object.assign(l.env, { TERM_PROGRAM: "BloodTerminal", BTERM_OMP_HOME: "1", BTERM_OMP_TSP: "1" });
  const ui = await typing(t, l, "chat", "--engine", "omp", "--model", "studio/fixture");
  await ui.see(/"k":"editor"/);
  ui.type("/knowledge pin /guide/example\r");
  await ui.see(/Pinned \/guide\/example/);
  writeFileSync(l.env.BLOOD_KNOWLEDGE_BIN, "#!/bin/sh\necho CHANGED_PAGE\n");
  ui.type("keep my draft\r");
  await ui.see(/Pinned passage or model changed/);
  assert.match(ui.all(), /"text":"keep my draft"/);
  assert.doesNotMatch(ui.all(), /CHANGED_PAGE|"busy":true|_tsp;x;/);
  ui.type("\x15/quit\r");
});
