import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { createServer } from "node:net";
import { once } from "node:events";
import { realpathSync, mkdtempSync, copyFileSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { sealed, readAnswer } from "../../keep/webcall.mjs";

function fixture(t) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "bt-")));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const chat = join(home, "Open Blood.command");
  copyFileSync(new URL("./preview.sh", import.meta.url), chat);
  const bin = join(home, "Blood Chat 59.app/Contents/MacOS");
  mkdirSync(bin, { recursive: true });
  const env = {
    ...process.env,
    HOME: home,
    BLOOD_CHAT_HOME: home,
    HSM_KEEP_DIR: join(home, "keep"),
  };
  const run = (...args) => execFileSync(chat, args, { env, encoding: "utf8" });
  return { home, chat, bin, env, run };
}

test("launch a fresh agent once and restore live keepers or saved layouts", async (t) => {
  const { home, bin, env, run } = fixture(t);
  mkdirSync(join(home, "bin"));
  const echo = '#!/bin/sh\nprintf "%s\\n" "$@"\n';
  writeFileSync(join(home, "bin/open"), echo, { mode: 0o700 });
  writeFileSync(
    join(bin, "keep"),
    '#!/bin/sh\nif [ "$1" = list ]; then echo "$LIVE"; else printf "%s\\n" "$@"; fi\n',
    { mode: 0o700 },
  );
  writeFileSync(join(bin, "bterm"), echo, { mode: 0o700 });
  env.LIVE = "[]";
  delete env.BLOOD_OMP_OPTIMIZE;
  delete env.BLOOD_OMP_TOOL_POLICY;
  const first = run();
  assert.doesNotMatch(first, /^--dark$/m);
  mkdirSync(join(home, ".config/bterm"), { recursive: true });
  const prefs = join(home, ".config/bterm/omp.toml");
  writeFileSync(prefs, 'theme = "Cosmos"\n');
  assert.ok(run().includes("--config\n" + prefs + "\n"));
  assert.ok(first.includes("BLOOD_OMP_OPTIMIZE=1"));
  assert.ok(first.includes("BLOOD_OMP_TOOL_POLICY=auto"));
  env.BLOOD_OMP_OPTIMIZE = "0";
  env.BLOOD_OMP_TOOL_POLICY = "off";
  const original = run();
  assert.ok(original.includes("BLOOD_OMP_OPTIMIZE=0"));
  assert.ok(original.includes("BLOOD_OMP_TOOL_POLICY=off"));
  assert.match(first, /--cmd\n.*bin\/blood-agent/);
  assert.ok(first.includes("HSM_KEEP_DIR=" + env.HSM_KEEP_DIR));
  assert.ok(first.includes("BTERM_CHAT_WINDOW=1"));
  env.LIVE = '[{"name":"a"}]';
  assert.doesNotMatch(run(), /^--cmd$/m);
  env.LIVE = "[]";
  const layout = join(home, "terminal/layout.json");
  writeFileSync(layout, "");
  assert.match(run(), /^--cmd$/m);
  writeFileSync(layout, JSON.stringify({ windows: [{ tabs: [{ name: "saved" }] }] }));
  assert.doesNotMatch(run(), /^--cmd$/m);
  const server = createServer();
  server.listen(join(home, "terminal/control.sock"));
  await once(server, "listening");
  try {
    assert.equal(run().trim(), join(home, "Blood Chat 59.app"));
  } finally {
    server.close();
  }
  assert.equal(run("detach"), "ctl\nquit\n");
  assert.equal(run("new"), "ctl\nnew-tab\n--dir\n" + home + "\n--\n" + home + "/bin/blood-agent\n");
  assert.ok(run("resume").endsWith("/bin/blood-agent\n--resume\nlast\n"));
  assert.equal(run("devices"), "mobile\ndevices\n");
  assert.equal(run("revoke", "123"), "mobile\nrevoke\n123\n");
  assert.equal(run("pair", "127.0.0.1:0"), "serve\n--pair\n--listen\n127.0.0.1:0\n");
});

test(
  "a paired phone sees submitted chat and tool status without drafts",
  { skip: !process.env.KEEP_BIN, timeout: 15000 },
  async (t) => {
    const { bin, env, chat, run } = fixture(t);
    const keeper = join(bin, "keep");
    copyFileSync(process.env.KEEP_BIN, keeper);
    const keep = (...args) => execFileSync(keeper, args, { env, encoding: "utf8" });
    const props = {
      text: "unsent",
      cursor: 6,
      chat: true,
      events: [
        { kind: "user", text: "submitted" },
        { kind: "tool", title: "Edit", state: "running" },
      ],
    };
    const dock = { id: "dock", k: "col", c: [{ id: "input", k: "editor", p: props }] };
    const frame = {
      sf: "omp.editor",
      s: 1,
      ops: [
        ["add", "dock", "omp.editor", null, dock],
        ["focus", "input"],
      ],
    };
    const output =
      '\x1b_tsp;o;{"id":"omp.editor","mode":"inline","listen":false}\x1b\\\x1b_tsp;f;' +
      JSON.stringify(frame) +
      "\x1b\\ready";
    mkdirSync(env.HSM_KEEP_DIR, { mode: 0o700 });
    keep("start", "sample", "--", "/bin/sh", "-c", 'printf "%s" "$1"; cat', "sh", output);
    let server;
    try {
      keep("wait", "sample", "--text", "ready", "--timeout", "3");
      server = spawn(chat, ["pair", "127.0.0.1:0"], { env });
      const [line] = await once(server.stdout, "data");
      const { origin, hash } = new URL(line.toString().trim());
      assert.ok(hash.startsWith("#pair-"));
      async function call(path, key, op, data = "") {
        const body = sealed(key, op, op === "screen" ? "sample" : "", data);
        const response = await fetch(origin + path, { method: "POST", body });
        assert.equal(response.status, 200);
        const reply = readAnswer(key, body, await response.text());
        assert.ok(reply.ok);
        return reply.text;
      }
      const device = await call("/pair", Buffer.from(hash.slice(6), "hex"), "pair");
      const [token, id] = device.split("~");
      const screen = await call("/call/" + id, Buffer.from(token, "hex"), "screen");
      assert.ok(screen.includes("submitted") && screen.includes("running"));
      assert.ok(!screen.includes("unsent") && !screen.includes("\x1b"));
      const mobile = await call("/call/" + id, Buffer.from(token, "hex"), "screen", "blood-chat/1");
      assert.ok(mobile.startsWith("blood-chat/1\n"));
      assert.deepEqual(JSON.parse(mobile.slice("blood-chat/1\n".length)), [
        ["user", "submitted"],
        ["tool", "Edit  running"],
      ]);
      assert.equal(run("devices").trim(), id);
      run("revoke", id);
      assert.equal(run("devices").trim(), "");
    } finally {
      server?.kill();
      keep("end", "sample");
    }
  },
);

if (process.platform === "darwin") {
  test("Finder selects the guarded agent and the same chat profile as Open Blood", (t) => {
    const { home, bin } = fixture(t);
    const entry = join(bin, "BloodChat");
    execFileSync("clang", [
      "-std=c17",
      "-Wall",
      "-Wextra",
      "-Werror",
      join(import.meta.dirname, "chat_main.c"),
      "-o",
      entry,
    ]);
    const agent = join(home, ".local/bin/blood-agent");
    mkdirSync(join(home, ".local/bin"), { recursive: true });
    writeFileSync(agent, "#!/bin/sh\nexit 33\n", { mode: 0o700 });
    writeFileSync(
      join(bin, "bterm"),
      [
        "#!/bin/sh",
        'printf "%s\\n" "$CODE_AGENT_BIN" "$BTERM_CHAT_WINDOW" "$HSM_TERM_DIR" "$HSM_KEEP_DIR"',
        'printf "%s\\n" "$BLOOD_OMP_OPTIMIZE" "$BLOOD_OMP_TOOL_POLICY" "$PI_CONFIG_FILES" "$@"',
      ].join("\n"),
      { mode: 0o700 },
    );
    const launch = (env, args = []) =>
      execFileSync(entry, args, { env: { HOME: home, ...env }, encoding: "utf8" })
        .trimEnd()
        .split("\n");
    const profile = join(home, ".cache/bterm-pr297-omp");
    assert.deepEqual(launch({}), [
      agent,
      "1",
      join(profile, "terminal"),
      join(profile, "keep"),
      "1",
      "auto",
      bin + "/../Resources/blood-omp.yml",
      "--cols",
      "144",
      "--rows",
      "40",
      "--dir",
      home,
    ]);
    const prefs = join(home, ".config/bterm/omp.toml");
    mkdirSync(join(home, ".config/bterm"), { recursive: true });
    writeFileSync(prefs, 'theme = "Cosmos"\n');
    assert.deepEqual(launch({}).slice(7), [
      "--config",
      prefs,
      "--cols",
      "144",
      "--rows",
      "40",
      "--dir",
      home,
    ]);
    const program = ["--cmd", "echo explicit command"];
    assert.deepEqual(
      launch(
        {
          BLOOD_CHAT_HOME: home,
          BLOOD_OMP_OPTIMIZE: "0",
          BLOOD_OMP_TOOL_POLICY: "off",
          PI_CONFIG_FILES: "/tmp/prior-config",
        },
        program,
      ),
      [
        agent,
        "1",
        join(home, "terminal"),
        join(home, "keep"),
        "0",
        "off",
        "/tmp/prior-config:" + bin + "/../Resources/blood-omp.yml",
        ...program,
      ],
    );
  });
}
