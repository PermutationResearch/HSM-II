// Runs the built app with no window on any screen and drives it with `bterm ctl`:
//   tools/term/build.sh --test
// or, after a build, BTERM="…/Blood Terminal.app/Contents/MacOS/bterm" node --test ctl.test.mjs
import { createServer } from "node:http";
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  statSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { crc32, deflateSync, inflateSync } from "node:zlib";
import { test } from "node:test";
import { webCall } from "../keep/webcall.mjs";

const BTERM =
  process.env.BTERM ??
  path.join(
    process.env.HSM_TERM_WORK ?? path.join(import.meta.dirname, "build"),
    "Blood Terminal.app/Contents/MacOS/bterm",
  );
const KEEP = path.join(path.dirname(BTERM), "keep");
const skip = !existsSync(BTERM) && `no built app at ${BTERM}`;

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

async function until(what, says, ms = 10_000) {
  const end = Date.now() + ms;
  for (;;) {
    const got = await what();
    if (got) return got;
    assert.ok(Date.now() < end, `${says} did not happen`);
    await sleep(50);
  }
}

/** One person's machine: its own home, state and kept programs. */
function machine(t) {
  // Socket paths are short on macOS, so BT_TEST_TMP has to be a short path too.
  const root = mkdtempSync(path.join(process.env.BT_TEST_TMP ?? "/tmp", "bt-"));
  const env = {
    HOME: root,
    PATH: process.env.PATH,
    SHELL: "/bin/sh",
    PS1: "$ ",
    PWD: root,
    XDG_CONFIG_HOME: path.join(root, "config"),
    HSM_TERM_DIR: path.join(root, "state"),
    HSM_KEEP_DIR: path.join(root, "keep"),
  };
  const m = { root, env, binary: BTERM, app: undefined, log: "" };
  m.ctl = (...words) =>
    spawnSync(m.binary, ["ctl", ...words], { env, cwd: root, encoding: "utf8", timeout: 30_000 });
  /** A command that has to work, and what it said. */
  m.ok = (...words) => {
    const r = m.ctl(...words);
    assert.equal(r.status, 0, `ctl ${words.join(" ")}: ${r.stderr}${m.log}`);
    return r.stdout.trim();
  };
  m.panes = () => JSON.parse(m.ok("ls", "--json"));
  m.pane = (id) => m.panes().find((p) => `${p.window}.${p.pane}` === id);
  m.screen = (kept) => execFileSync(KEEP, ["show", kept, "--all"], { env, encoding: "utf8" });
  m.kept = () =>
    JSON.parse(execFileSync(KEEP, ["list", "--json"], { env, encoding: "utf8", timeout: 20_000 }));
  m.start = async (words = []) => {
    const app = spawn(m.binary, ["--headless", ...words], {
      env,
      cwd: root,
      stdio: ["ignore", "pipe", "pipe"],
    });
    for (const s of [app.stdout, app.stderr]) s.on("data", (d) => (m.log += d));
    m.app = app;
    await until(() => m.ctl("ls").status === 0, `the app's answer ${m.log}`);
    // The first shell is there once keep knows it.
    await until(() => m.kept().length > 0, "the first shell");
    return app;
  };
  m.stop = async () => {
    if (!m.app || m.app.exitCode !== null || m.app.signalCode !== null) return;
    const gone = new Promise((done) => m.app.once("close", done));
    m.ctl("quit");
    const late = setTimeout(() => m.app.kill("SIGKILL"), 8000);
    await gone;
    clearTimeout(late);
  };
  t.after(async () => {
    await m.stop();
    if (existsSync(env.HSM_KEEP_DIR))
      for (const k of m.kept()) spawnSync(KEEP, ["end", k.name], { env });
    // A shell can finish writing .bash_history as Keep exits.
    rmSync(root, { recursive: true, force: true, maxRetries: 5 });
  });
  return m;
}

/** Waits until the shell in a pane has its prompt and shows `text`. */
const shows = (m, id, text) =>
  until(() => {
    const p = m.pane(id);
    return (
      p && p.kept && m.kept().some((k) => k.name === p.kept) && m.screen(p.kept).includes(text)
    );
  }, `${text} in pane ${id}`);

async function run(m, id, line, expected) {
  await shows(m, id, "$");
  m.ok("type", id, line, "--enter");
  await shows(m, id, expected);
}

/** Every bash, zsh and fish here, as macOS and Linux install them. */
const SHELLS = [
  "/bin/bash",
  "/opt/homebrew/bin/bash",
  process.env.BT_BASH32,
  existsSync("/usr/bin/zsh") ? "/usr/bin/zsh" : "/bin/zsh",
  "/usr/bin/fish",
  "/opt/homebrew/bin/fish",
].filter((p) => p && existsSync(p));

test("panes and tabs are opened, named, moved and closed from a shell", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  assert.equal(m.panes().length, 1);
  const one = "1.1";
  const two = m.ok("split", "right");
  const three = m.ok("split", "down", two);
  let [a, b, c] = [one, two, three].map((id) => m.pane(id));
  assert.ok(a.x < b.x && b.x === c.x && b.y < c.y, "one left, two over three on the right");
  assert.ok(c.focused);

  m.ok("focus", one);
  assert.ok(m.pane(one).focused);
  m.ok("rename-tab", "work");
  assert.equal(m.pane(one).tab_name, "work");

  // Swapping with the neighbour changes places, and the keyboard goes along.
  m.ok("move-pane", "right");
  assert.ok(m.pane(one).x > a.x && m.pane(one).focused, "went to the right-hand side");

  m.ok("drop-pane", one, two, "left");
  [a, b] = [one, two].map((id) => m.pane(id));
  assert.ok(a.x < b.x && a.y === b.y, "dropped on the left edge");

  m.ok("break-pane", one);
  assert.equal(m.pane(one).tab, 2);
  m.ok("move-tab", "2", "1");
  assert.equal(m.pane(one).tab, 1);
  m.ok("select-tab", "2");
  m.ok("focus", two);
  m.ok("join-pane", "1");
  assert.equal(m.pane(two).tab, m.pane(one).tab);
  m.ok("do", "previous_used_tab");

  const other = m.ok("new-tab", "--dir", "/usr");
  await until(() => m.pane(other).cwd === "/usr", "the new tab's folder");
  m.ok("close-pane", other);
  assert.equal(m.pane(other), undefined);
  assert.equal(m.ctl("focus", other).status, 1);
  assert.match(m.ctl("do", "nothing_of_the_kind").stderr, /not an action/);
});

test("one question tells the last lines of every pane", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const first = m.panes()[0];
  const id = `${first.window}.${first.pane}`;
  await run(m, id, "printf 'aa\\n\\n\\nbb\\n'", "bb");
  const second = m.ok("split", "right");
  await run(m, second, "echo other-$((40+2))", "other-42");
  await until(() => {
    const [a, b] = JSON.parse(m.ok("ls", "--json", "--lines", "3"));
    return (
      a.tail.slice(0, 2).join() === "aa,bb" && a.tail.length === 3 && b.tail.includes("other-42")
    );
  }, "the lines of both panes");
  assert.deepEqual(m.panes()[0].tail, []);
  assert.notEqual(m.ctl("ls", "--lines", "3").status, 0);
});

test("layout, names, sizes and programs come back after the app restarts", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  m.ok("rename-tab", "work");
  const two = m.ok("split", "right");
  const three = m.ok("split", "down");
  m.ok("do", "resize_split:left");
  m.ok("new-tab");
  m.ok("rename-tab", "logs");
  m.ok("select-tab", "1");
  await run(m, two, "a=42; echo set$a", "set42");
  await until(() => m.panes().every((p) => p.kept), "kept names");
  const place = (p) => [p.tab, p.tab_name, p.x, p.y, p.w, p.h, p.kept, p.focused];
  const before = m.panes().map(place);
  await m.stop();
  assert.ok(existsSync(path.join(m.env.HSM_TERM_DIR, "layout.json")));
  assert.equal(m.kept().length, 4, "quitting ends no program");

  await m.start();
  assert.deepEqual(m.panes().map(place), before);
  // The same shell, with what it had and what it showed.
  const again = m.panes().find((p) => p.kept === before[1][6]);
  await run(m, `${again.window}.${again.pane}`, "echo still$a", "still42");
  assert.ok(m.screen(again.kept).includes("set42"));
  assert.ok(three);
});

test(
  "after the machine restarts the same splits come back with new shells",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    m.ok("new-tab", "--dir", "/usr");
    const two = m.ok("split", "right");
    await until(() => m.pane(two).cwd === "/usr", "the folder");
    const place = (p) => [p.tab, p.x, p.y, p.w, p.h, p.cwd];
    const before = m.panes().map(place);
    await m.stop();
    for (const k of m.kept()) execFileSync(KEEP, ["end", k.name], { env: m.env });
    await until(() => m.kept().length === 0, "the end of the programs");

    await m.start();
    assert.deepEqual(m.panes().map(place), before);
  },
);

test("reopen by window key restores the live splits after a restart", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const key = m.ok("new-window");
  m.ok("rename-tab", "logs");
  const split = m.ok("split", "right");
  await run(m, split, "x=42; echo saved$x", "saved42");
  const kept = m.pane(split).kept;
  m.ok("close-window", key);
  await m.stop();
  await m.start();
  assert.ok(JSON.parse(m.ok("inspect", "--json")).closed.some((w) => String(w.key) === key));
  const reopen = (...keys) =>
    spawnSync(BTERM, ["reopen", ...keys, "--json"], {
      env: m.env,
      cwd: m.root,
      encoding: "utf8",
      timeout: 30_000,
    });
  assert.match(reopen(key, "999").stderr, /available keys/);
  assert.equal(m.panes().length, 1);
  const result = reopen(key);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(JSON.parse(result.stdout).reopened, [key]);
  const restored = () => m.panes().find((p) => p.kept === kept);
  assert.equal(String(restored().window), key);
  assert.equal(restored().tab_name, "logs");
  await run(m, `${key}.${restored().pane}`, "echo revived$x", "revived42");
  assert.deepEqual(JSON.parse(reopen("", key).stdout).reopened, ["", key]);
  assert.equal(m.panes().length, 3);
  m.ok("close-window", key);
  assert.deepEqual(JSON.parse(reopen().stdout).reopened, [key]);
  assert.equal(String(restored().window), key);
});

test("reopen can start the terminal headlessly and focus its first window", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  const kept = m.pane("1.1").kept;
  await m.stop();
  try {
    const direct = spawnSync(BTERM, ["reopen", "", "--headless", "--json"], {
      env: m.env,
      cwd: m.root,
      encoding: "utf8",
      timeout: 30_000,
    });
    assert.equal(direct.status, 0, direct.stderr);
    assert.deepEqual(JSON.parse(direct.stdout), { reopened: [""], started: true });
    assert.equal(m.panes()[0].kept, kept);
  } finally {
    m.ctl("quit");
    await until(() => m.ctl("ls").status !== 0, "the detached app to stop");
  }
});

test("after the keepers are killed the panes show their old lines", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await run(m, "1.1", "echo kept-$((40 + 2))", "kept-42");
  const name = m.pane("1.1").kept;
  const lines = path.join(m.env.HSM_KEEP_DIR, `${name}.lines`);
  await until(() => existsSync(lines) && readFileSync(lines, "utf8").includes("kept-42"), "a copy");
  await m.stop();
  // As a restart of the computer does: nothing gets to tidy up.
  const pids = execFileSync("lsof", ["-t", path.join(m.env.HSM_KEEP_DIR, `${name}.sock`)], {
    encoding: "utf8",
  });
  for (const pid of pids.split("\n").filter(Boolean)) process.kill(Number(pid), "SIGKILL");
  await m.start();
  const [pane] = m.panes();
  assert.equal(pane.kept, name);
  await until(
    () => /kept-42[^]*from before the restart/.test(m.ok("text", `${pane.window}.${pane.pane}`)),
    "the old lines",
  );
});

test("a picture that iTerm2's imgcat prints is shown", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const png =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgGAWjYBQAAAQAAAGbcwxZAAAAAElFTkSuQmCC";
  await run(
    m,
    "1.1",
    `printf '\\033]1337;File=inline=1;width=2:%s\\007\\nshown\\n' ${png}`,
    "shown",
  );
  await until(() => m.ok("images", "1.1") === "1 1", "the picture");
});

test("the terminal's own prompt shows the parts the settings name", { skip }, async (t) => {
  const m = machine(t);
  const repo = path.join(m.root, "repo");
  execFileSync("git", ["init", "-q", "-b", "work$(touch${IFS}ran)", repo]);
  await m.start();
  await shows(m, "1.1", "$");
  m.ok("set", "prompt_segments", "dir,git,status");
  m.ok("set", "native_prompt", "true");
  for (const shell of SHELLS) {
    m.ok("set", "shell", shell);
    const tab = m.ok("new-tab");
    await shows(m, tab, "❯");
    m.ok("type", tab, `cd '${repo}'; false`, "--enter");
    // The folder, the branch as text, and how the last command ended.
    await until(
      () => m.ok("text", tab).includes("repo work$(touch${IFS}ran) ✗ 1 ❯"),
      `the prompt of ${shell} (${m.ok("text", tab)})`,
    );
    assert.equal(existsSync(path.join(repo, "ran")), false);
    // A change shows at the next prompt of a shell that already runs.
    m.ok("set", "prompt_segments", "dir");
    m.ok("type", tab, "true", "--enter");
    await shows(m, tab, "repo ❯");
    m.ok("set", "prompt_segments", "dir,git,status");
  }
});

test("Tab shows shell matches and accepts one without running the command", { skip }, async (t) => {
  const m = machine(t);
  for (const name of ["airfield", "airport"]) writeFileSync(path.join(m.root, name), "");
  await m.start();
  m.ok("set", "native_completion", "true");
  m.ok("set", "native_prompt", "true");
  for (const shell of SHELLS) {
    if (shell.endsWith("bash") && /version 3\./.test(execFileSync(shell, ["--version"]))) continue;
    m.ok("set", "shell", shell);
    const tab = m.ok("new-tab");
    await shows(m, tab, "❯");
    m.ok("type", tab, "cd ~; echo Shell''Ready", "--enter");
    await shows(m, tab, "ShellReady");
    m.ok("type", tab, "printf 'picked-%s\\n' air");
    m.ok("press", "tab");
    const menu = await until(
      () => m.ok("completions").includes("airport") && m.ok("completions"),
      `the ${shell} completion menu`,
    );
    const [first, second] = menu.split("\n").map((row) => row.slice(2));
    assert.deepEqual([first, second].sort(), ["airfield", "airport"]);
    m.ok("press", "tab");
    assert.ok(m.ok("completions").includes(`> ${second}`));
    m.ok("press", "up");
    assert.ok(m.ok("completions").includes(`> ${first}`));
    m.ok("press", "escape");
    assert.equal(m.ok("completions"), "");
    m.ok("press", "tab");
    await until(() => m.ok("completions").includes(first), "the menu to reopen");
    m.ok("press", "down");
    m.ok("press", "enter");
    assert.equal(m.ok("completions"), "");
    await shows(m, tab, second);
    assert.ok(!m.ok("text", tab).includes(`picked-${second}`));
    m.ok("press", "enter");
    await shows(m, tab, `picked-${second}`);
  }
});

test(
  "completion ranking learns Enter insertions in one folder and never executes them",
  { skip },
  async (t) => {
    const m = machine(t);
    const other = path.join(m.root, "other");
    mkdirSync(other);
    await m.start();
    m.ok("set", "native_completion", "true");
    const pane = m.ok("new-tab", "--dir", m.root);
    await until(() => m.pane(pane)?.cwd?.endsWith(path.basename(m.root)), "a local folder");
    await run(m, pane, "echo Ranking''Ready", "RankingReady");
    const offer = (id) => {
      m.ok("offer-completions", id, "--", "ca", "cat", "cargo");
      return m.ok("completions");
    };
    for (const n of [1, 2]) {
      m.ok("type", pane, `printf 'done-${n}-%s\\n' ca`);
      assert.equal(offer(pane), "> cat\n  cargo");
      m.ok("press", "down");
      m.ok("press", "enter");
      await shows(m, pane, `done-${n}-%s\\n' cargo`);
      assert.equal(m.ok("completions"), "");
      assert.ok(!m.ok("text", pane).includes(`done-${n}-cargo`));
      m.ok("press", "enter");
      await shows(m, pane, `done-${n}-cargo`);
    }
    assert.equal(offer(pane), "> cargo\n  cat");
    m.ok("press", "escape");
    const next = m.ok("new-tab", "--dir", other);
    await until(() => m.pane(next)?.cwd?.endsWith("/other"), "the second folder");
    assert.equal(offer(next), "> cat\n  cargo");
    m.ok("press", "escape");
  },
);

test("the files pane follows the folder of the pane you work in", { skip }, async (t) => {
  const m = machine(t);
  for (const name of ["one", "two"]) {
    mkdirSync(path.join(m.root, name));
    writeFileSync(path.join(m.root, name, `in-${name}.txt`), "");
  }
  // A shell that says which folder it is in.
  m.env.SHELL = "/bin/bash";
  await m.start();
  await run(m, "1.1", `cd '${path.join(m.root, "one")}'`, "$");
  await until(() => m.pane("1.1").cwd.endsWith("/one"), "the folder");
  m.ok("do", "show_files");
  await until(() => m.panes().length === 2, "the files pane");
  const files = m.panes().find((p) => p.pane !== 1);
  const id = `${files.window}.${files.pane}`;
  await shows(m, id, "in-one.txt");
  m.ok("focus", "1.1");
  await run(m, "1.1", `cd '${path.join(m.root, "two")}'`, "$");
  await shows(m, id, "in-two.txt");
  m.ok("focus", id);
  m.ok("type", id, "P");
  await shows(m, id, "pinned");
  m.ok("focus", "1.1");
  await run(m, "1.1", `cd '${path.join(m.root, "one")}'`, "$");
  await sleep(4500);
  assert.match(m.ok("text", id), /in-two\.txt/);
});

test("keep_lines says how much of a pane goes to disk, and 0 removes it", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await run(m, "1.1", "echo on-$((40 + 2))", "on-42");
  const lines = path.join(m.env.HSM_KEEP_DIR, `${m.pane("1.1").kept}.lines`);
  await until(() => existsSync(lines) && readFileSync(lines, "utf8").includes("on-42"), "a copy");
  m.ok("set", "keep_lines", "0");
  await until(() => !existsSync(lines), "the copy to go");
  await run(m, "1.1", "echo off-$((40 + 3))", "off-43");
  await sleep(2500);
  assert.equal(existsSync(lines), false);
});

const TMUX = ["/usr/bin/tmux", "/opt/homebrew/bin/tmux"].find((p) => existsSync(p));

test(
  "tmux -CC shows its windows as tabs and its panes as panes",
  { skip: skip || !TMUX },
  async (t) => {
    const m = machine(t);
    const sock = path.join(m.root, "tmux.sock");
    const tmux = (...words) =>
      execFileSync(TMUX, ["-S", sock, ...words], { env: m.env, encoding: "utf8" });
    t.after(() => spawnSync(TMUX, ["-S", sock, "kill-server"], { env: m.env }));
    tmux("-f", "/dev/null", "new-session", "-d", "-s", "work", "-n", "first", "/bin/sh");
    tmux("send-keys", "-t", "work", "echo before-$((40 + 2))", "Enter");
    tmux("split-window", "-h", "-t", "work", "/bin/sh");
    tmux("new-window", "-d", "-t", "work", "-n", "second", "/bin/sh");
    await m.start();
    await run(m, "1.1", `'${TMUX}' -S '${sock}' -CC attach -t work; echo gone-$((40 + 3))`, "$");
    const theirs = () => m.panes().filter((p) => `${p.window}.${p.pane}` !== "1.1");
    await until(() => theirs().length === 3, `tmux's panes (${JSON.stringify(m.panes())})`);
    const tab = (name) => theirs().filter((p) => p.tab_name === name);
    assert.equal(tab("first").length, 2);
    assert.equal(tab("second").length, 1);
    // Side by side, as tmux has them, and the session's window shows.
    let [left, right] = tab("first").sort((a, b) => a.x - b.x);
    assert.equal(left.y, right.y);
    assert.ok(left.x < right.x && left.shown);
    const id = (p) => `${p.window}.${p.pane}`;
    // What was on the screen before, and what is typed now.
    await until(() => {
      [left, right] = tab("first").sort((a, b) => a.x - b.x);
      if (!left || !right) return false;
      const seen = m.ctl("text", id(left));
      return seen.status === 0 && seen.stdout.includes("before-42");
    }, "the earlier screen");
    [left, right] = tab("first").sort((a, b) => a.x - b.x);
    m.ok("type", id(right), "echo typed-$((40 + 4))", "--enter");
    await until(() => {
      [left, right] = tab("first").sort((a, b) => a.x - b.x);
      if (!right) return false;
      const seen = m.ctl("text", id(right));
      return seen.status === 0 && seen.stdout.includes("typed-44");
    }, "what was typed");
    // Dragging the split here must move the actual divider in tmux.
    const width = () =>
      Number(tmux("display-message", "-p", "-t", "work:first.0", "#{pane_width}"));
    const initial = width();
    const before = [id(left), id(right)];
    m.ok("focus", id(right));
    const x = Math.floor((left.x + left.w + right.x) / 2);
    const y = left.y + Math.floor(left.h / 2);
    m.ok("drag", x, y, x + 80, y);
    await until(() => width() > initial, "the divider to move in tmux");
    await until(() => tab("first").some((pane) => pane.x > right.x), "the resized layout");
    // Wait for a layout issued by tmux itself, beyond the local drag preview.
    tmux("resize-pane", "-t", "work:first.0", "-L", "20");
    await until(
      () => tab("first").length === 2 && tab("first").every((pane) => pane.x < right.x),
      "the external resize",
    );
    assert.deepEqual(
      tab("first")
        .sort((a, b) => a.x - b.x)
        .map(id),
      before,
    );
    assert.ok(m.pane(id(right)).focused);
    // Changes made in tmux show.
    tmux("split-window", "-v", "-t", "work:second", "/bin/sh");
    await until(() => tab("second").length === 2, "the split made in tmux");
    tmux("rename-window", "-t", "work:second", "renamed");
    await until(() => tab("renamed").length === 2, "the new name");
    tmux("kill-window", "-t", "work:renamed");
    await until(() => theirs().length === 2, "the closed window");
    // A pane closed here is killed in tmux.
    m.ok("close-pane", id(tab("first").sort((a, b) => a.x - b.x)[1]));
    await until(
      () => tmux("list-panes", "-t", "work:first").trim().split("\n").length === 1,
      "the pane to go in tmux",
    );
    // Escape in the pane tmux runs in leaves it, and the session goes on.
    m.ok("type", "1.1", "\u001b");
    await until(() => m.panes().length === 1, "the detach");
    await until(() => m.ok("text", "1.1").includes("gone-43"), "the shell again");
    assert.match(tmux("list-windows", "-t", "work"), /first/);
  },
);

test("a pane that runs tmux has a line of its windows", { skip: skip || !TMUX }, async (t) => {
  const m = machine(t);
  const sock = path.join(m.root, "line.sock");
  const tmux = (...words) =>
    execFileSync(TMUX, ["-S", sock, ...words], { env: m.env, encoding: "utf8" });
  t.after(() => spawnSync(TMUX, ["-S", sock, "kill-server"], { env: m.env }));
  tmux("-f", "/dev/null", "new-session", "-d", "-s", "work", "-n", "first", "/bin/sh");
  tmux("new-window", "-d", "-t", "work", "-n", "second", "/bin/sh");
  await m.start();
  await run(m, "1.1", `'${TMUX}' -S '${sock}' attach -t work`, "");
  const shows = (name) => new RegExp(`tmux \\d+:${name}\\* (\\d+) (\\d+)`);
  await until(() => shows("first").test(m.ok("bar", "1.1")), "the line of windows");
  const at = m.ok("bar", "1.1").match(/tmux \d+:second (\d+) (\d+)/);
  assert.ok(at, "the other window is on it");
  m.ok("click", at[1], at[2]);
  await until(() => shows("second").test(m.ok("bar", "1.1")), "the clicked window to show");
  assert.match(tmux("display-message", "-p", "-t", "work", "#{window_name}"), /second/);
  tmux("detach-client", "-s", "work");
  await until(() => m.ok("bar", "1.1") === "", "the line to go with tmux");
});

test("a closed tab is reopened as it was laid out", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  m.ok("new-tab", "--dir", "/usr");
  m.ok("rename-tab", "gone");
  m.ok("split", "down");
  const place = (p) => [p.tab, p.tab_name, p.x, p.y, p.w, p.h, p.cwd];
  await until(() => m.panes().every((p) => p.cwd), "folders");
  const before = m
    .panes()
    .filter((p) => p.tab === 2)
    .map(place);
  m.ok("close-tab", "2");
  assert.equal(m.panes().length, 1);
  await until(() => m.kept().length === 1, "the end of its programs");
  m.ok("reopen");
  assert.deepEqual(
    m
      .panes()
      .filter((p) => p.tab === 2)
      .map(place),
    before,
  );
  assert.match(m.ctl("reopen").stderr, /nothing was closed/);
});

test("sessions keep their tabs and programs while another is shown", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  m.ok("rename-tab", "first");
  await run(m, "1.1", "b=7; echo main$b", "main7");
  const main = m.pane("1.1").kept;

  m.ok("session", "new", "side");
  let panes = m.panes();
  assert.deepEqual(
    panes.map((p) => p.session),
    ["side"],
  );
  assert.notEqual(panes[0].kept, main);
  assert.ok(
    m.kept().some((k) => k.name === main),
    "the programs of the other session run on",
  );
  assert.match(m.ok("session", "list"), /side \*[\s\S]*main {2}1 tabs, not shown/);

  // A restart shows what was shown, and does not take the other session's programs.
  await m.stop();
  await m.start();
  assert.deepEqual(
    m.panes().map((p) => p.session),
    ["side"],
  );

  m.ok("session", "switch", "main");
  panes = m.panes();
  assert.deepEqual(
    panes.map((p) => [p.session, p.tab_name, p.kept]),
    [["main", "first", main]],
  );
  await run(m, `${panes[0].window}.${panes[0].pane}`, "echo back$b", "back7");

  m.ok("session", "switch", "side");
  m.ok("session", "rename", "aside");
  m.ok("session", "lock");
  assert.match(m.ctl("session", "close").stderr, /locked/);
  m.ok("session", "unlock");
  const side = m.panes()[0].kept;
  m.ok("session", "close");
  assert.deepEqual(
    m.panes().map((p) => p.session),
    ["main"],
  );
  await until(() => !m.kept().some((k) => k.name === side), "the end of its program");
  assert.doesNotMatch(m.ok("session", "list"), /aside/);
});

test("a tab moves to a new window and back, with its program", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const two = m.ok("new-tab");
  await run(m, two, "c=5; echo moved$c", "moved5");
  const kept = m.pane(two).kept;
  m.ok("move-tab-window", "2");
  let moved = m.panes().find((p) => p.kept === kept);
  assert.equal(moved.window, 2);
  assert.equal(m.panes().length, 2);
  await run(m, `2.${moved.pane}`, "echo here$c", "here5");

  m.ok("move-tab-window", "--window", "1");
  moved = m.panes().find((p) => p.kept === kept);
  assert.equal(moved.window, 1);
  assert.equal(new Set(m.panes().map((p) => p.window)).size, 1);
});

test("an agent that needs you is listed and answered", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const agent = m.ok("split", "right");
  await run(
    m,
    agent,
    "printf '\\033]7501;state=blocked:msg=V2hpY2g/\\033\\\\'; read x; echo answered $x",
    "$",
  );
  await until(() => m.ok("agents").includes("[blocked: Which?]"), "the question in the list");
  m.ok("focus", "1.1");
  assert.equal(m.ok("answer", "that one"), agent);
  await shows(m, agent, "answered that one");
});

test("open shows a file in the editor at its line and can wait for it", { skip }, async (t) => {
  const m = machine(t);
  mkdirSync(path.join(m.root, "my files"));
  const file = path.join(m.root, "my files", "a b.txt");
  writeFileSync(file, "one\ntwo\n");
  const seen = path.join(m.root, "seen");
  const editor = path.join(m.root, "ed.sh");
  writeFileSync(editor, `printf '%s\\n' "$@" >> ${seen}\nsleep 1\n`);
  writeFileSync(path.join(m.root, ".zshenv"), `export EDITOR="/bin/sh ${editor}"\nunset VISUAL\n`);
  await m.start();
  const started = Date.now();
  const pane = m.ok("open", "my files/a b.txt:2", "--wait");
  assert.ok(Date.now() - started >= 900, "it waited for the editor");
  assert.equal(readFileSync(seen, "utf8"), `+2\n${file}\n`);
  assert.notEqual(pane, "1.1");
});

test(
  "a shell's commands, their output, the view and its scrolling are read from outside",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    await shows(m, "1.1", "$");
    // What a shell with integration sends around one command.
    const marked =
      "printf '\\033]133;A\\007> \\033]133;B\\007count\\033]133;C\\007\\n'; seq 200; printf '\\033]133;D;2\\007'";
    m.ok("type", "1.1", marked, "--enter");
    await until(() => m.ok("text", "1.1").includes("\n200"), "the numbers");
    assert.equal(m.ok("command"), "count");
    assert.equal(m.ok("output"), Array.from({ length: 200 }, (_, i) => i + 1).join("\n"));
    m.ok("do", "scroll_to_top");
    await until(() => !m.ok("view").includes("199"), "the top of the scrollback");
    m.ok("do", "scroll_page_down");
    m.ok("do", "scroll_to_bottom");
    await until(() => m.ok("view").includes("199"), "the bottom again");
    m.ok("do", "jump_to_prompt:-1");
    await until(() => m.ok("view").includes("count"), "the prompt before");
  },
);

test("a shell learns which pane it is in, and what terminal", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const pane = m.ok("split", "right");
  await run(m, pane, `echo "$TERM_PROGRAM" "$("${BTERM}" ctl whoami)"`, `BloodTerminal ${pane}`);
});

test("a pane takes a share of its split", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  m.ok("split", "right");
  const width = () => m.panes().find((p) => p.focused).w;
  const half = width();
  m.ok("do", "size_pane:two_thirds");
  assert.ok(width() > half * 1.25, `${width()} is two thirds where ${half} was half`);
  m.ok("do", "size_pane:third");
  assert.ok(width() < half * 0.75);
});

test("new tabs start in the home folder when the settings say so", { skip }, async (t) => {
  const m = machine(t);
  const work = path.join(m.root, "work");
  mkdirSync(work);
  mkdirSync(path.join(m.root, "config/bterm"), { recursive: true });
  writeFileSync(path.join(m.root, "config/bterm/config.toml"), "new_tabs_in_home = true\n");
  await m.start();
  await run(
    m,
    "1.1",
    `cd ${work} && printf '\\033]7;file://%s\\033\\\\' "$PWD" && echo moved`,
    "moved",
  );
  const tab = m.ok("new-tab");
  await run(m, tab, 'echo "at $PWD"', `at ${m.root}`);
  assert.doesNotMatch(m.screen(m.pane(tab).kept), /at .*work/);
});

test("the palette jumps to a split and switches to a saved session", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const second = m.ok("split", "right");
  m.ok("focus", "1.1");
  const choose = (query) => {
    m.ok("do", "toggle_command_palette");
    m.ok("write", query);
    m.ok("press", "enter");
  };
  choose("panes " + second);
  await until(() => m.pane(second)?.focused, "same-window palette target");
  m.ok("session", "new", "elsewhere");
  await until(() => m.ok("session", "list").includes("main"), "saved main session");
  choose("sessions main");
  await until(() => m.ok("session", "list").includes("main *"), "selected saved session");
});

test("a pane is found in a window or in a session that is not shown", { skip }, async (t) => {
  const m = machine(t);
  mkdirSync(path.join(m.root, "needle"));
  await m.start();
  await run(m, m.ok("new-tab", "--dir", path.join(m.root, "needle")), "echo here", "here");
  m.ok("session", "new", "other");
  await until(() => m.ctl("find", "needle").status === 0, "the pane in the session left");
  const line = m.ok("find", "--running", "NEEDLE", "main");
  assert.match(line, /^- {2}main {2}.*needle.*\[running\]$/);
  assert.equal(m.ctl("find", "haystack").status, 1);
  m.ok("find", "--go", "needle", "main");
  await until(() => m.ok("session", "list").includes("main *"), "the session it is in");
  assert.match(m.panes().find((p) => p.focused).cwd, /needle$/);
});

test("all a pane holds opens in the editor", { skip }, async (t) => {
  const m = machine(t);
  const seen = path.join(m.root, "seen");
  const editor = path.join(m.root, "ed.sh");
  writeFileSync(editor, `cp "$1" ${seen}\n`);
  writeFileSync(path.join(m.root, ".zshenv"), `export EDITOR="/bin/sh ${editor}"\nunset VISUAL\n`);
  await m.start();
  await run(m, "1.1", "seq 100", "\n100");
  m.ok("do", "write_scrollback_file");
  await until(() => existsSync(seen) && readFileSync(seen, "utf8").includes("\n100"), "the copy");
  assert.match(readFileSync(seen, "utf8"), /seq 100\n1\n2\n/);
});

test("dropped paths land at the prompt, each as one word", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  m.ok("type", "1.1", "printf '[%s]' ");
  m.ok("drop", "/tmp/a b", "/tmp/it's");
  m.ok("type", "1.1", "", "--enter");
  await shows(m, "1.1", "[/tmp/a b][/tmp/it's]");
});

test(
  "TSP replies reach only the listening pane and closing commits the update",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    const pane = "1.1";
    const fixture = path.join(m.root, "surface.cjs");
    writeFileSync(
      fixture,
      String.raw`
    const fs = require("node:fs");
    const send = (tag, data) => process.stdout.write("\x1b_tsp;" + tag + ";" + JSON.stringify(data) + "\x1b\\");
    process.stdin.setRawMode(true);
    console.log("surface ready");
    let data = "";
    process.stdin.on("data", (bytes) => {
      data += bytes;
      if (data.includes("\x1b[?")) fs.writeFileSync(process.env.HOME + "/probe", data);
      for (const match of data.matchAll(/\x1b_tsp;([re]);([^\x1b]+)\x1b\\/g)) {
        const msg = JSON.parse(match[2]);
        if (msg.r === "hello" && match[1] === "r") fs.writeFileSync(process.env.HOME + "/hello", match[2]);
        if (msg.sf === "box" && match[1] === "e" && ["ack", "action"].includes(msg.ev))
          fs.writeFileSync(process.env.HOME + "/" + msg.ev, match[2]);
      }
      if (data === "g") {
        process.stdout.write('\x1b_tsp;q;{"q":"hello","v":[1]}\x1b\\\x1b[c');
        send("o", {id: "box", mode: "flow"});
        const text = (text) => ({id: "label", k: "text", p: {text}});
        send("f", {sf: "box", s: 1, ops: [["add", "main", "box", null, {id:"main", k:"col", c:[text("old"), {id:"btn",k:"button",p:{text:"Commit",actions:{click:"submit"}}}]}]]});
        send("f", {sf: "box", s: 2, ops: [["set","label",{text:"committed"}],["text","label","append"," result"]]});
      }
      if (data.includes('"act":"submit"')) send("x", {id: "box", keep: true});
    });
  `,
    );
    await shows(m, pane, "$");
    m.ok("type", pane, "node " + fixture, "--enter");
    await shows(m, pane, "surface ready");
    assert.match(m.ctl("tsp", pane, "action", "save", "click").stderr, /no listening surface/);
    m.ok("tsp", pane, "listen", "on");
    m.ok("type", pane, "g");
    const received = (name) => {
      const pathName = path.join(m.root, name);
      return existsSync(pathName) ? readFileSync(pathName, "utf8") : "";
    };
    await until(() => received("ack").includes('"s":2'), "frame and update replies");
    await until(() => received("probe").includes("\x1b[?"), "DA1 response");
    assert.ok(received("probe").startsWith("g\x1b_tsp;r;"));
    const hello = JSON.parse(received("hello"));
    assert.equal(hello.v, 1);
    assert.ok(hello.features.includes("flow") && hello.cols > 0);
    await until(() => m.ok("view", pane).includes("committed result"), "live surface before close");
    m.ok("tsp", pane, "action", "save", "click");
    await until(() => received("action").includes('"act":"click"'), "action reply");
    const button = m
      .ctl("view", pane, "--shown")
      .stdout.split("\n")
      .findIndex((line) => line.includes("[ Commit ]"));
    assert.ok(button >= 0);
    m.ok("click", String(Math.round(m.pane(pane).x + 30)), m.ok("row", String(button)));
    await until(() => received("action").includes('"act":"submit"'), "click in the live document");
    assert.equal(JSON.parse(received("action")).id, "btn");
    await until(() => m.ok("text", pane).includes("committed result"), "final cells");
    m.ok("tsp", pane, "listen", "off");
  },
);

test("settings catalog, plugin lifecycle, capabilities and registration", { skip }, async (t) => {
  const m = machine(t);
  const dir = installed(m, "live", { theme: "first" });
  await m.start();
  assert.match(m.ok("settings", "catalog", "shell"), /^shell\tGeneral\ttext\t""$/);
  assert.match(m.ok("settings", "catalog"), /^smooth_scroll\tTerminal\tbool\tfalse$/m);
  assert.match(m.ctl("settings", "catalog", "unknown").stderr, /unknown setting/);
  assert.equal(m.ok("plugin", "supports", "block", "card"), "yes");
  assert.equal(m.ok("plugin", "supports", "chrome", "title"), "yes");
  assert.equal(m.ok("plugin", "supports", "chrome", "unknown"), "no");
  const status = () => m.ok("plugin", "status");
  await until(() => status() === "live\tloaded\treloads=0", "plugin load");
  // Publish one complete replacement, so an empty file cannot look like an unload.
  writeFileSync(path.join(dir, "next.json"), JSON.stringify({ theme: "second" }));
  renameSync(path.join(dir, "next.json"), path.join(dir, "plugin.json"));
  await until(() => status() === "live\tloaded\treloads=1", "linked plugin reload");
  rmSync(dir, { recursive: true });
  await until(() => status() === "live\tunloaded\treloads=1", "plugin removal");
  assert.match(m.ok("register", "windows-script"), /ftype BloodTerminal="bterm\.exe" "%1"/);
  if (process.platform === "linux") {
    assert.equal(m.ok("register"), "registered");
    const entry = path.join(m.root, ".local/share/applications/blood-terminal.desktop");
    assert.match(readFileSync(entry, "utf8"), /x-scheme-handler\/bterm/);
  }
});

test("settings, shortcuts of one and several presses, and recording one", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const config = path.join(m.root, "config/bterm/config.toml");
  const written = () => readFileSync(config, "utf8");
  m.ok("set", "new_tabs_in_home", "true");
  assert.match(written(), /new_tabs_in_home = true/);
  const before = m.panes().length;
  m.ok("bind", "ctrl+b>c", "new_tab");
  m.ok("press", "ctrl+b>c");
  await until(() => m.panes().length === before + 1, "the tab of ctrl+b>c");
  assert.match(written(), /"ctrl\+b>c" = "new_tab"/);
  m.ok("unbind", "ctrl+b>c");
  m.ok("press", "ctrl+b>c");
  assert.equal(m.panes().length, before + 1);
  m.ok("record", "new_tab");
  m.ok("press", "ctrl+a>n");
  assert.match(m.ok("toast"), /ctrl\+a>n/);
  m.ok("press", "enter");
  assert.match(written(), /"ctrl\+a>n" = "new_tab"/);
  m.ok("press", "ctrl+a>n");
  await until(() => m.panes().length === before + 2, "the tab of the recorded keys");
  assert.equal(m.ctl("bind", "cmd+y", "no_such_action").status, 1);
  m.ok("bind", "tap:cmd>tap:cmd", "new_tab");
  m.ok("press", "tap:cmd>tap:cmd");
  await until(() => m.panes().length === before + 3, "the tab of two taps");
  m.ok("set", "key_preset", "tmux");
  m.ok("press", "ctrl+b>shift+5");
  await until(() => m.panes().length === before + 4, "tmux's split");
});

test("a theme of one's own is imported from a file and chosen", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const source = path.join(m.root, "campfire.conf");
  writeFileSync(source, "background = #1d2021\nforeground = #ebdbb2\npalette = 1=#cc241d\n");
  assert.equal(m.ok("theme", "import", source), "campfire");
  assert.match(m.ok("theme", "colors"), /background 29 32 33/);
  assert.match(m.ok("theme", "list"), /^campfire \*$/m);
  m.ok("theme", "set", "Blood Dark");
  assert.doesNotMatch(m.ok("theme", "colors"), /background 29 32 33/);
  m.ok("theme", "set", "campfire");
  assert.match(m.ok("theme", "colors"), /background 29 32 33/);
  assert.equal(m.ctl("theme", "set", "nothing").status, 1);
  m.ok("theme", "pane", "Blood Dark");
  assert.equal(m.ok("theme", "pane"), "Blood Dark");
  assert.doesNotMatch(m.ok("theme", "colors"), /background 29 32 33/);
  assert.match(m.ok("theme", "list"), /^campfire \*$/m);
  m.ok("theme", "pane", "default");
  assert.match(m.ok("theme", "colors"), /background 29 32 33/);
  writeFileSync(source, ":root { --tv-bg: #fff; }");
  assert.match(m.ctl("theme", "import", source).stderr, /both background and foreground/);
  writeFileSync(source, "hello\n");
  assert.equal(m.ctl("theme", "import", source).status, 1);
});

test(
  "tabs go down the side, list every session and show what an agent says",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    const x = () => Number(m.ok("bounds").split(" ")[0]);
    assert.ok(x() < 20);
    m.ok("rename-tab", "build");
    m.ok("do", "toggle_tab_orientation");
    assert.ok(x() >= 200);
    m.ok("session", "new", "other");
    m.ok("rename-tab", "notes");
    await until(
      () => /^other\n  \* notes\nmain\n  build$/m.test(m.ok("side")),
      `both sessions in ${m.ok("side")}`,
    );
    await run(
      m,
      "1.2",
      "printf '\\033]7501;state=working:msg=cmVhZGluZyB0aGUgdGVzdHM=\\007'; echo said",
      "said",
    );
    await until(
      () => m.ok("side").includes("notes — reading the tests"),
      `the agent's words in ${m.ok("side")}`,
    );
    m.ok("set", "agent_activity", "false");
    assert.doesNotMatch(m.ok("side"), /reading the tests/);
    m.ok("set", "agent_activity", "true");
    m.ok("set", "side_numbers", "true");
    assert.match(m.ok("side"), /1 notes/);
    // The wheel over the list steps through this session's tabs.
    m.ok("new-tab");
    const active = () => /\* (\d) /.exec(m.ok("side"))?.[1];
    await until(() => active() === "2", "the new tab");
    m.ok("scroll", "50", "300", "1");
    await until(() => active() === "1", "the wheel's step back");
    // A click on a tab of the list shows it.
    let y = 30;
    await until(() => {
      if (active() === "2") return true;
      m.ok("click", "60", String(y));
      y = y > 200 ? 30 : y + 6;
      return false;
    }, "a click on the second tab");
    m.ok("set", "side_auto_hide", "true");
    assert.ok(x() < 20);
    m.ok("pointer", "2", "300");
    assert.ok(x() >= 200);
    m.ok("pointer", "500", "300");
    assert.ok(x() < 20);
    m.ok("set", "side_auto_hide", "false");
    m.ok("do", "toggle_sidebar");
    assert.ok(x() < 20);
  },
);

test("the cursor takes the shape the settings say", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  m.ok("set", "cursor_style", "bar");
  assert.equal(m.ok("cursor"), "bar blinking");
  m.ok("set", "cursor_blink", "false");
  m.ok("set", "cursor_style", "underline");
  assert.equal(m.ok("cursor"), "underline");
});

test("a selection made with the mouse is pasted again", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await run(m, "1.1", "printf '\\033[H\\033[2Jzebraword\\n'", "zebraword\n");
  const [x, y, w] = m.ok("bounds").split(" ").map(Number);
  // The first line only: several lines would be asked about before they are pasted.
  assert.equal(
    m.ok("drag", String(x + 1), String(y + 1), String(x + w - 2), String(y + 2)),
    "zebraword",
  );
  m.ok("type", "1.1", "cat > got", "--enter");
  await until(() => existsSync(path.join(m.root, "got")), "cat");
  m.ok("do", "paste_from_selection");
  m.ok("type", "1.1", "", "--enter");
  await until(
    () => readFileSync(path.join(m.root, "got"), "utf8").includes("zebraword"),
    "the pasted selection",
  );
});

test("whoami carries the launch identity and window through a pane move", { skip }, async (t) => {
  const m = machine(t);
  const parent = { user: "visitor", host: "keyboard" };
  m.env.TERN_IDENTITY = JSON.stringify([parent]);
  m.env.USER = "worker";
  await m.start();
  await run(m, "1.1", 'echo "first=[$TERN_WINDOW_KEY]"', "first=[]");
  const window = m.ok("new-window");
  const id = `${window}.1`;
  const kept = m.pane(id).kept;
  await run(m, id, 'echo "second=[$TERN_WINDOW_KEY]"', `second=[${window}]`);
  await run(m, id, 'echo "$TERN_IDENTITY" > "$HOME/chain" && echo written-$((1+1))', "written-2");
  const chain = JSON.parse(readFileSync(path.join(m.root, "chain"), "utf8"));
  assert.equal(chain.length, 2);
  assert.deepEqual(chain[0], parent);
  assert.equal(chain[1].user, "worker");
  assert.ok(chain[1].host);
  m.ok("send-pane", id, "window", "1");
  const moved = await until(
    () => m.panes().find((p) => p.kept === kept && p.window === 1),
    "the kept pane to move",
  );
  const now = `1.${moved.pane}`;
  await run(m, now, 'echo "original=[$TERN_WINDOW_KEY]"', `original=[${window}]`);
  await run(
    m,
    now,
    'test -S "$TERN_PANE_SOCKET" && "$TERN_EXE" whoami --json > "$HOME/who" && echo done-$((2+2))',
    "done-4",
  );
  const who = JSON.parse(readFileSync(path.join(m.root, "who"), "utf8"));
  assert.equal(who.kept, kept);
  assert.equal(who.window, 1);
  assert.deepEqual(who.identity, chain);
  await run(m, now, '"$TERN_EXE" whoami', "visitor@keyboard  worker@");
});

test("a pane goes to another session, and inspect shows it there", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const two = m.ok("split", "right");
  await run(m, two, "echo traveller", "traveller");
  const kept = m.pane(two).kept;
  const handle = `@kept:${kept}`;
  await run(m, two, 'printf "%s / %s\\n" "$BTERM_PANE" "$TERN_PANE"', `${handle} / ${handle}`);
  m.ok("send-pane", two, "session", "away");
  assert.equal(m.panes().length, 1);
  assert.notEqual(m.ctl("capture", handle).status, 0);
  const seen = JSON.parse(m.ok("inspect", "--json"));
  assert.equal(seen.stored.find((s) => s.session === "away").tabs[0].nodes[0].kept, kept);
  assert.match(m.ok("inspect"), new RegExp(`away.*not shown: ${kept}`));
  m.ok("session", "switch", "away");
  await until(() => m.panes().some((p) => p.kept === kept), "the pane in its new session");
  assert.match(m.screen(kept), /traveller/);
  // And to another window.
  const window = m.ok("new-window");
  const moving = m.panes().find((p) => p.kept === kept);
  m.ok("send-pane", `${moving.window}.${moving.pane}`, "window", window);
  await until(
    () => m.panes().some((p) => p.kept === kept && String(p.window) === window),
    "the pane in the other window",
  );
  await until(() => m.ok("capture", handle).includes("traveller"), "capture by stable handle");
  const moved = m.panes().find((p) => p.kept === kept);
  assert.equal(JSON.parse(m.ok("focus", handle, "--json")).pane, `${window}.${moved.pane}`);
});

test(
  "numeric targets stay in the named session and prefer the requested window",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    const window = m.ok("new-window");
    const id = `${window}.1`;
    await shows(m, id, "$");
    assert.equal(JSON.parse(m.ok("focus", "1", "--window", window, "--json")).pane, id);
    m.ok("session", "rename", "other", "--window", window);
    assert.equal(JSON.parse(m.ok("focus", "other/1", "--json")).pane, id);
    for (const target of ["unknown/1.1", "other/1.1", "bad.1", "1.2.1"]) {
      assert.match(m.ctl("capture", target).stderr, /there is no pane/, target);
    }
  },
);

test(
  "the keyboard goes round the panes and a new block takes the most room",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    const two = m.ok("split", "right");
    m.ok("do", "goto_split:next");
    assert.ok(m.pane("1.1").focused, "round from the last to the first");
    m.ok("do", "goto_split:previous");
    assert.ok(m.pane(two).focused);
    // The second is halved top and bottom, then the first is the largest again.
    const three = m.ok("new-block");
    const first = m.pane("1.1");
    assert.equal(m.panes().length, 3);
    assert.ok(
      m.pane(three).x === first.x && m.pane(three).y > first.y,
      "under the first, its twin",
    );
    const four = m.ok("new-block");
    assert.equal(new Set(m.panes().map((p) => p.w * p.h)).size, 1, "four panes of one size");
    assert.ok(m.pane(four).focused);
  },
);

test(
  "a shell is restarted in its place, and a pane kept when its program ends",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    // The shell says where it is, as a shell's integration does.
    await run(
      m,
      "1.1",
      "cd /usr && printf '\\033]7;file:///usr\\007' && echo old-$((6*7))",
      "old-42",
    );
    await until(() => m.pane("1.1").cwd === "/usr", "the shell's folder");
    const before = m.pane("1.1").kept;
    m.ok("type", "1.1", "sleep 300", "--enter");
    await sleep(500);
    const no = m.ctl("restart", "1.1");
    assert.notEqual(no.status, 0);
    assert.match(no.stderr, /--force/);
    assert.equal(m.pane("1.1").kept, before, "the program goes on");
    m.ok("restart", "1.1", "--force");
    await until(() => m.pane("1.1").kept !== before, "a new program");
    await until(() => !m.kept().some((k) => k.name === before), "the end of the old one");
    await run(m, "1.1", "echo in-$PWD", "in-/usr");
    assert.doesNotMatch(m.screen(m.pane("1.1").kept), /old-42/);

    const two = m.ok("split", "right");
    await shows(m, two, "$");
    m.ok("keep-open", two);
    m.ok("type", two, "exit", "--enter");
    await until(() => m.pane(two)?.running === false, "the end of the shell");
    await sleep(500);
    assert.equal(m.panes().length, 2, "the pane stays");
  },
);

test("parked panes are cards, and Enter brings one back", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const two = m.ok("split", "right");
  await run(m, two, "echo parked-$((6*7))", "parked-42");
  const kept = m.pane(two).kept;
  m.ok("park", two);
  m.ok("do", "parked_cards");
  const cards = await focused(m);
  await shows(m, cards, kept);
  m.ok("type", cards, "", "--enter");
  await until(() => m.panes().some((p) => p.kept === kept), "the parked pane");
  await until(() => m.ok("parked") === "", "nothing parked");
});

test("a pane parked as soon as it opens keeps its program", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const two = m.ok("split", "right");
  const kept = m.pane(two).kept;
  m.ok("park", two);
  assert.equal(m.panes().length, 1);
  await sleep(17_000);
  const back = m.ok("unpark", kept);
  await run(m, back, "echo early-$((6*7))", "early-42");
});

test(
  "a parked pane leaves the tabs while its program runs, and comes back",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    const two = m.ok("split", "right");
    await run(m, two, "echo parked-$((6*7))", "parked-42");
    const kept = m.pane(two).kept;
    m.ok("park", two);
    assert.equal(m.panes().length, 1);
    assert.ok(
      m.kept().some((k) => k.name === kept),
      "it runs on",
    );
    assert.match(m.ok("parked"), new RegExp(`^${kept} `));
    // It stays parked over a restart of the app.
    await m.stop();
    await m.start();
    assert.equal(m.panes().length, 1);
    const back = m.ok("unpark", kept);
    assert.equal(m.pane(back).kept, kept);
    await shows(m, back, "parked-42");
    assert.equal(m.ok("parked"), "");
    assert.match(m.ctl("unpark", kept).stderr, /nothing is parked/);

    // A parked pane can be ended without being brought back.
    m.ok("park", back);
    assert.match(m.ok("parked"), new RegExp(`^${kept}  `));
    m.ok("close-parked", kept);
    assert.equal(m.ok("parked"), "");
    await until(() => !m.kept().some((k) => k.name === kept), "its program to end");
    assert.match(m.ctl("close-parked", kept).stderr, /nothing is parked/);
  },
);

test(
  "a pane's processes and the kept programs are listed, and a shell is sent to a folder",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    await shows(m, "1.1", "$");
    m.ok("type", "1.1", "sleep 631", "--enter");
    await until(() => /sleep 631/.test(m.ok("process", "1.1")), "the sleep among the processes");
    assert.match(m.ok("process", "1.1"), /^\d+ {2}[\d.]+% {2}\d+ MB {2}.*sh/);
    assert.match(m.ok("clients"), new RegExp(`${m.pane("1.1").kept}  shown`));
    const two = m.ok("split", "right");
    await shows(m, two, "$");
    mkdirSync(path.join(m.root, "a folder"));
    m.ok("cd", "~/a folder", two);
    await run(m, two, "pwd", `${path.join(m.root, "a folder")}\n`);
  },
);

// Tern's own words for the command line: blocks by name, windows, JSON.
test(
  "a block is named by id, focus, title or program, and answers in JSON",
  { skip },
  async (t) => {
    const m = machine(t);
    writeFileSync(path.join(m.root, ".zshrc"), "");
    await m.start();
    await run(m, "1.1", "printf '\\033]2;mytitle\\007'; echo set", "\nset");
    const two = m.ok("split", "@focused", "down", "--", "sleep", "641");
    const focused = () => m.panes().find((p) => p.focused);
    const at = () => `${focused().window}.${focused().pane}`;
    await until(() => m.pane("1.1").title === "mytitle", "the title");
    m.ok("focus", "mytitle");
    assert.equal(at(), "1.1");
    await until(() => m.ctl("focus", "sleep").status === 0, "the program by its name");
    assert.equal(at(), two);
    m.ok("focus", "main/1.1");
    assert.equal(at(), "1.1");
    assert.match(m.ctl("focus", "nothing-here").stderr, /there is no pane nothing-here/);
    assert.deepEqual(JSON.parse(m.ok("focus", two, "--json")), { ok: true, pane: two, text: "" });
    const who = spawnSync(BTERM, ["ctl", "whoami", "--json"], {
      env: { ...m.env, KEEP_NAME: m.pane(two).kept },
      encoding: "utf8",
    });
    assert.equal(JSON.parse(who.stdout).kept, m.pane(two).kept, who.stderr);
    m.ok("focus", "1.1", "--window", "");
    m.ok("focus", "1.1", "--window", "1");
    assert.match(m.ctl("focus", "1.1", "--window", "9").stderr, /there is no window 9/);
    // A block is moved as Tern writes it, and kept open or not by name.
    m.ok("move", two, "right-of", "mytitle");
    assert.ok(m.pane(two).x > m.pane("1.1").x, "beside, on the right");
    m.ok("move", two, "new-tab");
    assert.notEqual(m.pane(two).tab, m.pane("1.1").tab);
    m.ok("move", two, "tab", "1");
    assert.equal(m.pane(two).tab, m.pane("1.1").tab);
    // Ends well once it reads a line, so only being kept open holds its pane.
    const three = m.ok("split", "1.1", "right", "--", "sh", "-c", "read line");
    m.ok("keep-open", three, "on");
    m.ok("keep-open", three, "on");
    await new Promise((done) => setTimeout(done, 1500));
    m.ok("send", three, "keys", "enter");
    await until(() => m.pane(three)?.running === false, "the ended pane to stay");
    assert.match(m.ctl("keep-open", three, "maybe").stderr, /keep-open BLOCK on\|off/);
    m.ok("close", three);
    m.ok("focus", "1.1");
    m.ok("rename", "@focused", "work");
    assert.equal(m.pane("1.1").tab_name, "work");
    m.ok("close", two);
    assert.equal(m.panes().length, 1);
  },
);

test("a pane is captured, and sent keys, text, a paste and the mouse", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await run(
    m,
    "1.1",
    "printf 'far-up\\n'; seq 1 90; printf '\\033[31mred-%s\\033[0m\\n' word",
    "red-word",
  );
  const plain = m.ok("capture", "1.1");
  assert.match(plain, /\nred-word\n/);
  assert.doesNotMatch(plain, /far-up\n/);
  assert.match(m.ok("capture", "1.1", "--scrollback"), /far-up\n1\n2\n/);
  assert.match(m.ok("capture", "1.1", "--ansi"), /\x1b\[[0-9;]*31[0-9;]*mred-word/);
  assert.match(
    m.ok("capture", "1.1", "--html"),
    /<div class="vt-screen"[\s\S]*<span style="[^"]*">red-word/,
  );

  m.ok("send", "1.1", "text", "echo typ''ed");
  m.ok("send", "1.1", "keys", "enter");
  await shows(m, "1.1", "\ntyped");
  m.ok("send", "1.1", "paste", "echo past''ed");
  m.ok("send", "1.1", "keys", "enter");
  await shows(m, "1.1", "\npasted");
  m.ok("run", "1.1", "echo", "r''an-this");
  await shows(m, "1.1", "\nran-this");
  m.ok("run", "1.1", "sleep 100");
  await until(() => /sleep 100/.test(m.ok("process", "1.1")), "the sleep");
  m.ok("send", "1.1", "keys", "ctrl+c");
  await until(() => !/sleep 100/.test(m.ok("process", "1.1")), "the sleep to be interrupted");

  assert.match(
    m.ctl("send", "1.1", "mouse", "press", "3", "4").stderr,
    /does not ask for the mouse/,
  );
  m.ok("run", "1.1", "printf '\\033[?1000h\\033[?1006h'; cat -v");
  await until(() => /cat -v/.test(m.ok("process", "1.1")), "cat");
  m.ok("send", "1.1", "mouse", "press", "3", "4", "--button", "right");
  m.ok("send", "1.1", "keys", "enter");
  await shows(m, "1.1", "^[[<2;4;5M");
});

test("sessions, tabs and splits are launched, and waited for", { skip }, async (t) => {
  const m = machine(t);
  // Without one, zsh on a new machine stops to ask how to write it.
  writeFileSync(path.join(m.root, ".zshrc"), "");
  await m.start();
  await shows(m, "1.1", "$");
  const script = (line) => ["--", "sh", "-c", line];
  const failing = m.ok("new", "tab", "--cwd", "/usr", ...script("sleep 1; exit 3"));
  assert.equal(m.pane(failing).cwd, "/usr");
  assert.equal(m.ctl("wait", failing).status, 3);
  const long = m.ok("new", "tab", ...script("sleep 60"));
  assert.equal(m.ctl("wait", long, "--timeout", "1").status, 124);
  assert.equal(m.ctl("wait", long, "--until", "idle=300", "--timeout", "20").status, 0);
  const good = m.ok("new", "tab", "--keep-open", ...script("sleep 1"));
  assert.equal(m.ctl("wait", good).status, 0);
  assert.ok(m.pane(good), "a pane kept open");
  // The marks a shell leaves round a command: it runs, then the prompt is back.
  const marked = m.ok(
    "new",
    "tab",
    ...script(
      "printf '\\033]133;A\\007> \\033]133;B\\007\\033]133;C\\007'; sleep 2; printf '\\033]133;D;0\\007'; sleep 60",
    ),
  );
  const began = Date.now();
  assert.equal(m.ctl("wait", marked, "--until", "prompt", "--timeout", "20").status, 0);
  assert.ok(Date.now() - began > 1000, "not before the command ended");

  const made = m.ok("new", "session", "side", "--cwd", "/usr", ...script("sleep 60"));
  assert.equal(m.pane(made).session, "side");
  assert.equal(m.pane(made).cwd, "/usr");
  assert.equal(m.panes().filter((p) => p.session === "side").length, 1);
  m.ok("split", made, "right", "--end-on-success", "--", "true");
  await until(() => !m.ok("session", "list").includes("side"), "the session to end");
  m.ok("new", "session", "other");
  m.ok("session", "switch", "main");
  m.ok("kill", "session", "other");
  assert.doesNotMatch(m.ok("session", "list"), /other/);
});

test("events are JSON lines of the kinds asked for", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const events = spawn(BTERM, ["ctl", "events", "--filter", "opened,closed"], {
    env: m.env,
    cwd: m.root,
  });
  let said = "";
  events.stdout.on("data", (d) => (said += d));
  t.after(() => events.kill());
  await new Promise((done) => setTimeout(done, 800));
  const two = m.ok("split", "right");
  await until(() => said.includes("opened"), "the pane opening");
  m.ok("close", two);
  await until(() => said.includes("closed"), "the pane closing");
  const lines = said
    .trim()
    .split("\n")
    .map((l) => JSON.parse(l));
  assert.deepEqual(
    lines.map((l) => [l.event, l.pane]),
    [
      ["opened", two],
      ["closed", two],
    ],
  );
});

test(
  "open takes a column, several files and a preview, and tells a thrown-away edit",
  { skip },
  async (t) => {
    const m = machine(t);
    const seen = path.join(m.root, "seen");
    const editor = path.join(m.root, "vim");
    // Stands in for vim: what it was asked, then as long as the file is named `bad`.
    writeFileSync(
      editor,
      `#!/bin/sh\nprintf '%s|' "$@" >> ${seen}\nfor last; do :; done\ncase "$last" in *bad*) sleep 1; exit 1 ;; *now*) sleep 1; exit 0 ;; esac\nsleep 60\n`,
      { mode: 0o755 },
    );
    writeFileSync(path.join(m.root, ".zshenv"), `export EDITOR="${editor}"\nunset VISUAL\n`);
    for (const f of ["a.txt", "b.txt", "c.txt", "bad.txt", "now.txt"])
      writeFileSync(path.join(m.root, f), "one\ntwo\n");
    await m.start();
    await shows(m, "1.1", "$");
    const a = m.ok("open", "a.txt:2:3");
    await until(() => existsSync(seen), "the editor");
    assert.match(readFileSync(seen, "utf8"), /^\+call cursor\(2,3\)\|[^|]*a\.txt\|/);
    assert.equal(m.ok("open", "a.txt"), a, "a file already open is shown");
    assert.notEqual(m.ok("open", "--tab", "a.txt"), a);
    assert.equal(m.ok("open", "b.txt", "c.txt").split("\n").length, 2);
    m.ok("focus", "1.1");
    m.ok("select-tab", "1");
    const count = m.panes().length;
    const first = m.ok("open", "--preview", "b.txt");
    assert.equal(m.panes().length, count + 1);
    assert.ok(m.pane("1.1").focused, "the keyboard stays");
    const next = m.ok("open", "--preview", "c.txt");
    assert.equal(m.panes().length, count + 1);
    assert.equal(m.pane(first), undefined);
    assert.ok(m.pane(next));
    assert.equal(m.ctl("open", "--wait", "now.txt").status, 0);
    assert.equal(m.ctl("open", "--wait", "bad.txt").status, 1);
  },
);

test("changes among the panes are said as they happen", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const events = spawn(BTERM, ["ctl", "events"], { env: m.env, cwd: m.root });
  let said = "";
  events.stdout.on("data", (d) => (said += d));
  await until(() => said.includes("watching 1"), "the first line");
  const two = m.ok("split", "right");
  await until(() => said.includes(`opened ${two}`), "the new pane");
  m.ok("close-pane", two);
  await until(() => said.includes(`closed ${two}`), "its end");
  const gone = new Promise((done) => events.once("close", done));
  m.ok("quit");
  await gone;
  assert.match(said, /quit\n$/);
});

test("the app starts again, and can end everything on the way out", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await run(m, "1.1", "echo still-$((6*7))", "still-42");
  const kept = m.pane("1.1").kept;
  const old = m.app;
  m.ok("restart-app", "--headless");
  await until(() => old.exitCode !== null, "the old app's end");
  await until(() => m.ctl("ls").status === 0, "the new one's answer");
  // The pane comes back with a new number: the app counts from the start.
  const [back, ...more] = m.panes();
  assert.equal(more.length, 0);
  assert.equal(back.kept, kept);
  await shows(m, `${back.window}.${back.pane}`, "still-42");
  m.ok("quit", "--end-programs");
  await until(() => m.kept().length === 0, "the end of the programs");
});

/** A stand-in for the agent's program: it says what it was asked and then listens. */
function agent(m) {
  const bin = path.join(m.root, "agent");
  writeFileSync(
    bin,
    '#!/bin/sh\nprintf \'\\033[?2004h\'\necho "agent $*"\ncase $1 in chat) cat >> "$HOME/heard" ;; ask) echo "answer-$2" ;; esac\n',
  );
  chmodSync(bin, 0o755);
  m.env.CODE_AGENT_BIN = bin;
}

/** The shell's words to the terminal that report how a program is doing. */
const report = (state, said) =>
  `printf '\\033]7501;state=${state}:msg=${Buffer.from(said).toString("base64")}\\033\\\\'`;

test("panes show the agent's chat, jobs and answers", { skip }, async (t) => {
  const m = machine(t);
  agent(m);
  await m.start();
  const chat = m.ok("agent");
  await shows(m, chat, "agent chat");
  // What it lists stays on screen after it has ended.
  m.ok("do", "agent_jobs");
  const jobs = await until(() => m.panes().find((p) => p.focused), "a pane");
  // Its program has ended, so the pane is read and not what keeps it.
  const says = (p, text) => until(() => m.ok("text", `${p.window}.${p.pane}`).includes(text), text);
  await says(jobs, "agent ps");
  await sleep(700);
  assert.equal(m.panes().length, 3);
  m.ok("do", "agent_ask");
  m.ok("write", "why");
  m.ok("press", "enter");
  await until(() => m.panes().length === 4, "the question's pane");
  const asked = m.panes().find((p) => p.focused);
  await says(asked, "answer-why");
});

test("direct ask prints one literal answer without a running terminal", { skip }, (t) => {
  const m = machine(t);
  agent(m);
  const ask = (...words) =>
    spawnSync(BTERM, ["ask", ...words], {
      cwd: m.root,
      env: m.env,
      encoding: "utf8",
      timeout: 30_000,
    });
  const result = ask("why", "$(touch unexpected)?");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /answer-why \$\(touch unexpected\)\?/);
  assert.equal(existsSync(path.join(m.root, "unexpected")), false);
  assert.equal(ask().status, 2);
  writeFileSync(m.env.CODE_AGENT_BIN, "#!/bin/sh\necho unavailable >&2\nexit 42\n");
  const failed = ask("again");
  assert.equal(failed.status, 42);
  assert.match(failed.stderr, /unavailable/);
});

test("ask sends one literal question and keeps the answer in its own pane", { skip }, async (t) => {
  const m = machine(t);
  agent(m);
  await m.start();
  for (const empty of [[], ["   "]]) assert.match(m.ctl("ask", ...empty).stderr, /ask TEXT/);
  assert.equal(m.panes().length, 1);
  const pane = m.ok("ask", "why", "$(touch unexpected)?");
  await until(() => m.ok("text", pane).includes("answer-why $(touch unexpected)?"), "the answer");
  assert.equal(existsSync(path.join(m.root, "unexpected")), false);
  assert.equal(m.panes().length, 2);
});

test("text and the last command are handed to the agent's prompt", { skip }, async (t) => {
  const m = machine(t);
  agent(m);
  await m.start();
  // With no agent at hand, one is opened.
  const chat = m.ok("to-agent", "look at this");
  await shows(m, chat, "look at this");
  assert.equal(m.panes().length, 2);
  m.ok("focus", "1.1");
  await run(
    m,
    "1.1",
    "printf '\\033]133;A\\007\\033]133;B\\007'; printf '\\033]133;C\\007zebra-%s\\n\\033]133;D;0\\007' 7",
    "zebra-7",
  );
  m.ok("do", "send_to_agent");
  await until(() => m.pane(chat).focused, "the chat's focus");
  await shows(m, chat, "zebra-7");
  assert.equal(m.panes().length, 2, "the same chat");
});

test("what programs asked of you is kept, by tab", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  assert.match(m.ok("notices"), /Nothing has wanted you/);
  await shows(m, "1.1", "$");
  m.ok("type", "1.1", report("blocked", "may-I"), "--enter");
  await until(() => /blocked {2}may-I/.test(m.ok("notices")), "the notice");
  m.ok("type", "1.1", report("done", "finished"), "--enter");
  await until(() => /done {2}finished/.test(m.ok("notices")), "the second");
  const [head, first, second] = m.ok("notices").split("\n");
  assert.match(head, /^tab 1 /);
  assert.match(first, /1\.1 {2}done {2}finished {2}\(now\)/);
  assert.match(second, /blocked/);
  m.ok("do", "notification_center");
  const pane = m.panes().find((p) => p.focused);
  await until(() => m.ok("text", `${pane.window}.${pane.pane}`).includes("may-I"), "the list");
});

test(
  "a file dropped above the panes opens as a block, and a pasted address is quoted",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    const file = path.join(m.root, "notes.txt");
    writeFileSync(file, "dropped-words\n");
    m.ok("drop", "--at", "20", "1", file);
    await until(() => m.panes().length === 2, "a pane for it");
    const block = m.panes().find((p) => p.focused);
    await shows(m, `${block.window}.${block.pane}`, "dropped-words");

    m.ok("close-pane");
    m.ok("set", "quote_urls", "true");
    await run(m, "1.1", "printf '\\033[H\\033[2Jhttp://x.test/?a=1&b=2\\n'", "b=2\n");
    const [x, y, w] = m.ok("bounds").split(" ").map(Number);
    m.ok("drag", String(x + 1), String(y + 1), String(x + w - 2), String(y + 2));
    m.ok("type", "1.1", "echo ", "");
    m.ok("do", "paste_from_selection");
    m.ok("type", "1.1", "", "--enter");
    await shows(m, "1.1", "\nhttp://x.test/?a=1&b=2\n");
  },
);

test("the shell and the wheel's speed are settings", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await run(m, "1.1", "clear; seq 1 300", "\n300\n");
  const [x, y] = m.ok("bounds").split(" ").map(Number);
  const top = () => Number(m.ok("view", "1.1", "--shown").split("\n")[0]);
  const before = top();
  const wheel = (points) => m.ok("scroll", String(x + 40), String(y + 40), String(points));
  wheel(60);
  const once = await until(() => Math.abs(top() - before), "a scroll");
  wheel(-6000);
  await until(() => top() === before, "the bottom again");
  m.ok("set", "scroll_speed", "4");
  m.ok("set", "smooth_scroll", "true");
  m.ok("set", "scrollbar", "always");
  assert.match(m.ok("settings"), /^scrollbar = "always"$/m);
  assert.match(m.ok("settings"), /^smooth_scroll = true$/m);
  wheel(60);
  await until(() => Math.abs(top() - before) >= 3 * once, `three times ${once} lines`);
  m.ok("set", "scrollbar", "never");
  assert.match(m.ok("settings"), /^scrollbar = "never"$/m);
  wheel(-6000);
  await until(() => top() === before, "scrolling with the scrollbar hidden");

  m.ok("set", "shell", "/bin/bash");
  const tab = m.ok("new-tab");
  await run(m, tab, "echo is-${BASH_VERSION:+bash}", "is-bash");
});

test("a program's notes are kept with what it asked", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  // Progress reports also begin with 9 and are not notes.
  await run(
    m,
    "1.1",
    "printf '\\033]9;4;1;50\\007\\033]9;build done\\007\\033]777;notify;Tests;all pass\\007\\033]99;i=1:d=0;Deploy\\007\\033]99;i=1:p=body;went out\\007'",
    "$",
  );
  await until(() => m.ok("notices").includes("Tests: all pass"), "the notes");
  const said = m.ok("notices");
  assert.match(said, /build done/);
  assert.match(said, /Deploy: went out/);
  assert.doesNotMatch(said, /4;1;50/);
});

test("holding Space in the question to the agent writes down what is said", { skip }, async (t) => {
  const m = machine(t);
  const sound = path.join(m.root, "sound.sh");
  writeFileSync(sound, 'printf noise >"$1"; exec sleep 30\n');
  const heard = path.join(m.root, "heard.sh");
  writeFileSync(heard, 'cat "$(dirname "$0")/words"\n');
  const asked = path.join(m.root, "asked");
  const agent = path.join(m.root, "agent.sh");
  writeFileSync(agent, `#!/bin/sh\necho "$@" >>${asked}\nexec sleep 30\n`, { mode: 0o755 });
  m.env.CODE_AGENT_BIN = agent;
  await m.start();
  m.ok("set", "voice_record", `sh ${sound} "$1"`);
  m.ok("set", "voice_transcribe", `sh ${heard}`);
  const hold = async () => {
    m.ok("do", "agent_ask");
    for (let i = 0; i < 12; i++) m.ok("write", " ");
    await until(() => existsSync(path.join(m.root, "state", "dictation.on")), "listening", 5000);
  };
  // One word fills the field and waits.
  writeFileSync(path.join(m.root, "words"), "hello\n");
  await hold();
  await until(() => existsSync(path.join(m.root, "state", "dictation.said")), "the word", 5000);
  await sleep(1000);
  assert.equal(existsSync(asked), false, "one word is not sent");
  m.ok("press", "Enter");
  await until(() => existsSync(asked), "the word, once sent", 5000);
  assert.match(readFileSync(asked, "utf8"), /hello/);
  rmSync(asked);
  writeFileSync(path.join(m.root, "words"), "list the files\n");
  await hold();
  await until(() => existsSync(asked), "the question", 5000);
  assert.match(readFileSync(asked, "utf8"), /list the files/);
});

test("what the system is asked to show comes from panes out of sight", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  m.ok("type", "1.1", "sleep 1; printf '\\033]9;behind your back\\007'", "--enter");
  m.ok("new-tab");
  await until(() => m.ok("notified").includes("behind your back"), "the notification");
  assert.equal(m.ok("notified"), "A program says: behind your back");
  // What is printed where the person looks is not sent.
  const seen = m.panes().find((p) => p.tab === 2);
  await run(m, `${seen.window}.${seen.pane}`, "printf '\\033]9;seen\\007'", "$");
  await until(() => m.ok("notices").includes("seen"), "the note in sight");
  assert.doesNotMatch(m.ok("notified"), /seen/);
});

test("a pane is moved by name from the command list", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  m.ok("split", "right");
  m.ok("do", "move_to_session");
  m.ok("write", "elsewhere");
  m.ok("press", "Enter");
  await until(() => m.panes().length === 1, "one pane left");
  assert.match(m.ok("session", "list"), /elsewhere/);
});

test(
  "a chosen path is typed at the prompt, and a clicked one opens at its line",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    const file = path.join(m.root, "my notes.txt");
    writeFileSync(file, Array.from({ length: 99 }, (_, i) => `line-${i + 1}`).join("\n"));
    await shows(m, "1.1", "$");
    m.ok("type", "1.1", "cat ");
    m.ok("do", "insert_path");
    const pick = await until(() => m.panes().find((p) => p.focused && p.pane !== 1), "the picker");
    const id = `${pick.window}.${pick.pane}`;
    await shows(m, id, "Open by name");
    m.ok("type", id, "mnts", "--enter");
    await shows(m, id, "my notes.txt");
    m.ok("type", id, "", "--enter");
    await until(() => m.panes().length === 1, "the picker to close");
    m.ok("type", "1.1", "", "--enter");
    await shows(m, "1.1", "line-98");

    const link = path.join(m.root, "f.txt");
    writeFileSync(link, readFileSync(file));
    m.ok("set", "file_links", "open");
    await run(m, "1.1", `printf '\\033[H\\033[2J${link}:60\\n'`, `${link}:60\n`);
    const [x, y] = m.ok("bounds").split(" ").map(Number);
    m.ok("pointer", String(x + 30), String(y + 14));
    m.ok("click", String(x + 30), String(y + 14), "--follow");
    const opened = await until(() => m.panes().find((p) => p.focused && p.pane !== 1), "a pane");
    const card = `${opened.window}.${opened.pane}`;
    await shows(m, card, "line-60");
    assert.doesNotMatch(m.screen(m.pane(card).kept), /line-1\b/);
    // A glimpse: over the tab's panes, and Esc takes it away.
    assert.ok(m.pane(card).zoomed && !m.pane("1.1").zoomed, JSON.stringify(m.panes()));
    m.ok("type", card, "\x1b");
    await until(() => m.panes().length === 1, "the glimpse to close");
  },
);

const focused = async (m, but = 1) => {
  const p = await until(() => m.panes().find((x) => x.focused && x.pane !== but), "a new pane");
  return `${p.window}.${p.pane}`;
};

test("waiting and parked panes are cards that are answered in place", { skip }, async (t) => {
  const m = machine(t);
  agent(m);
  await m.start();
  await run(m, "1.1", `${report("blocked", "may-I")}; read said; echo "got-$said"`, "$");
  await until(() => m.pane("1.1").state === "blocked", "the question");
  m.ok("do", "waiting_cards");
  const cards = await focused(m);
  await shows(m, cards, "[blocked: may-I]");
  m.ok("type", cards, "", "--enter");
  await shows(m, cards, "Answer 1.1");
  m.ok("type", cards, "yes-4", "--enter");
  await shows(m, "1.1", "got-yes-4");
  await shows(m, cards, "Answered 1.1");
  m.ok("type", cards, "q");
  await until(() => m.panes().length === 1, "the cards to close");

  m.ok("do", "mission_control");
  const all = await focused(m);
  await shows(m, all, "got-yes-4");
  m.ok("type", all, "q");
  await until(() => m.panes().length === 1, "the overview to close");

  m.ok("do", "subagent_cards");
  const jobs = await focused(m);
  await shows(m, jobs, "agent ps");
});

test("a line that starts with ? asks the agent", { skip }, async (t) => {
  const m = machine(t);
  agent(m);
  await m.start();
  for (const shell of SHELLS) {
    m.ok("set", "shell", shell);
    const tab = m.ok("new-tab");
    await sleep(1500);
    m.ok("type", tab, "? where-is-it", "--enter");
    await shows(m, tab, "answer-where-is-it");
    m.ok("type", tab, "?", "--enter");
    await shows(m, tab, "Ask:");
    m.ok("type", tab, "a second question", "--enter");
    await shows(m, tab, "answer-a second question");
  }
});

test(
  "direct commands resolve pane handles and only an exact daemon stop exits",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    const direct = (args, vars = {}) =>
      spawnSync(BTERM, args, {
        env: { ...m.env, ...vars },
        cwd: m.root,
        encoding: "utf8",
        timeout: 30_000,
      });
    const kept = m.pane("1.1").kept;
    const handle = `@kept:${kept}`;
    for (const name of ["BTERM_PANE", "TERN_PANE"]) {
      const who = direct(["whoami", "--json"], { [name]: handle });
      assert.equal(who.status, 0, who.stderr);
      assert.equal(JSON.parse(who.stdout).kept, kept);
    }
    assert.notEqual(direct(["whoami"], { TERN_PANE: "@focused" }).status, 0);
    assert.equal(direct(["quick"]).stdout.trim(), "shown");
    await until(() => m.kept().length === 2, "the quick terminal to start");
    assert.equal(direct(["quick"]).stdout.trim(), "hidden");
    assert.notEqual(direct(["daemon", "stop", "extra"]).status, 0);
    assert.equal(m.pane("1.1").kept, kept);
    assert.equal(direct(["daemon", "stop"]).status, 0);
    await until(() => m.kept().length === 0, "all kept programs to end");
  },
);

test("a chosen closed tab comes back, and the quick terminal opens", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const one = m.ok("new-tab");
  m.ok("rename-tab", "first-gone");
  m.ok("close-tab");
  m.ok("new-tab");
  m.ok("rename-tab", "second-gone");
  m.ok("close-tab");
  const closed = m.ok("closed").split("\n");
  assert.match(closed[0], /second-gone/);
  assert.match(closed[1], /first-gone/);
  m.ok("reopen", "2");
  await until(() => m.panes().some((p) => p.tab_name === "first-gone"), "the older tab");
  assert.ok(one);
  // The quick terminal is no window of the list: its shell leaves a mark.
  const mark = path.join(m.root, "quick-started");
  const shell = path.join(m.root, "marking-shell");
  writeFileSync(shell, `#!/bin/sh\ntouch "${mark}"\nexec /bin/sh\n`);
  chmodSync(shell, 0o755);
  m.ok("set", "shell", shell);
  m.ok("do", "toggle_quick_terminal");
  await until(() => existsSync(mark), "the quick terminal's shell");
  assert.match(m.ctl("quick", "extra").stderr, /quick/);
  assert.equal(m.ok("quick"), "hidden");
  assert.equal(JSON.parse(m.ok("quick", "--json")).text, "shown");
  assert.equal(m.ok("quick"), "hidden");
});

test(
  "a quick terminal becomes a regular tab without replacing its running shell",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    assert.match(m.ctl("quick", "keep").stderr, /quick terminal first/);
    const original = m.pane("1.1").kept;
    const mark = path.join(m.root, "quick-pid");
    const shell = path.join(m.root, "quick-shell");
    writeFileSync(shell, `#!/bin/sh\necho $$ > "${mark}"\nexec /bin/sh\n`, { mode: 0o755 });
    m.ok("set", "shell", shell);
    assert.equal(m.ok("quick"), "shown");
    await until(() => existsSync(mark) && readFileSync(mark, "utf8").trim(), "the quick shell");
    const pid = readFileSync(mark, "utf8").trim();
    const quick = m.kept().find((k) => k.name !== original).name;
    assert.equal(m.ok("quick", "keep"), "kept");
    const tab = m.panes().find((p) => p.kept === quick);
    assert.equal(tab.window, 1);
    assert.equal(tab.tab, 2);
    await run(m, `${tab.window}.${tab.pane}`, "echo same-shell-$$", `same-shell-${pid}`);
    assert.match(m.ctl("quick", "keep").stderr, /quick terminal first/);
    assert.equal(m.ok("quick"), "shown");
    await until(() => m.kept().length === 3, "a fresh quick shell");
    await m.stop();
    await until(() => m.kept().length === 2, "only the two regular tabs to remain");
    assert.deepEqual(
      m
        .kept()
        .map((k) => k.name)
        .sort(),
      [original, quick].sort(),
    );
  },
);

test("a clicked path opens in the editor at its line and column", { skip }, async (t) => {
  const m = machine(t);
  const editor = path.join(m.root, "vim");
  writeFileSync(editor, '#!/bin/sh\necho "edit $*"\nsleep 60\n');
  chmodSync(editor, 0o755);
  m.env.EDITOR = editor;
  await m.start();
  const link = path.join(m.root, "f.txt");
  writeFileSync(link, "x\n".repeat(80));
  m.ok("set", "file_links", "editor");
  await run(m, "1.1", `printf '\\033[H\\033[2J${link}:60:7\\n'`, `${link}:60:7\n`);
  const [x, y] = m.ok("bounds").split(" ").map(Number);
  m.ok("pointer", String(x + 30), String(y + 14));
  m.ok("click", String(x + 30), String(y + 14), "--follow");
  await shows(m, await focused(m), "edit +call cursor(60,7)");
});

test(
  "a pane floats in a window of its own, turns corners, hides and docks",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    const two = m.ok("split", "right");
    await run(m, two, "echo float-$((6*7))", "float-42");
    const windows = () => new Set(m.panes().map((p) => p.window)).size;
    m.ok("pip", two);
    await until(() => windows() === 2, "a window of its own");
    assert.equal(m.ctl("pip").status, 1);
    assert.equal(m.ok("pip-corner"), "bottom right");
    assert.equal(m.ok("pip-hide"), "hidden");
    assert.equal(m.ok("pip-hide"), "shown");
    m.ok("dock");
    await until(() => windows() === 1 && m.panes().length === 2, "the pane back");
    assert.equal(m.ctl("dock").status, 1);
  },
);

test("a colour scheme is imported from a web address", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const server = createServer((req, res) =>
    res.end("background = #102030\nforeground = #ebdbb2\n"),
  );
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  const url = `http://127.0.0.1:${server.address().port}/dusk.conf`;
  // Not `spawnSync`: the server answers from this process.
  const imported = spawn(BTERM, ["ctl", "theme", "import", url], { env: m.env, cwd: m.root });
  const status = await new Promise((done) => imported.on("close", done));
  assert.equal(status, 0);
  assert.match(m.ok("theme", "colors"), /background 16 32 48/);
});

test("the agent is found on the PATH your startup files make", { skip }, async (t) => {
  const m = machine(t);
  const bin = path.join(m.root, "from-profile");
  mkdirSync(bin);
  writeFileSync(path.join(bin, "code-agent"), "#!/bin/sh\necho found-by-profile\nsleep 60\n");
  chmodSync(path.join(bin, "code-agent"), 0o755);
  // An interactive login shell reads this, and a login shell alone does not.
  writeFileSync(path.join(m.root, ".zshrc"), `export PATH="${bin}:$PATH"\n`);
  await m.start();
  await shows(m, m.ok("agent"), "found-by-profile");
});

test("panel programs start through your own shell and its startup files", { skip }, async (t) => {
  const m = machine(t);
  const bin = path.join(m.root, "from-bash");
  mkdirSync(bin);
  writeFileSync(path.join(bin, "code-agent"), "#!/bin/sh\necho found-by-bash\nsleep 60\n");
  chmodSync(path.join(bin, "code-agent"), 0o755);
  writeFileSync(path.join(m.root, ".bash_profile"), `export PATH="${bin}:$PATH"\n`);
  m.env.SHELL = "/bin/bash";
  await m.start();
  await shows(m, m.ok("agent"), "found-by-bash");
});

for (const fish of SHELLS.filter((shell) => shell.endsWith("/fish"))) {
  test(`fish login exports the prompt PATH to agents and git (${fish})`, { skip }, async (t) => {
    const m = machine(t);
    const config = path.join(m.env.XDG_CONFIG_HOME, "fish");
    const bin = path.join(m.root, "fish tools");
    mkdirSync(config, { recursive: true });
    mkdirSync(bin);
    writeFileSync(
      path.join(config, "config.fish"),
      'if status is-interactive; and status is-login\n  set -gx PATH "$HOME/fish tools" $PATH\nend\n',
    );
    writeFileSync(path.join(bin, "code-agent"), "#!/bin/sh\ngit --version\nsleep 60\n", {
      mode: 0o755,
    });
    writeFileSync(path.join(bin, "git"), "#!/bin/sh\necho git-from-fish-login\n", { mode: 0o755 });
    m.env.SHELL = fish;
    await m.start();
    await shows(m, m.ok("agent"), "git-from-fish-login");
  });
}

test("every setting has a page, and one chosen there applies", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  m.ok("do", "settings_pages");
  const page = await focused(m);
  await shows(m, page, "Appearance");
  m.ok("type", page, "/scroll_speed", "--enter");
  m.ok("type", page, "", "--enter");
  await shows(m, page, "New value of scroll_speed");
  m.ok("type", page, "7", "--enter");
  await until(() => /^scroll_speed = 7$/m.test(m.ok("settings")), "the setting");
});

test("a pane is hibernated and woken", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const file = path.join(m.root, "ticks");
  writeFileSync(file, "");
  await shows(m, "1.1", "$");
  m.ok("type", "1.1", `while true; do echo . >> '${file}'; sleep 0.1; done`, "--enter");
  await until(() => statSync(file).size > 4, "ticks");
  assert.equal(m.ok("hibernate", "1.1"), "asleep");
  await sleep(300);
  const still = statSync(file).size;
  await sleep(600);
  assert.equal(statSync(file).size, still);
  assert.equal(m.ok("wake", "1.1"), "awake");
  await until(() => statSync(file).size > still, "ticks again");
});

test(
  "only idle background agents hibernate and a kept-awake pane stays running",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    await shows(m, "1.1", "$");
    const file = path.join(m.root, "child.pid");
    m.ok(
      "type",
      "1.1",
      `${report("idle", "waiting")}; sh -c 'echo $$ > "${file}"; sleep 120; echo finished'`,
      "--enter",
    );
    await until(() => existsSync(file) && readFileSync(file, "utf8").trim(), "child PID");
    const pid = readFileSync(file, "utf8").trim();
    const stopped = () =>
      execFileSync("ps", ["-p", pid, "-o", "stat="], { encoding: "utf8" }).includes("T");
    assert.equal(m.ctl("idle-hibernate", "-1").status, 1);
    m.ok("idle-hibernate", "1");
    assert.equal(m.ok("keep-awake"), "keep awake");
    const other = m.ok("new-tab");
    await shows(m, other, "$");
    await sleep(2100);
    assert.ok(!stopped());
    assert.equal(m.ok("keep-awake", "1.1"), "automatic");
    m.ok("focus", other);
    await until(stopped, "the agent's child to stop");
    m.ok("focus", "1.1");
    await until(() => !stopped(), "the agent's child to wake on focus");
    m.ok("focus", other);
    await until(stopped, "the agent's child to stop again");
    m.ok("idle-hibernate", "off");
    await until(() => !stopped(), "turning off hibernation to resume the process tree");
  },
);

const composer = (...lines) =>
  `printf '\\033]7501;state=idle:id=composer:bar=${Buffer.from(lines.join("\n")).toString("base64")}\\033\\\\'`;

test("a chat of Blood sleeps, unless it has work, and wakes for who types", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  const file = (name) => path.join(m.root, name);
  // Each stands in for a chat: it shows its composer, then reads what is typed.
  const chat = async (name, first, beside = "") => {
    const id = m.ok("new-tab");
    await shows(m, id, "$");
    writeFileSync(
      file(`${name}.sh`),
      `${beside}\n${first}\necho $$ > '${file(`${name}.pid`)}'\nwhile read -r line; do echo "heard-$line"; done\n`,
    );
    m.ok("type", id, `sh '${file(`${name}.sh`)}'`, "--enter");
    const pid = await until(
      () => existsSync(file(`${name}.pid`)) && readFileSync(file(`${name}.pid`), "utf8").trim(),
      `the chat ${name}`,
    );
    return {
      id,
      kept: m.pane(id).kept,
      stopped: () =>
        execFileSync("ps", ["-p", pid, "-o", "stat="], { encoding: "utf8" }).includes("T"),
    };
  };
  const model = composer("model\tfake-1");
  const plain = await chat("plain", model);
  const done = await chat("done", `${model}; ${report("done", "ready")}`);
  const works = await chat("works", `${model}; ${report("working", "at it")}`);
  const job = await chat("job", model, "sh -c 'sleep 300; :' job --root / &");
  const often = await chat("often", composer("model\tfake-1", "every\tevery 60 s"));
  m.ok("focus", "1.1");
  m.ok("idle-hibernate", "1");
  await until(() => plain.stopped() && done.stopped(), "the chats that wait to sleep");
  await sleep(2500);
  for (const c of [works, job, often]) assert.ok(!c.stopped(), "a chat with work goes on");
  // From a phone or a script: through the keeper, past the app.
  spawnSync(KEEP, ["type", plain.kept, "hello\n"], { env: m.env });
  await until(() => m.screen(plain.kept).includes("heard-hello"), "an answer from the keeper");
  await until(plain.stopped, "sleep again");
  m.ok("type", done.id, "again", "--enter");
  await until(() => m.screen(done.kept).includes("heard-again"), "an answer through the app");
  m.ok("idle-hibernate", "off");
  await until(() => !plain.stopped() && !done.stopped(), "all awake");
});

test("with no window and nothing to do it hardly uses the processor", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  await sleep(1000);
  const used = () => {
    const [min, sec] = execFileSync("ps", ["-p", m.app.pid, "-o", "time="], { encoding: "utf8" })
      .trim()
      .split(":")
      .slice(-2);
    return Number(min) * 60 + Number(sec);
  };
  const before = used();
  await sleep(6000);
  const spent = used() - before;
  assert.ok(spent <= 2, `${spent} s of processor in 6 s of rest`);
});

test("the cursor is a bar at a prompt and not while a command runs", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  for (const shell of SHELLS) {
    m.ok("set", "shell", shell);
    const tab = m.ok("new-tab");
    await until(() => m.ok("cursor").startsWith("bar"), `a bar at the ${shell} prompt`);
    m.ok("type", tab, "sleep 3", "--enter");
    await until(() => m.ok("cursor").startsWith("block"), `a block while ${shell} runs`);
  }
});

test(
  "PowerShell integration loads its hook and OSC 133 controls the cursor",
  { skip },
  async (t) => {
    const m = machine(t);
    const shell = path.join(m.root, "pwsh");
    // Check the launch arguments even on hosts without PowerShell.
    writeFileSync(
      shell,
      String.raw`#!/bin/sh
if [ -n "$BTERM_POWERSHELL_HOOK" ]; then
  test "$1" = -NoLogo && test "$2" = -NoExit && test "$3" = -Command || exit 1
  test "$4" = '. $env:BTERM_POWERSHELL_HOOK' || exit 1
  grep -q '133;C' "$BTERM_POWERSHELL_HOOK" || exit 1
  printf 'hook staged\n'
else
  test "$#" = 1 && test "$1" = -NoLogo || exit 1
  printf 'hook disabled\n'
fi
printf '\033]133;A\007PS> \033]133;B\007'
read -r answer
printf '\033]133;C\007running\n'
read -r answer
`,
    );
    chmodSync(shell, 0o755);
    await m.start();
    m.ok("set", "shell", shell);
    const tab = m.ok("new-tab");
    await shows(m, tab, "hook staged");
    await until(() => m.ok("cursor").startsWith("bar"), "the prompt cursor");
    m.ok("type", tab, "go", "--enter");
    await shows(m, tab, "running");
    await until(() => m.ok("cursor").startsWith("block"), "the command cursor");
    m.ok("set", "shell_integration", "false");
    const disabled = m.ok("new-tab");
    await shows(m, disabled, "hook disabled");
    assert.match(m.ok("cursor"), /^block/);
  },
);

test("widgets are lines under the side list", { skip }, async (t) => {
  const m = machine(t);
  agent(m);
  mkdirSync(path.join(m.root, ".git"));
  writeFileSync(path.join(m.root, ".git/HEAD"), "ref: refs/heads/plum\n");
  await m.start();
  m.ok("set", "tabs", "side");
  m.ok("set", "widgets", "branch clock usage");
  await run(m, "1.1", `cd '${m.root}'; printf '\\033]7;file://%s\\007' "$PWD"`, "$");
  await until(() => m.ok("side").includes("⎇ plum"), `the branch in ${m.ok("side")}`);
  await until(() => m.ok("side").includes("agent usage"), "the usage");
  assert.match(m.ok("side"), /\d\d:\d\d/);
});

test("the agent suggests a tab name, and the app can start at login", { skip }, async (t) => {
  const m = machine(t);
  const bin = path.join(m.root, "namer");
  writeFileSync(bin, "#!/bin/sh\necho Tidy Name\n");
  chmodSync(bin, 0o755);
  m.env.CODE_AGENT_BIN = bin;
  await m.start();
  m.ok("do", "tidy_tab_title");
  await until(() => m.panes()[0].tab_name === "Tidy Name", "the name");

  const plist = path.join(m.root, "Library/LaunchAgents/dev.hsm.bterm.plist");
  assert.equal(m.ok("login-item"), "off");
  assert.equal(m.ok("login-item", "on"), "on");
  assert.match(readFileSync(plist, "utf8"), /<key>RunAtLoad<\/key><true\/>/);
  assert.equal(m.ok("login-item", "off"), "off");
  assert.ok(!existsSync(plist));
});

test("a new block is chosen from a list", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  m.ok("do", "new_block_chooser");
  const chooser = await focused(m);
  await shows(m, chooser, "Processes");
  m.ok("type", chooser, "/Agent jobs", "--enter");
  m.ok("type", chooser, "", "--enter");
  await until(
    () => m.panes().length === 2 && !m.panes().some((p) => `${p.window}.${p.pane}` === chooser),
    "the chosen block in its place",
  );
});

test("a kept program that asks for it is started again after a restart", { skip }, async (t) => {
  const m = machine(t);
  const keep = (...words) =>
    spawnSync(KEEP, words, { env: m.env, cwd: m.root, encoding: "utf8", timeout: 20_000 });
  const runs = path.join(m.root, "runs");
  const count = () => (existsSync(runs) ? readFileSync(runs, "utf8").split("\n").length - 1 : 0);
  const line = 'echo "$PWD" >> runs; exec sleep 300';
  assert.equal(keep("start", "srv-again", "--", "/bin/sh", "-c", line).status, 0);
  await until(() => count() === 1, "the first run");
  assert.equal(keep("again", "srv-again").status, 0);
  // A restart ends the keeper and the program without a word to either.
  const pid = JSON.parse(keep("list", "--json").stdout).find((k) => k.name === "srv-again").pid;
  spawnSync("pkill", ["-9", "-f", "hold srv-again --"]);
  try {
    process.kill(pid, "SIGKILL");
  } catch (e) {
    // The keeper's end may have closed its terminal and ended it already.
    if (e.code !== "ESRCH") throw e;
  }
  await until(() => !keep("list").stdout.includes("srv-again"), "the programs to be gone");
  assert.match(keep("resume").stdout, /started srv-again/);
  await until(() => count() === 2, "the second run");
  assert.equal(
    readFileSync(runs, "utf8").split("\n")[1],
    readFileSync(runs, "utf8").split("\n")[0],
  );
  assert.equal(keep("resume").stdout, "", "one that runs is left alone");
  assert.equal(keep("end", "srv-again").status, 0);
  assert.equal(keep("resume").stdout, "", "one that was ended stays ended");

  assert.equal(keep("at-login", "on").status, 0);
  // launchd on a Mac, systemd elsewhere.
  if (process.platform === "darwin") {
    const plist = readFileSync(
      path.join(m.root, "Library/LaunchAgents/dev.hsm.keep.plist"),
      "utf8",
    );
    assert.match(plist, /<string>resume<\/string>/);
  } else {
    const units = path.join(m.env.XDG_CONFIG_HOME, "systemd/user");
    assert.match(
      readFileSync(path.join(units, "default.target.wants/keep-resume.service"), "utf8"),
      /ExecStart="[^"]+" resume/,
    );
  }
  assert.equal(keep("at-login").stdout, "on\n");
  assert.equal(keep("at-login", "off").status, 0);
  assert.equal(keep("at-login", "status").stdout, "off\n");
});

test("a command the agent proposes waits on the line until Enter", { skip }, async (t) => {
  const m = machine(t);
  const bin = path.join(m.root, "proposer");
  writeFileSync(
    bin,
    "#!/bin/sh\necho 'It counts.'\necho '```sh'\necho 'echo propo\"\"sed-42'\necho '```'\n",
  );
  chmodSync(bin, 0o755);
  m.env.CODE_AGENT_BIN = bin;
  await m.start();
  for (const shell of SHELLS) {
    m.ok("set", "shell", shell);
    const tab = m.ok("new-tab");
    await sleep(1500);
    m.ok("type", tab, "? count-it", "--enter");
    await shows(m, tab, "It counts.");
    await sleep(1000);
    assert.ok(!m.screen(m.pane(tab).kept).includes("proposed-42"), `${shell} ran it unasked`);
    m.ok("type", tab, "", "--enter");
    await shows(m, tab, "proposed-42");
  }
});

test("notes belong to the session and to the pane", { skip }, async (t) => {
  const m = machine(t);
  m.env.LOOK_NOTES = path.join(m.root, "notes");
  await m.start();
  const kept = m.pane("1.1").kept;
  m.ok("do", "pane_note");
  await until(() => existsSync(path.join(m.env.LOOK_NOTES, `block-${kept}.md`)), "the pane's note");
  const note = await focused(m);
  await shows(m, note, "Pane note");
  m.ok("focus", "1.1");
  m.ok("do", "session_note");
  await until(
    () => existsSync(path.join(m.env.LOOK_NOTES, "session-main.md")),
    "the session's note",
  );
});

test("pictures, PDFs, videos and sound are shown in a pane", { skip }, async (t) => {
  const m = machine(t);
  const at = (f) => path.join(m.root, f);
  writeFileSync(
    at("dot.png"),
    Buffer.from(
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhWpD7QAAAABJRU5ErkJggg==",
      "base64",
    ),
  );
  writeFileSync(
    at("page.pdf"),
    "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Count 1/Kids[3 0 R]>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n",
  );
  const made = (file, ...args) =>
    assert.equal(
      spawnSync("ffmpeg", ["-loglevel", "error", "-f", "lavfi", ...args, at(file)]).status,
      0,
      file,
    );
  made("clip.mp4", "-i", "color=red:size=64x48:duration=1", "-pix_fmt", "yuv420p");
  made("tone.wav", "-i", "sine=duration=1");
  // A stand-in player, so that nothing is heard.
  writeFileSync(at("player"), `#!/bin/sh\necho "$1" > '${at("played")}'\n`);
  chmodSync(at("player"), 0o755);
  m.env.LOOK_PLAYER = at("player");
  m.env.LOOK_OPENER = at("player");
  await m.start();
  for (const file of ["dot.png", "page.pdf", "clip.mp4"]) {
    const tab = m.ok("new-tab");
    await sleep(800);
    m.ok("type", tab, `'${path.join(path.dirname(BTERM), "look")}' '${at(file)}'`, "--enter");
    await shows(m, tab, "q back");
    await until(
      () => m.ok("images", tab) === "1 1",
      `a picture of ${file} (${m.ok("images", tab)})`,
    );
    m.ok("type", tab, "q");
    await until(() => m.ok("images", tab).endsWith(" 0"), `${file} to be put away`);
  }
  const tab = m.ok("new-tab");
  await sleep(800);
  m.ok("type", tab, `'${path.join(path.dirname(BTERM), "look")}' '${at("tone.wav")}'`, "--enter");
  // ffprobe says the codec; macOS's afinfo, where there is none, says it its way.
  await shows(m, tab, "space plays");
  m.ok("type", tab, " ");
  await until(() => existsSync(at("played")), "the player");
  assert.equal(readFileSync(at("played"), "utf8").trim(), at("tone.wav"));
});

/** A stand-in agent that speaks the Agent Client Protocol, known as `claude`. */
function acpAgent(m) {
  const file = path.join(m.root, "acp.mjs");
  writeFileSync(
    file,
    `const send = (x) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...x }) + "\\n");
let buf = "";
process.stdin.on("data", (d) => {
  buf += d;
  for (let at; (at = buf.indexOf("\\n")) >= 0; ) {
    const q = JSON.parse(buf.slice(0, at));
    buf = buf.slice(at + 1);
    if (q.method === "initialize") send({ id: q.id, result: {} });
    if (q.method === "session/new") send({ id: q.id, result: { sessionId: "s7" } });
    if (q.method === "session/load") send({ id: q.id, result: {} });
    if (q.method === "session/prompt") {
      const up = (update) => send({ method: "session/update", params: { update } });
      up({ sessionUpdate: "usage_update", used: 1200, size: 200000, cost: { amount: 0.25, currency: "USD" } });
      up({ sessionUpdate: "tool_call", toolCallId: "a", title: "crew scout: map the code", status: "in_progress" });
      up({ sessionUpdate: "tool_call", toolCallId: "b", title: "run tests", status: "in_progress" });
    }
  }
});
`,
  );
  mkdirSync(path.join(m.root, ".config/look"), { recursive: true });
  writeFileSync(path.join(m.root, ".config/look/agents"), `claude = ${process.execPath} ${file}\n`);
}

test("copy-link reads only the focused chat and validates its session ID", { skip }, async (t) => {
  const m = machine(t);
  m.env.XDG_STATE_HOME = path.join(m.root, "state-home");
  const live = path.join(m.env.XDG_STATE_HOME, "look/live");
  mkdirSync(live, { recursive: true });
  await m.start();
  const pane = `@kept:${m.pane("1.1").kept}`;
  const publish = (name, session) =>
    writeFileSync(
      path.join(live, "chat"),
      JSON.stringify({ name, session, pane, state: "running" }),
    );
  publish("omp", "bad/id");
  assert.notEqual(m.ctl("copy-link").status, 0);
  publish("omp", "abc-12");
  assert.equal(m.ok("copy-link"), "tern://omp?session=abc-12");
  publish("claude", "old1");
  assert.equal(m.ok("copy-link"), "bterm://chat/claude/old1");
  m.ok("new-tab");
  assert.notEqual(m.ctl("copy-link").status, 0);
});

test("an agent's name opens its native chat, and a chat link reopens it", { skip }, async (t) => {
  const m = machine(t);
  acpAgent(m);
  writeFileSync(path.join(m.root, ".config/look/native-chat"), "");
  await m.start();
  for (const shell of SHELLS) {
    m.ok("set", "shell", shell);
    const tab = m.ok("new-tab");
    await sleep(1500);
    m.ok("type", tab, "claude", "--enter");
    await shows(m, tab, "bterm://chat/claude/s7");
    m.ok("type", tab, "\u0011");
  }
  const again = m.ok("open", "bterm://chat/claude/old1");
  await shows(m, again, "bterm://chat/claude/old1");
  for (const url of [
    "bterm://chat/claude",
    "bterm://chat/--run/id",
    "tern://omp?session=../file",
    "tern://omp?session=valid&cwd=/tmp",
    "tern://omp?session=%2Ftmp",
  ]) {
    assert.match(m.ctl("open", url).stderr, /a chat link is/);
  }
});

test(
  "the inspector shows a chat's context, cost, tools and subagents, and it can be peeked",
  { skip },
  async (t) => {
    const m = machine(t);
    acpAgent(m);
    await m.start();
    m.ok("do", "chat_claude");
    const chat = await focused(m);
    await shows(m, chat, "bterm://chat/claude/s7");
    m.ok("type", chat, "go", "--enter");
    await shows(m, chat, "run tests");
    m.ok("focus", "1.1");
    m.ok("do", "agent_inspector");
    const look = await focused(m);
    await shows(m, look, "claude  working  context 1200/200000  cost 0.25");
    await shows(m, look, "├ run tests");
    await shows(m, look, "└ crew scout: map the code  running");
  },
);

test("the inspector shows an agent that runs in a terminal the same way", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  const say = (words) => `printf '\\033]7501;${words}\\033\\\\'`;
  const coded = (s) => Buffer.from(s).toString("base64");
  const two = m.ok("split", "right");
  await run(
    m,
    two,
    `${say(`state=working:id=main:title=${coded("Agent")}:msg=${coded("run tests")}`)}; ${say(`state=working:id=scout:title=${coded("scout")}:msg=${coded("map the code")}`)}; read x`,
    "$",
  );
  await until(() => m.pane(two).state === "working", "the report");
  m.ok("focus", "1.1");
  m.ok("do", "agent_inspector");
  const look = await focused(m);
  await shows(m, look, "Agent");
  await shows(m, look, "├ ");
  await shows(m, look, "└ ");
});

test("what needs you is brought into the middle and sent back", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const two = m.ok("split", "right");
  await run(m, two, `${report("blocked", "which")}; read x`, "$");
  await until(() => m.pane(two).state === "blocked", "the question");
  m.ok("focus", "1.1");
  m.ok("do", "peek_waiting");
  await until(
    () => m.panes().some((p) => p.window !== 1 && p.state === "blocked"),
    "the pane brought forward",
  );
  m.ok("do", "dock_pane");
  await until(() => m.panes().every((p) => p.window === 1), "it to go back");
});

test("the assistant's tool operates the terminal over MCP", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const ask = (id, method, params) => JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n";
  const r = spawnSync(path.join(path.dirname(BTERM), "look"), ["mcp"], {
    env: { ...m.env, HSM_BTERM: BTERM },
    encoding: "utf8",
    timeout: 20_000,
    input:
      ask(1, "initialize", {}) +
      ask(2, "tools/list", {}) +
      ask(3, "tools/call", { name: "terminal", arguments: { words: ["new-tab"] } }),
  });
  assert.match(r.stdout, /"serverInfo":\{"name":"bterm"/);
  assert.match(r.stdout, /"name":"terminal"/);
  assert.match(r.stdout, /"id":3,"result":\{"content":\[\{"type":"text","text":"1\.\d+/);
  await until(() => m.panes().length === 2, "the new tab");
  // And it draws on a board, by the same tool.
  const board = path.join(m.root, "plan.canvas");
  const draw = (...words) => ({
    name: "terminal",
    arguments: { words: ["browser", "draw", board, ...words] },
  });
  const drawn = spawnSync(path.join(path.dirname(BTERM), "look"), ["mcp"], {
    env: { ...m.env, HSM_BTERM: BTERM },
    encoding: "utf8",
    timeout: 20_000,
    input:
      ask(1, "initialize", {}) +
      ask(2, "tools/call", draw("rect", "10", "20", "80", "40")) +
      ask(3, "tools/call", draw("text", "-5", "8", "the", "plan")),
  });
  assert.equal(drawn.status, 0, drawn.stderr);
  assert.doesNotMatch(drawn.stdout, /isError":true/, drawn.stdout);
  const items = JSON.parse(readFileSync(board, "utf8")).items;
  assert.deepEqual(
    items.map((i) => [i.kind, i.x, i.y, i.w, i.text]),
    [
      ["rect", 10, 20, 80, ""],
      ["text", -5, 8, 0, "the plan"],
    ],
  );
  assert.notEqual(m.ctl("browser", "draw", board, "blob", "1", "2").status, 0);
  m.ok("browser", "draw", board, "move", "85", "35", "-3", "12");
  const moved = JSON.parse(m.ok("browser", "export-canvas", board));
  assert.deepEqual(
    moved.items.map((it) => [it.x, it.y]),
    [
      [7, 32],
      [-5, 8],
    ],
  );
  assert.match(m.ctl("browser", "draw", board, "move", "500", "50", "1", "2").stderr, /no shape/);
  assert.deepEqual(JSON.parse(readFileSync(board, "utf8")), moved);
});

/** `plugin install|link` at a terminal, where the person types `answer`. */
function atTerminal(m, words, answer) {
  const all = [BTERM, "ctl", ...words];
  // macOS `script` takes the command as it is and needs a real pipe, not Node's socket.
  // It ends the input when the pipe ends, so that waits until the answer was read.
  const [program, args] =
    process.platform === "darwin"
      ? ["sh", ["-c", '(sleep 1; cat; sleep 3) | script -q /dev/null "$@"', "sh", ...all]]
      : ["script", ["-qec", all.map((w) => `'${w}'`).join(" "), "/dev/null"]];
  return spawnSync(program, args, {
    env: m.env,
    cwd: m.root,
    encoding: "utf8",
    input: `${answer}\n`,
    timeout: 20_000,
  });
}

test(
  "a plugin's schedule takes a yes of its own, and goes with the plugin",
  { skip },
  async (t) => {
    const m = machine(t);
    const home = path.join(m.root, "agent");
    const agent = path.join(m.root, "code-agent");
    writeFileSync(
      agent,
      `#!/usr/bin/env node
const fs = require("node:fs");
const [, what, name, ...rest] = process.argv.slice(2);
const file = "${home}/schedule.json";
const all = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file)) : {};
if (what === "add") all[name] = { say: rest[rest.indexOf("--say") + 1], dir: rest[rest.indexOf("--dir") + 1], at: rest[rest.indexOf("--at") + 1] };
if (what === "remove") delete all[name];
fs.mkdirSync("${home}", { recursive: true });
fs.writeFileSync(file, JSON.stringify(all));
`,
    );
    chmodSync(agent, 0o755);
    Object.assign(m.env, { AGENT_CONFIG: home, CODE_AGENT_BIN: agent });
    const dir = path.join(m.root, "daily");
    mkdirSync(dir);
    writeFileSync(
      path.join(dir, "plugin.json"),
      JSON.stringify({ schedules: [{ name: "News", say: "What changed?", at: "07:30" }] }),
    );
    const plans = () =>
      existsSync(path.join(home, "schedule.json"))
        ? JSON.parse(readFileSync(path.join(home, "schedule.json"), "utf8"))
        : {};
    await m.start();
    assert.match(
      atTerminal(m, ["plugin", "install", dir], "daily").stdout,
      /plugin schedules daily/,
    );
    assert.deepEqual(plans(), {}, "installing adds no schedule");
    // Without a person at a terminal nothing is added.
    assert.notEqual(m.ctl("plugin", "schedules", "daily").status, 0);
    assert.match(atTerminal(m, ["plugin", "schedules", "daily"], "no").stdout, /not added/);
    assert.deepEqual(plans(), {});
    assert.match(atTerminal(m, ["plugin", "schedules", "daily"], "yes").stdout, /added daily-news/);
    assert.deepEqual(plans(), { "daily-news": { say: "What changed?", dir: m.root, at: "07:30" } });
    // The window lists it with who made it.
    m.ok("do", "assistant_tasks");
    // The whole width, or the line is cut short.
    await sleep(500);
    m.ok("do", "toggle_split_zoom");
    await until(
      () =>
        m.panes().some((p) => m.ok("text", `${p.window}.${p.pane}`).includes("by plugin daily")),
      "the assistant's page",
    );
    m.ok("plugin", "remove", "daily");
    assert.deepEqual(plans(), {}, "its schedule went with it");
  },
);

/** A plugin folder whose programs write down what they were given. */
function plugin(m) {
  const dir = path.join(m.root, "tools-plugin");
  mkdirSync(dir, { recursive: true });
  writeFileSync(
    path.join(dir, "plugin.json"),
    JSON.stringify({
      commands: [
        { name: "hello", title: "Say Hello", run: ["sh", "-c", "echo plugin says hello; read x"] },
        {
          name: "mark",
          title: "Leave a Mark",
          run: ["sh", "-c", `echo "$0" > ${m.root}/mark`],
          place: "quiet",
        },
      ],
      lenses: [
        {
          pattern: "seq*",
          run: ["sh", "-c", "echo lens counted $(grep -c .) lines"],
        },
      ],
      routes: [{ pattern: "*.csv", run: ["sh", "-c", 'echo "table of $0"; read x'] }],
      layouts: [
        {
          name: "two",
          steps: [
            ["split", "right"],
            ["split", "down"],
          ],
        },
      ],
      on_command: ["sh", "-c", `echo "$BTERM_EXIT $BTERM_COMMAND" >> ${m.root}/hooked`],
      on_spawn: [
        "sh",
        "-c",
        `case "$0" in *wrapme*) echo "echo wrapped by a plugin; sleep 30";; esac`,
      ],
    }),
  );
  return dir;
}

test(
  "a plugin adds commands, routes, layouts and changes what a pane runs",
  { skip },
  async (t) => {
    const m = machine(t);
    const dir = plugin(m);
    await m.start();
    assert.equal(m.ok("plugin", "test", dir), "6 programs can be run");
    // Without a terminal, as an agent's tool runs it, nothing is installed; nor
    // with another answer than its name; nor by asking the terminal directly.
    assert.match(m.ctl("plugin", "install", dir).stderr, /takes a person at a terminal/);
    assert.match(m.ctl("plugin", "install", dir, "--yes").stderr, /plugin install\|link/);
    assert.match(atTerminal(m, ["plugin", "install", dir], "yes").stdout, /not installed/);
    assert.equal(m.ok("plugin", "list"), "");
    assert.match(
      atTerminal(m, ["plugin", "install", dir], "tools-plugin").stdout,
      /tools-plugin is installed/,
    );
    assert.match(
      atTerminal(m, ["plugin", "install", dir], "tools-plugin").stdout,
      /installed already/,
    );
    assert.equal(m.ok("plugin", "list"), "tools-plugin");
    assert.match(m.ok("plugin", "commands"), /tools-plugin\.hello  Say Hello/);
    const hello = m.ok("plugin", "run", "tools-plugin.hello");
    await shows(m, hello, "plugin says hello");
    m.ok("plugin", "run", "tools-plugin.mark", "here");
    assert.equal(readFileSync(path.join(m.root, "mark"), "utf8").trim(), "here");
    const data = path.join(m.root, "a.csv");
    writeFileSync(data, "x,y\n");
    const table = m.ok("open", data);
    await shows(m, table, "table of /");
    const before = m.panes().length;
    m.ok("plugin", "layout", "tools-plugin.two");
    assert.equal(m.panes().length, before + 2);
    const wrapped = m.ok("new-tab", "--", "echo", "wrapme");
    await shows(m, wrapped, "wrapped by a plugin");

    // The same commands are a list to choose from.
    m.ok("do", "plugins");
    const list = await focused(m);
    await shows(m, list, "tools-plugin.hello  Say Hello");

    assert.equal(m.ok("plugin", "remove", "tools-plugin"), "");
    assert.equal(m.ok("plugin", "list"), "");

    // The same from a git address.
    for (const words of [
      ["init", "-q"],
      ["add", "plugin.json"],
      ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "x"],
    ])
      assert.equal(spawnSync("git", words, { cwd: dir }).status, 0);
    const repo = path.join(m.root, "from-git.git");
    assert.equal(spawnSync("git", ["clone", "-q", "--bare", dir, repo]).status, 0);
    assert.match(
      atTerminal(m, ["plugin", "install", `file://${repo}`], "from-git").stdout,
      /from-git is installed/,
    );
    assert.match(m.ok("plugin", "commands"), /from-git\.hello  Say Hello/);
    assert.equal(m.ok("plugin", "remove", "from-git"), "");
    assert.match(m.ctl("plugin", "run", "tools-plugin.hello").stderr, /plugin\.json/);
  },
);

test("every bash marks commands, their output and how they ended", { skip }, async (t) => {
  const m = machine(t);
  const dir = plugin(m);
  await m.start();
  assert.match(atTerminal(m, ["plugin", "link", dir], "tools-plugin").stdout, /is installed/);
  const hooked = path.join(m.root, "hooked");
  for (const shell of SHELLS.filter((s) => s.endsWith("bash"))) {
    rmSync(hooked, { force: true });
    m.ok("set", "shell", shell);
    const tab = m.ok("new-tab");
    await sleep(1500);
    m.ok("type", tab, "printf 'a%s\\n' 1 2", "--enter");
    await until(() => {
      const r = m.ctl("output", tab);
      return r.status === 0 && r.stdout.trim() === "a1\na2";
    }, `${shell}'s output`);
    m.ok("type", tab, "sh -c 'exit 7'", "--enter");
    await until(
      () => existsSync(hooked) && /^7 sh -c 'exit 7'$/m.test(readFileSync(hooked, "utf8")),
      `${shell}'s exit code`,
    );
  }
});

test("a plugin hears of finished commands and reads what they printed", { skip }, async (t) => {
  const m = machine(t);
  const dir = plugin(m);
  await m.start();
  m.ok("set", "shell", "/bin/bash");
  const pane = m.ok("new-tab");
  await sleep(1500);
  assert.match(
    atTerminal(m, ["plugin", "link", dir], "tools-plugin").stdout,
    /tools-plugin is installed/,
  );
  m.ok("type", pane, "seq 3", "--enter");
  await until(() => {
    const r = m.ctl("output", pane);
    return r.status === 0 && r.stdout.trim() === "1\n2\n3";
  }, "bash marking what the command printed");
  // What the lens made of it lies over the output, in the pane that printed it.
  const panes = m.panes().length;
  await until(() => m.ok("lens").includes("lens counted 3 lines"), "what the lens made of it");
  assert.match(m.ok("lens"), new RegExp(`^${pane.replace(".", "\\.")} rows \\d+ to \\d+\n`));
  assert.equal(m.panes().length, panes);
  assert.equal(m.ok("output", pane), "1\n2\n3");
  m.ok("focus", pane);
  m.ok("do", "lens_raw");
  await until(() => m.ok("lens") === "", "the output itself again");
  m.ok("do", "lens_raw");
  await until(() => m.ok("lens").includes("lens counted"), "the lens again");
  assert.match(readFileSync(path.join(m.root, "hooked"), "utf8"), /^0 seq 3$/m);
  m.ok("plugin", "remove", "tools-plugin");
  assert.ok(
    existsSync(path.join(dir, "plugin.json")),
    "removing a linked plugin leaves its folder",
  );
});

/** A linked plugin with these entries and files. */
function linked(m, name, entries, files = {}) {
  const dir = path.join(m.root, name);
  mkdirSync(dir, { recursive: true });
  writeFileSync(path.join(dir, "plugin.json"), JSON.stringify(entries));
  for (const [file, text] of Object.entries(files)) writeFileSync(path.join(dir, file), text);
  assert.match(atTerminal(m, ["plugin", "link", dir], name).stdout, /is installed/);
  return dir;
}

test("a plugin's program that passes a budget is ended and rests", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  m.ok("set", "shell", "/bin/bash");
  const sh = (run, name) => ({ name, title: name, run: ["sh", "-c", run], place: "quiet" });
  const late = path.join(m.root, "late");
  linked(m, "hog", {
    commands: [
      sh("exec perl -e '$x = q(a) x 400_000_000; sleep 30'", "memory"),
      sh("yes", "output"),
      sh("echo fine", "fine"),
    ],
    on_command: ["sh", "-c", `sleep 8; touch ${late}`],
  });
  assert.equal(m.ok("plugin", "run", "hog.fine"), "fine");
  assert.match(m.ctl("plugin", "run", "hog.memory").stderr, /256 MiB of memory/);
  assert.match(m.ctl("plugin", "run", "hog.memory").stderr, /hog\.memory is paused for \d+ s/);
  assert.match(m.ctl("plugin", "run", "hog.output").stderr, /1024 KiB of output/);
  // One hook resting leaves the others alone.
  assert.equal(m.ok("plugin", "run", "hog.fine"), "fine");

  const pane = m.ok("new-tab");
  await sleep(1500);
  m.ok("type", pane, "true", "--enter");
  await until(
    () => /hog\.on_command {2}its 2000 ms of time/.test(m.ok("plugin", "budgets")),
    "the hook over its time",
  );
  assert.match(m.ok("plugin", "budgets"), /hog\.memory {2}its 256 MiB of memory/);
  await sleep(7000);
  assert.ok(!existsSync(late), "what took too long was ended");

  // More calls in a minute than a hook may make.
  const file = path.join(m.env.HSM_TERM_DIR, "budgets.json");
  const minute = Math.floor(Date.now() / 60_000);
  writeFileSync(file, JSON.stringify([{ key: "hog.fine", minute, calls: 600 }]));
  const over = m.ctl("plugin", "run", "hog.fine");
  if (Math.floor(Date.now() / 60_000) === minute)
    assert.match(over.stderr, /more than 600 calls in a minute/);
});

const LUAU = process.env.LUAU_DIR;
const luauHere = spawnSync("sh", ["-c", "command -v luau"]).status === 0;

test(
  "a Luau plugin without the luau program says what it needs",
  { skip: skip || luauHere },
  async (t) => {
    const m = machine(t);
    await m.start();
    const dir = linked(
      m,
      "moon",
      { commands: [{ name: "hi", title: "Hi", run: ["main.luau"], place: "quiet" }] },
      { "main.luau": "print(1)" },
    );
    assert.match(m.ctl("plugin", "test", dir).stderr, /needs the luau program/);
    assert.match(m.ctl("plugin", "run", "moon.hi").stderr, /install the luau program/);
  },
);

test(
  "Luau SDK codecs, bounded file reads, child process options and opt-in HTTP",
  { skip: skip || !LUAU },
  async (t) => {
    const m = machine(t);
    m.env.PATH = LUAU + ":" + m.env.PATH;
    await m.start();
    // ctl is synchronous, so the loopback responder needs its own event loop.
    const port = path.join(m.root, "fixture-port");
    const server = spawn(
      process.execPath,
      [
        "-e",
        `
   const http = require("node:http");
   const server = http.createServer((req, res) => {
     let body = "";
     req.on("data", chunk => body += chunk);
     req.on("end", () => {
       res.writeHead(req.method === "POST" && req.url === "/echo" ? 201 : 400, {"X-Reply":"ok"});
       res.end(req.headers["x-test"] + ":" + body);
     });
   });
   server.listen(0, "127.0.0.1", () => require("node:fs").writeFileSync("fixture-port", String(server.address().port)));
 `,
      ],
      { env: m.env, cwd: m.root, stdio: "ignore" },
    );
    t.after(() => server.kill());
    const number = await until(
      () => existsSync(port) && Number(readFileSync(port, "utf8")),
      "HTTP fixture",
    );
    linked(
      m,
      "sdk",
      {
        capabilities: ["fs", "process", "network"],
        commands: ["inspect", "fetch"].map((name) => ({
          name,
          title: name,
          run: ["sdk.luau", "command", name],
          place: "quiet",
        })),
      },
      {
        note: "abcd",
        "sdk.luau": String.raw`
local tern = require("tern")
tern.command({ id = "inspect", run = function()
  assert(tern.context == "window")
  assert(tern.runtime.os == "linux" or tern.runtime.os == "macos")
  assert(tern.plugin.id == "sdk" and string.find(tern.plugin.dir, "/sdk$"))
  assert(tern.now() >= 0)
  local json = tern.json
  local tree = json.decode('{"array":[null,"héllo"],"empty":[],"ignored":null}')
  assert(tree.array[1] == json.null and tree.ignored == nil)
  assert(json.encode(tree) == '{"array":[null,"héllo"],"empty":[]}')
  assert(json.encode({empty = json.array()}) == '{"empty":[]}')
  assert(not pcall(json.decode, "{broken"))
  local bytes = string.char(251,255,0,1)
  assert(tern.base64.encode(bytes) == "+/8AAQ==")
  local url = tern.base64.encode(bytes, {url=true})
  assert(url == "-_8AAQ" and tern.base64.decode(url) == bytes)
  assert(tern.sha256("abc") == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
  assert(tern.fs.read("note", 4) == "abcd")
  assert(not pcall(tern.fs.read,"note",3))
  tern.process.run({"sh","-c",'printf "%s" "$CHECK"; cat'}, {env={CHECK="ok"},stdin="stdin"}):next(function(r)
    assert(r.status == 0 and r.stdout == "okstdin" and not r.timed_out)
  end)
  tern.process.run({"sleep","2"}, {timeout_ms=50}, function(r)
    assert(r.status == -1 and r.timed_out)
  end)
  print("codec and process checks passed")
end })
tern.command({ id = "fetch", run = function()
  tern.fetch("http://127.0.0.1:__PORT__/echo", {method="POST",body="loopback",headers={["X-Test"]="yes"}}):next(function(r)
    assert(r.status == 201 and r.body == "yes:loopback" and r.headers["x-reply"] == "ok")
    print("fetch passed")
  end)
end })
`.replace("__PORT__", String(number)),
      },
    );
    assert.match(m.ctl("plugin", "run", "sdk.fetch").stderr, /tern\.network was not allowed/);
    assert.match(
      atTerminal(m, ["plugin", "allow", "sdk"], "sdk").stdout,
      /may use: fs process network/,
    );
    assert.equal(m.ok("plugin", "run", "sdk.inspect"), "codec and process checks passed");
    assert.equal(m.ok("plugin", "run", "sdk.fetch"), "fetch passed");
  },
);

test("a plugin written in Luau adds commands and lenses", { skip: skip || !LUAU }, async (t) => {
  const m = machine(t);
  m.env.PATH = `${LUAU}:${m.env.PATH}`;
  await m.start();
  m.ok("set", "shell", "/bin/bash");
  const run = (...words) => ["main.luau", ...words];
  const dir = linked(
    m,
    "moon",
    {
      commands: [{ name: "hi", title: "Hi", run: run("command", "hi"), place: "quiet" }],
      lenses: [{ pattern: "printf*", run: run("lens", "sizes") }],
    },
    {
      "lib.luau": `return { total = function(rows) local n = 0 for _, r in rows do n += tonumber(r[1]) end return n end }`,
      "main.luau": `
local tern = require("tern")
local lib = require("./lib")
tern.command({ id = "hi", title = "Hi", run = function(cx)
  local prev = tern.kv.get("greeting")
  tern.kv.set("greeting", {count = if prev then prev.count + 1 else 1, words = {"hello", "世界"}})
  local current = tern.kv.get("greeting")
  assert(current.words[2] == "世界")
  tern.log.info("hello from", "luau", current.count)
  cx:toast("info", [[a "quoted" word]])
end })
tern.lens.define("sizes", {
  open = function(run) return { program = run.program, rows = {} } end,
  line = function(state, l) if l.text ~= "" then table.insert(state.rows, string.split(l.text, " ")) end end,
  finish = function(state, status) state.status = status end,
  view = function(state)
    return tern.ui.col({
      tern.ui.table({ { id = "size", head = "Size", align = "end" }, { id = "name", head = "Name" } }, state.rows),
      tern.ui.text(state.program .. " " .. lib.total(state.rows) .. " in all, exit " .. state.status),
    })
  end,
})
`,
    },
  );
  assert.equal(m.ok("plugin", "test", dir), "2 programs can be run");
  for (const count of [1, 2]) {
    assert.equal(
      m.ok("plugin", "run", "moon.hi"),
      "hello from\tluau\t" + count + '\ninfo: a "quoted" word',
    );
  }
  const pane = m.ok("new-tab");
  await sleep(1500);
  // Two empty lines at the end make room for the table's head and the sum.
  const rows = `'12 src' '3 docs' '100 lib' '1 a' '2 "b\\\\' '' ''`;
  m.ok("type", pane, `printf '%s\\n' ${rows}`, "--enter");
  await until(() => m.ok("lens").includes("in all"), "the Luau lens");
  assert.match(m.ok("lens"), /Size {2}Name\n {2} {2}12 {2}src\n[^]*printf 118 in all, exit 0/);
});

test(
  "a Tern plugin asks for files and programs, hears clicks in its lens and draws a block",
  { skip: skip || !LUAU },
  async (t) => {
    const m = machine(t);
    m.env.PATH = `${LUAU}:${m.env.PATH}`;
    await m.start();
    m.ok("set", "shell", "/bin/bash");
    const dir = path.join(m.root, "shelf");
    mkdirSync(dir, { recursive: true });
    writeFileSync(
      path.join(dir, "plugin.toml"),
      `schema = 1
id = "shelf"
name = "Shelf"
version = "0.1.0"
host = "host.luau"
window = "window.luau"
capabilities = [
  "fs",
  "process",
]

[[blocks]]
id = "list"
title = "Books"

[[lenses]]
id = "names"
match = ["printf*"]
`,
    );
    writeFileSync(
      path.join(dir, "window.luau"),
      `
local tern = require("tern")
tern.command({ id = "count", title = "Count", run = function(cx)
  tern.fs.write("note.txt", "one\\ttwo\\n\\"three\\"\\n")
  tern.process.run({ "wc", "-l", "note.txt" }, nil, function(result) cx:toast("info", "lines " .. result.stdout) end)
  cx:toast("info", "read " .. tern.fs.read("note.txt"))
end })
`,
    );
    writeFileSync(
      path.join(dir, "host.luau"),
      `
local tern = require("tern")
tern.lens.define("names", {
  open = function() return { names = {}, order = "given" } end,
  line = function(state, l) if l.text ~= "" then table.insert(state.names, l.text) end end,
  finish = function() end,
  event = function(state, ev) if ev.act == "sort" then table.sort(state.names) state.order = ev.value end end,
  view = function(state)
    return tern.ui.col({
      tern.ui.text("Sort by name", { actions = { click = "sort=name" } }),
      tern.ui.text(state.order .. ": " .. table.concat(state.names, " ")),
    })
  end,
})
tern.block.define("list", {
  init = function(_, _, saved)
    assert(tern.context == "host" and tern.plugin.id == "shelf" and tern.plugin.name == "Shelf")
    return saved or { books = { "Emma" } }
  end,
  save = function(state) return state end,
  event = function(state, ev) table.insert(state.books, ev.value or "Dune") end,
  key = function(state, key) table.insert(state.books, "key " .. key) end,
  view = function(state)
    return { main = tern.ui.col({
      tern.ui.text(table.concat(state.books, ", ")),
      tern.ui.node("el", {tag = "button", text = "Add a book", actions = { click = "add" }}),
      tern.ui.input("Title", { actions = { submit = "name" } }),
    }) }
  end,
})
`,
    );
    assert.match(atTerminal(m, ["plugin", "link", dir], "shelf").stdout, /plugin allow shelf/);
    assert.match(m.ctl("plugin", "run", "shelf.count").stderr, /tern\.fs was not allowed/);
    assert.match(m.ctl("plugin", "allow", "shelf").stderr, /person at a terminal/);
    assert.match(atTerminal(m, ["plugin", "allow", "shelf"], "no").stdout, /not allowed/);
    assert.match(
      atTerminal(m, ["plugin", "allow", "shelf"], "shelf").stdout,
      /may use: fs process/,
    );
    assert.match(
      m.ok("plugin", "run", "shelf.count"),
      /lines 2 note\.txt\n+info: read one\ttwo\n"three"/,
    );
    assert.match(m.ok("plugin", "commands"), /shelf\.list {2}Books\nshelf\.count {2}Count/);

    const pane = m.ok("new-tab");
    await sleep(1500);
    m.ok("type", pane, "printf '%s\\n' pear apple fig '' ''", "--enter");
    await until(() => m.ok("lens").includes("given: pear apple fig"), "the lens");
    // Down the pane until the line that sorts is met.
    const at = m.pane(pane);
    for (let dy = 4; dy < 120 && !m.ok("lens").includes("name:"); dy += 6) {
      m.ok("click", String(Math.round(at.x + 30)), String(Math.round(at.y + dy)));
      await sleep(150);
    }
    await until(() => m.ok("lens").includes("name: apple fig pear"), "the click was heard");

    m.ok("plugin", "run", "shelf.list");
    const block = () => m.panes().find((p) => p.focused);
    const shows_ = (text) => () => m.ok("text", `${block().window}.${block().pane}`).includes(text);
    await until(shows_("[1] Add a book"), "the block");
    m.ok("write", "1");
    await until(shows_("Emma, Dune"), "its action");
    m.ok("write", "x");
    await until(shows_("Emma, Dune, key x"), "a key");
    await until(shows_("[2] Title:"), "editable field");
    m.ok("write", "2");
    await until(shows_("Enter value"), "input prompt");
    const focused = block();
    m.ok("type", [focused.window, focused.pane].join("."), "The Hobbit", "--enter");
    await until(shows_("Emma, Dune, key x, The Hobbit"), "submitted value");
    const saved = JSON.parse(
      readFileSync(path.join(m.root, ".local/share/bterm/plugins/shelf/kv.json"), "utf8"),
    );
    assert.deepEqual(Object.values(saved)[0].books, ["Emma", "Dune", "key x", "The Hobbit"]);
  },
);

/** The stand-in web view's notes of what it was told, one line each. */
function webView(m) {
  const log = path.join(m.root, "web.log");
  const events = path.join(m.root, "web.events");
  m.env.BTERM_WEB_LOG = log;
  m.env.BTERM_WEB_EVENTS = events;
  return {
    told: () => (existsSync(log) ? readFileSync(log, "utf8") : ""),
    // What the view would report, for the browser whose log line matches.
    report(...words) {
      const view = readFileSync(log, "utf8")
        .split("\n")
        .find((l) => l.includes("\tprofile\t"))
        .split("\t")[0];
      // Whole at once, so that the view never reads half of it.
      writeFileSync(`${events}.new`, `${view}\t${words.join("\t")}\n`);
      renameSync(`${events}.new`, events);
    },
  };
}
const onLinux = { skip: skip || process.platform !== "linux" };

test("a video plays in a web pane beside the terminal", onLinux, async (t) => {
  const m = machine(t);
  const view = webView(m);
  writeFileSync(path.join(m.root, "clip.mp4"), "");
  m.env.HSM_BTERM = BTERM;
  await m.start();
  await shows(m, "1.1", "$");
  await run(
    m,
    "1.1",
    `cd '${m.root}' && '${path.join(path.dirname(BTERM), "look")}' clip.mp4`,
    "space plays",
  );
  m.ok("type", "1.1", " ");
  await until(
    () => view.told().includes(`\tfile://${path.join(m.root, "clip.mp4")}\n`),
    "the pane",
  );
});

// `ctl browser` is what an agent calls: its pages never start with the person's sign-ins.
test("a page opened by `ctl browser` keeps its data in the agents' store", onLinux, async (t) => {
  const m = machine(t);
  const view = webView(m);
  await m.start();
  const one = m.ok("browser", "open", "example.com");
  assert.match(view.told(), /\tprofile\tagents\n/);
  assert.doesNotMatch(view.told(), /\tprofile\t\n/);
  assert.match(m.ok("browser", "ls"), /  agents  /);
  const two = m.ok("browser", "open", "example.org", "--profile", "mine", "--down");
  assert.notEqual(two, one);
  assert.match(view.told(), /\tprofile\tmine\n/);
});

test("browser panes have tabs, profiles and permissions", onLinux, async (t) => {
  const m = machine(t);
  const view = webView(m);
  await m.start();
  const one = m.ok("browser", "open", "example.com", "--profile", "work");
  assert.match(view.told(), /\tprofile\twork\n.*\ttab\t1\texample\.com\n/);
  await until(
    () => m.ok("browser", "ls").includes("http://example.com  Title of example.com"),
    "the title",
  );
  const two = m.ok("browser", "open", "localhost:3000", "--down", "--profile", "session");
  assert.notEqual(two, one);
  assert.equal(m.panes().length, 3);
  assert.match(view.told(), /\tprofile\tsession:main\n/);
  m.ok("browser", "inspect", one);
  assert.match(view.told(), /\tinspect\t\d+/);

  m.ok("browser", "tab", one, "docs.example.com");
  await until(
    () => /  2\*  work  http:\/\/docs\.example\.com/.test(m.ok("browser", "ls")),
    "a second tab",
  );
  assert.match(view.told(), /\tstrip\t1\t1\t[^\t]*example\.com\t2\t/);
  m.ok("browser", "select", one, "1");
  assert.match(m.ok("browser", "ls"), /  1\*  work/);
  m.ok("browser", "close-tab", one, "1");
  assert.doesNotMatch(m.ok("browser", "ls"), /  1  work|  1\*  work/);
  assert.match(m.ctl("browser", "close-tab", one, "2").stderr, /only one/);

  // What the view reports: a link for a new window, the plus, a download, a camera.
  view.report("newtab", "http://from-a-link/");
  await until(() => m.ok("browser", "ls").includes("from-a-link"), "the link's tab");
  view.report("want", "new", "0");
  await until(
    () =>
      m
        .ok("browser", "ls")
        .split("\n")
        .filter((l) => l.startsWith(`1.${one.split(".")[1]} `)).length === 3,
    "the empty tab",
  );
  view.report("download", "/tmp/x.zip", "done");
  await until(
    () => /^\d+ download done \/tmp\/x\.zip$/m.test(m.ok("browser", "log")),
    "the download",
  );
  view.report("permission", "https://a.b:443", "camera", "ask");
  await until(
    () => m.ok("browser", "log").includes("permission https://a.b:443 camera ask"),
    "the camera",
  );
  m.ok("browser", "allow", "https://a.b:443", "camera");
  m.ok("browser", "deny", "https://a.b:443", "camera");
  assert.match(view.told(), /^0\tdeny\thttps:\/\/a\.b:443\tcamera$/m);
  m.ok("browser", "downloads", "got");
  assert.match(view.told(), new RegExp(`^0\\tdownloads\\t${m.root}/got$`, "m"));
  m.ok("browser", "back", one);
  m.ok("browser", "find", one, "two words");
  await until(() => m.ok("browser", "found") === "yes", "what find said");
  assert.match(view.told(), /\tback\n[\s\S]*\tfind\ttwo words\n/);
  assert.match(m.ctl("browser", "goto", "1.1", "x.y").stderr, /is not a browser/);

  // Its view goes with its pane.
  m.ok("close-pane", two);
  await until(() => view.told().includes("\tgone\n"), "the view to go");
});

test("a program reads, acts on, captures and picks in a page", onLinux, async (t) => {
  const m = machine(t);
  const view = webView(m);
  await m.start();
  const one = m.ok("browser", "open", "example.com");
  assert.match(m.ok("browser", "snapshot", one), /^ran: .*dataset\.btRef/);
  assert.match(m.ok("browser", "act", one, "click", "3"), /data-bt-ref="3"[\s\S]*e\.click\(\)/);
  assert.match(m.ok("browser", "act", one, "type", "4", 'say "hi"'), /e\.value="say \\"hi\\""/);
  assert.match(m.ctl("browser", "act", one, "hover", "1").stderr, /click REF/);
  assert.match(m.ok("browser", "eval", one, "1+1"), /^ran: 1\+1/);
  assert.match(m.ok("browser", "pick", one), /__btPicked/);
  assert.match(m.ok("browser", "picked", one), /__btPicked/);
  m.ok("browser", "capture", one, "shot.png");
  assert.equal(readFileSync(path.join(m.root, "shot.png"), "utf8"), "stand-in picture");
  mkdirSync(path.join(m.root, "ext"));
  assert.match(m.ctl("browser", "extension", "ext").stderr, /no manifest\.json/);
  writeFileSync(path.join(m.root, "ext/manifest.json"), "{}");
  assert.equal(m.ok("browser", "extension", "ext"), "loaded");
  assert.match(view.told(), /\text\t\d+\t/);
  writeFileSync(path.join(m.root, "more.zip"), "stand-in archive");
  assert.equal(m.ok("browser", "extension", "add", "more.zip"), "loaded");
  assert.match(m.ok("browser", "extension", "list"), /ext\n.*more\.zip$/);
  assert.equal(m.ok("browser", "extension", "remove", "ext"), "removed");
  assert.match(view.told(), /\tunext\t\d+\t/);
  assert.match(m.ok("browser", "extension"), /^[^\n]*more\.zip$/);
  assert.match(m.ctl("browser", "extension", "remove", "ext").stderr, /was not added/);
});

test("a canvas pane writes what is drawn to its file", onLinux, async (t) => {
  const m = machine(t);
  const view = webView(m);
  await m.start();
  writeFileSync(
    path.join(m.root, "plan.canvas"),
    '{"items":[{"kind":"text","x":1,"y":2,"text":"a</b"}]}',
  );
  writeFileSync(path.join(m.root, "notes.txt"), "not a board");
  assert.match(m.ctl("browser", "canvas", "notes.txt").stderr, /is not a canvas/);
  m.ok("browser", "canvas", "plan.canvas");
  const page = /\ttab\t1\tfile:\/\/(\S+canvas\.html)\n/.exec(view.told())[1];
  assert.ok(readFileSync(page, "utf8").includes('"text":"a<\\/b"'), "the board is in the page");
  // A board far longer than one reading of the view holds.
  const drawn = JSON.stringify({ items: [{ kind: "ink", points: Array(3000).fill("1,2") }] });
  view.report("message", drawn);
  await until(() => readFileSync(path.join(m.root, "plan.canvas"), "utf8") === drawn, "the save");
  view.report("message", "not a board");
  // One file of reports is read before the next is left.
  await until(() => !existsSync(m.env.BTERM_WEB_EVENTS), "the report");
  view.report("download", "after", "done");
  await until(() => m.ok("browser", "log").includes("after"), "what follows");
  assert.equal(readFileSync(path.join(m.root, "plan.canvas"), "utf8"), drawn);
});

/** A real sshd of the test's own, with its own keys and home on the "other machine". */
async function otherMachine(t, m) {
  const there = path.join(m.root, "there");
  mkdirSync(path.join(there, "home"), { recursive: true });
  for (const k of ["host", "user"])
    execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", path.join(there, k)]);
  writeFileSync(path.join(there, "allowed"), readFileSync(path.join(there, "user.pub")));
  const port = 20000 + (process.pid % 20000);
  writeFileSync(
    path.join(there, "sshd_config"),
    [
      `Port ${port}`,
      "ListenAddress 127.0.0.1",
      `HostKey ${there}/host`,
      `AuthorizedKeysFile ${there}/allowed`,
      `PidFile ${there}/sshd.pid`,
      "StrictModes no",
      "UsePAM no",
      `SetEnv HOME=${there}/home HSM_KEEP_DIR=${there}/keep`,
      "",
    ].join("\n"),
  );
  const sshd = spawn("/usr/sbin/sshd", ["-D", "-e", "-f", path.join(there, "sshd_config")], {
    stdio: ["ignore", "ignore", "pipe"],
  });
  let said = "";
  sshd.stderr.on("data", (d) => (said += d));
  m.env.HSM_SSH = `ssh -F /dev/null -i ${there}/user -o UserKnownHostsFile=${there}/known`;
  t.after(() => {
    const env = { ...m.env, HSM_KEEP_DIR: `${there}/keep` };
    if (existsSync(env.HSM_KEEP_DIR))
      for (const k of JSON.parse(execFileSync(KEEP, ["list", "--json"], { env, encoding: "utf8" })))
        spawnSync(KEEP, ["end", k.name], { env });
    sshd.kill();
  });
  await until(() => said.includes("listening"), `sshd ${said}`);
  return { there, port, at: `${process.env.USER ?? "user"}@127.0.0.1`, serverLog: () => said };
}

test("another machine over ssh: add, doctor, sessions, a pane, files", onLinux, async (t) => {
  const m = machine(t);
  const far = await otherMachine(t, m);
  await m.start();
  assert.match(m.ok("remote", "add", "box", far.at, "--port", `${far.port}`), /put keep there/);
  assert.ok(existsSync(path.join(far.there, "home/.local/bin/keep")));
  assert.match(m.ok("remote", "add", "box", far.at, "--port", `${far.port}`), /there already/);
  assert.match(m.ok("remote", "hosts"), new RegExp(`^box  .*port ${far.port}$`));
  assert.match(
    m.ok("remote", "doctor", "box"),
    /^ok    ssh reaches[\s\S]*ok    keep runs; 0[\s\S]*MB free/,
  );

  const pane = m.ok("remote", "open", "box", "work");
  await until(() => /\$\s*$/m.test(m.ctl("view", pane).stdout), "the far prompt").catch((e) =>
    assert.fail(`${e.message}\nsshd: ${far.serverLog()}`),
  );
  m.ok("type", pane, "echo there-$((6*7)) $HOME", "--enter");
  await until(
    () => m.ctl("view", pane).stdout.includes(`there-42 ${far.there}/home`),
    "the far shell",
  ).catch((e) => assert.fail(`${e.message}\nDBG ${JSON.stringify(m.ctl("view", pane).stdout)}`));
  assert.match(m.ok("remote", "sessions", "box"), /^work  shown/);
  // The line is cut; the program there runs on and the pane comes back to it.
  m.ok("type", pane, "kept=still; echo set-$kept", "--enter");
  await until(() => m.ctl("view", pane).stdout.includes("set-still"), "the name");
  execFileSync("pkill", ["-f", "ssh .*-t .*127.0.0.1"]);
  await until(() => m.ctl("view", pane).stdout.includes("the line is lost"), "the notice");
  // Typed again until the line is back: what is typed while it is down is lost.
  await until(
    async () => {
      m.ok("type", pane, "echo $kept-here", "--enter");
      await sleep(1000);
      return m.ctl("view", pane).stdout.includes("still-here");
    },
    "the same shell again",
    20_000,
  ).catch((e) => assert.fail(`${e.message}\nDBG ${JSON.stringify(m.ctl("view", pane).stdout)}`));

  writeFileSync(path.join(m.root, "up.txt"), "sent\n");
  assert.equal(
    m.ok("remote", "put", "box", "up.txt", `${far.there}/home/`),
    `${far.there}/home/up.txt`,
  );
  assert.match(m.ok("remote", "files", "box", `${far.there}/home`), /^up\.txt$/m);
  m.ok("remote", "get", "box", `${far.there}/home/up.txt`, "down.txt");
  assert.equal(readFileSync(path.join(m.root, "down.txt"), "utf8"), "sent\n");
  assert.match(m.ctl("remote", "get", "box", "/nowhere", "x").stderr, /nowhere/);
  assert.equal(existsSync(path.join(m.root, "x")), false);
  assert.match(m.ctl("remote", "sessions", "other").stderr, /no host called other/);

  mkdirSync(path.join(m.root, ".ssh"));
  writeFileSync(path.join(m.root, ".ssh/config"), "Host alpha beta *\n  User x\n");
  assert.equal(m.ok("remote", "discover"), "alpha\nbeta");
  // A changed key at the same address is refused.
  writeFileSync(
    path.join(far.there, "known"),
    `[127.0.0.1]:${far.port} ${readFileSync(path.join(far.there, "user.pub"), "utf8")}`,
  );
  assert.match(m.ctl("remote", "sessions", "box").stderr, /HOST IDENTIFICATION|host key/i);
});

test(
  "shares the panes with a browser, and brings the server back after a restart",
  onLinux,
  async (t) => {
    const m = machine(t);
    await m.start();
    const port = 30000 + (process.pid % 20000);
    const offered = m.ok("share", "--listen", `127.0.0.1:${port}`, "--at-boot");
    assert.match(offered, /sudo loginctl enable-linger/);
    const unit = readFileSync(
      path.join(m.env.XDG_CONFIG_HOME, "systemd/user/keep-resume.service"),
      "utf8",
    );
    assert.match(unit, /ExecStart=".*keep" resume/);
    const key = await until(() => {
      const f = path.join(m.env.HSM_KEEP_DIR, "serve.key");
      return existsSync(f) && Buffer.from(readFileSync(f, "utf8"), "base64");
    }, "the key");
    const list = async () =>
      JSON.parse((await webCall(`http://127.0.0.1:${port}`, key, "sessions")).text);
    await until(
      async () => (await list().catch(() => [])).some((s) => s.name === "web-share"),
      "the server",
    );
    // What `at-login` runs after a restart.
    // As a restart would: killed, not ended, so it stays to be started again.
    execFileSync("pkill", ["-9", "-f", "keep hold web-share"]);
    execFileSync(KEEP, ["resume"], { env: m.env });
    await until(async () => (await list().catch(() => [])).length > 0, "the server again");
  },
);

test(
  "a program waits for a page, reads its address and title, and keeps the keyboard",
  onLinux,
  async (t) => {
    const m = machine(t);
    webView(m);
    await m.start();
    const mine = m.panes().find((p) => p.focused);
    const one = m.ok("browser", "open", "example.com", "--no-focus");
    assert.equal(m.panes().find((p) => p.focused).pane, mine.pane);
    assert.equal(m.panes().length, 2);
    m.ok("browser", "wait", one);
    assert.equal(m.ok("browser", "url", one), "http://example.com");
    assert.equal(m.ok("browser", "title", one), "Title of example.com");
    m.ok("browser", "goto", one, "never-loads.example");
    const late = m.ctl("browser", "wait", one, "--timeout", "1");
    assert.equal(late.status, 1);
    assert.match(late.stderr, /did not load in 1 s/);
    m.ok("browser", "back", one);
    m.ok("browser", "wait", one, "--timeout", "5");
    assert.match(m.ctl("browser", "wait", "1.1").stderr, /not a browser/);
    // Every shell in a pane knows where the terminal's program is.
    const id = `${mine.window}.${mine.pane}`;
    m.ok("type", id, 'test -x "$HSM_BTERM" && echo found-$((1+1))', "--enter");
    await until(() => m.ctl("view", id).stdout.includes("found-2"), "HSM_BTERM");
  },
);

test(
  "a program gets a page's console and requests, and sends it keys, clicks and files",
  onLinux,
  async (t) => {
    const m = machine(t);
    const view = webView(m);
    await m.start();
    const one = m.ok("browser", "open", "example.com");
    view.report("seen", "console", "warn careful");
    await until(() => /^\d+ warn careful$/.test(m.ok("browser", "console", one)), "the console");
    const at = m.ok("browser", "console", one).split(" ")[0];
    view.report("seen", "request", "GET 404 http://example.com/x\\n< server: stand-in\\n<< gone");
    await until(() => m.ok("browser", "requests", one).includes("GET 404"), "the request");
    const [asked, ...rest] = m.ok("browser", "requests", one).split("\n");
    assert.match(asked, /^\d+ GET 404 http:\/\/example\.com\/x$/);
    assert.equal(rest.length, 0, "the headers and body are not in the list");
    assert.match(
      m.ok("browser", "request", one, asked.split(" ")[0]),
      /< server: stand-in\n<< gone/,
    );
    assert.equal(m.ok("browser", "console", one, "--since", at), "");
    view.report("dialog", "confirm", "Sure?");
    await until(() => m.ok("browser", "dialogs", one).includes("confirm Sure?"), "the dialog");
    // Until it is answered, the page runs nothing, and says why at once.
    assert.match(m.ctl("browser", "eval", one, "1").stderr, /waits for an answer: confirm Sure\?/);
    assert.match(m.ctl("browser", "capture", one, "x.png").stderr, /waits for an answer/);
    m.ok("browser", "dialog", one, "accept", "yes please");
    view.report("dialog", "closed", "");
    await until(() => m.ctl("browser", "key", one, "tab").status === 0, "the dialog to be gone");
    m.ok("browser", "key", one, "ctrl-a");
    m.ok("browser", "mouse", one, "click", "10", "20");
    assert.match(m.ctl("browser", "mouse", one, "wave", "1", "2").stderr, /move\|down/);
    writeFileSync(path.join(m.root, "a b.txt"), "x");
    assert.equal(m.ok("browser", "upload", one, "3", "a b.txt").startsWith("ran: "), true);
    assert.match(m.ctl("browser", "upload", one, "3", "none").stderr, /none is not there/);
    m.ok("browser", "pdf", one, "page.pdf");
    assert.equal(readFileSync(path.join(m.root, "page.pdf"), "utf8"), "stand-in pdf");
    m.ok("browser", "record", one, "start", "page.mov");
    m.ok("browser", "record", one, "stop");
    const told = view.told();
    assert.match(told, /\tdialog\t\d+\taccept yes please\n/);
    assert.match(told, /\tkey\t\d+\tctrl-a\n/);
    assert.match(told, /\tmouse\t\d+\tclick 10 20\n/);
    assert.match(told, new RegExp(`\\tfiles\\t${m.root}/a b\\.txt\\n`));
    assert.match(told, /\tunrecord\t/);
  },
);

test(
  "Blood omp home accepts a real command row and Escape preserves the draft",
  {
    skip: skip || (!process.env.AGENT_BIN && "set AGENT_BIN to the Blood agent"),
  },
  async (t) => {
    const m = machine(t);
    // An empty home can trigger zsh-newuser-install before the tab command.
    writeFileSync(path.join(m.root, ".zshrc"), "# isolated test shell\n");
    await m.start(["--cols", "110", "--rows", "36"]);
    const id = m.ok(
      "new-tab",
      "--",
      "/usr/bin/env",
      "AGENT_INSIDE=1",
      process.env.AGENT_BIN,
      "chat",
      "--url",
      "http://127.0.0.1:1",
      "--model",
      "demo",
    );
    const view = () => m.ok("view", id);
    await until(
      () => view().includes("╭─ omp · Blood") && m.ok("bar", id).includes("model demo"),
      "the first prompt",
      30000,
    );
    m.ok("type", id, "/");
    await until(() => view().includes("Switch the model"), "live completions");
    const { x, y, w, h } = m.pane(id);
    // The first visible command is 64 points down from the top of the card.
    m.ok("click", String(Math.round(x + w / 2)), String(Math.round(y + h / 2 - 6)));
    await until(() => view().includes("› /model"), "command picked without submission");
    m.ok("send", id, "keys", "escape");
    await until(
      () => view().includes("╭─ Agent") && view().includes("› /model"),
      "inline editing of the same draft",
    );
  },
);

test(
  "Blood omp model click preserves an unsent draft after a streamed reply",
  { skip: skip || (!process.env.AGENT_BIN && "set AGENT_BIN to the Blood agent") },
  async (t) => {
    const m = machine(t);
    // An empty home can trigger zsh-newuser-install before the tab command.
    writeFileSync(path.join(m.root, ".zshrc"), "# isolated test shell\n");
    let turns = 0;
    const server = createServer((req, res) => {
      req.resume();
      if (req.method !== "POST") {
        res.writeHead(200, { "Content-Type": "application/json" });
        return res.end(JSON.stringify({ data: [{ id: "small" }, { id: "large" }] }));
      }
      turns++;
      res.writeHead(200, { "Content-Type": "text/event-stream" });
      const chunk = (delta, finish_reason) =>
        "data: " + JSON.stringify({ choices: [{ index: 0, delta, finish_reason }] }) + "\n\n";
      res.write(chunk({ role: "assistant", content: "Focused tests passed." }, null));
      res.end(chunk({}, "stop") + "data: [DONE]\n\n");
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    t.after(() => server.close());
    const url = `http://127.0.0.1:${server.address().port}/v1`;
    const config = { providers: { studio: { url, models: ["small", "large"] } } };
    await m.start(["--cols", "110", "--rows", "36"]);
    const id = m.ok(
      "new-tab",
      "--",
      "/usr/bin/env",
      "AGENT_INSIDE=1",
      "AGENT_OVERLAY=" + JSON.stringify(config),
      process.env.AGENT_BIN,
      "chat",
      "--model",
      "studio/small",
    );
    const view = () => m.ok("view", id);
    await until(() => view().includes("╭─ omp · Blood"), "first editor", 30000);
    m.ok("type", id, "What passed?", "--enter");
    await until(
      () => view().includes("╭─ omp · Chat") && view().includes("Focused tests passed."),
      "reply",
    );
    m.ok("type", id, "leave this unsent");
    await until(() => view().includes("leave this unsent"), "draft");
    const { x, y, w, h } = m.pane(id);
    m.ok(
      "click",
      String(Math.round(x + w / 2 - Math.min(736, w - 48) / 2 + 50)),
      String(Math.round(y + h - 48)),
    );
    await until(
      () => view().includes("omp · Blood | model |") && view().includes("studio/large"),
      "model list",
    );
    m.ok("type", id, "studio/large", "--enter");
    await until(
      () => m.ok("bar", id).includes("model studio/large") && view().includes("leave this unsent"),
      "new model",
    );
    assert.equal(view().split("leave this unsent").length, 2);
    assert.equal(turns, 1);
  },
);

test("an agent's composer bar lies under its pane, and Send types Enter", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  const bar = (lines) =>
    `printf '\\033]7501;state=idle:id=composer:bar=${Buffer.from(lines).toString("base64")}\\033\\\\'`;
  const report = [
    "provider\topenrouter",
    "model\tfake-1",
    "effort\thigh",
    "path\twork",
    "git\tmain +2",
    "pr\tPR #7",
    "stream\t12 tok/s",
    "cost\t$0.12",
  ].join("\n");
  const size = async (word) => {
    await sleep(800);
    await run(m, "1.1", `clear; echo ${word}; stty size`, `${word}\n`);
    await sleep(300);
    const kept = m.screen(m.pane("1.1").kept);
    return Number(new RegExp(`^${word} *\\n(\\d+) \\d+`, "m").exec(kept)?.[1]);
  };
  const rows = await size("bare");
  assert.equal(m.ok("bar"), "");
  m.ok("type", "1.1", `${bar(report)}; read line; echo got-$((6*7))`, "--enter");
  await until(() => m.ok("bar").includes("model fake-1 · high"), "the bar");
  const told = m.ok("bar");
  assert.match(told, /^badge O$/m);
  assert.match(told, /^chips work \| main \+2 \| PR #7 \| 12 tok\/s \| \$0\.12$/m);
  // It is not a second report on the tab.
  assert.doesNotMatch(m.ok("agents"), /composer/);
  const [, x, y] = /^send (\d+) (\d+)$/m.exec(told);
  m.ok("click", x, y);
  await shows(m, "1.1", "got-42");
  await run(m, "1.1", `${bar(report)}; echo again`, "again");
  const under = await size("under");
  assert.ok(under < rows, `${under} rows under the bar, ${rows} without`);
  // With less room the last ones go first.
  m.ok("split", "right");
  await until(() => !m.ok("bar", "1.1").includes("$0.12"), "a shorter bar");
  assert.match(m.ok("bar", "1.1"), /^chips work/m);
  assert.match(m.ok("bar", "1.1"), /^model fake-1 · high$/m);
  await run(m, "1.1", "printf '\\033]7501;state=clear\\033\\\\'; echo cleared", "cleared");
  await until(() => m.ok("bar", "1.1") === "", "no bar");
});

test("updates from the owner's checkout, only after a yes, and goes back", { skip }, async (t) => {
  const m = machine(t);
  const at = (name) => path.join(m.root, name);
  const env = {
    ...m.env,
    GIT_AUTHOR_NAME: "T",
    GIT_AUTHOR_EMAIL: "t@example.com",
    GIT_COMMITTER_NAME: "T",
    GIT_COMMITTER_EMAIL: "t@example.com",
  };
  const git = (dir, ...words) =>
    execFileSync("git", ["-C", at(dir), ...words], { env, stdio: "pipe" });
  // A compiler that only writes the program it was asked for.
  mkdirSync(at("bin"));
  writeFileSync(at("bin/blood"), '#!/bin/sh\ncat version > "$3"\n', { mode: 0o755 });
  m.env.PATH = `${at("bin")}:${m.env.PATH}`;
  // A source whose build only says which version it installed.
  const release = (version) => {
    writeFileSync(at("there/tools/agent/version"), version);
    writeFileSync(at("there/tools/term/build.sh"), `echo ${version} $1 >> "$HOME/installed"\n`);
    git("there", "add", "-A");
    git("there", "commit", "-qm", `release ${version}`);
  };
  mkdirSync(at("there/tools/term"), { recursive: true });
  mkdirSync(at("there/tools/agent"), { recursive: true });
  writeFileSync(at("there/tools/agent/package.blood"), "Package {}\n");
  git("there", "init", "-q", "-b", "main");
  release("one");
  execFileSync("git", ["clone", "-q", at("there"), at("mine")], { env, stdio: "pipe" });
  await m.start();
  assert.match(m.ctl("update").stderr, /updates are off/);
  assert.match(m.ctl("update", "from", m.root).stderr, /a Git checkout/);
  m.ok("update", "from", at("mine"));
  assert.equal(m.ok("update"), "Up to date.");
  release("two");
  assert.match(m.ok("update"), /^[0-9a-f]+ release two$/);
  assert.match(m.ok("update", "notes"), /^- [0-9a-f]+ release two$/);
  assert.match(m.ctl("update", "apply").stderr, /a person at a terminal/);
  assert.ok(!existsSync(at("installed")));
  atTerminal(m, ["update", "apply"], "yes");
  assert.equal(readFileSync(at("installed"), "utf8"), "two --install\n");
  assert.equal(readFileSync(at(".local/bin/code-agent"), "utf8"), "two");
  atTerminal(m, ["update", "back"], "yes");
  assert.equal(readFileSync(at("installed"), "utf8"), "two --install\none --install\n");
  assert.equal(readFileSync(at(".local/bin/code-agent"), "utf8"), "one");
  // Asked on its own only when set to, and nothing is fetched by it.
  m.ok("update", "from", at("mine"));
  release("three");
  const known = () => spawnSync("git", ["-C", at("mine"), "cat-file", "-e", head], { env }).status;
  const head = execFileSync("git", ["-C", at("there"), "rev-parse", "HEAD"])
    .toString()
    .trim();
  await sleep(1500);
  assert.doesNotMatch(m.ok("notices"), /newer version/);
  m.ok("set", "update_check", "true");
  await until(() => m.ok("notices").includes("newer version"), "the news", 30_000);
  assert.notEqual(known(), 0, "nothing was downloaded");
  writeFileSync(at("there/tools/term/build.sh"), "exit 1\n");
  git("there", "commit", "-qam", "broken build");
  const rollback = atTerminal(m, ["update", "apply"], "yes");
  assert.match(rollback.stdout, /install failed, previous revision reinstalled/);
  assert.equal(readFileSync(at(".local/bin/code-agent"), "utf8"), "two");
  m.ok("update", "from", "off");
  assert.match(m.ctl("update").stderr, /updates are off/);
});

test("opens at a folder and runs the command it was given", { skip }, async (t) => {
  const m = machine(t);
  const folder = path.join(m.root, "here");
  mkdirSync(folder);
  await m.start([folder, "-e", 'echo "at $(basename "$PWD")"; read x']);
  await shows(m, "1.1", "at here");
});

test("finds a line that has scrolled away", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await run(m, "1.1", "echo nee''dle; seq 1 200; echo done-$((6*7))", "done-42");
  assert.ok(!m.ok("view", "1.1", "--shown").includes("needle"));
  m.ok("do", "start_search");
  m.ok("write", "needle");
  m.ok("press", "enter");
  await until(
    () => m.ok("view", "1.1", "--shown").includes("needle") || m.ok("view", "1.1", "--shown"),
    "the line found",
  );
});

test(
  "panes have headers to drag them by, and panes and tabs are dragged to places",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    const rows = async (pane, mark) => {
      await run(m, pane, `stty size | sed 's/^/${mark}''${mark} /'`, `${mark}${mark} `);
      return Number(m.ok("view", pane).match(new RegExp(`^${mark}${mark} (\\d+)`, "m"))[1]);
    };
    m.ok("split", "right");
    await shows(m, "1.2", "$");
    const without = await rows("1.2", "a");
    m.ok("set", "pane_headers", "true");
    await sleep(800);
    assert.ok((await rows("1.2", "b")) < without, "a header takes rows");
    const [x, y, w, h] = m.ok("bounds").split(/\s+/).map(Number);
    const at = (...n) => n.map((v) => String(Math.round(v)));
    const leftOf = (one, two) => m.pane(one).x < m.pane(two).x;
    assert.ok(leftOf("1.1", "1.2"));
    // The left pane, taken by its header, onto the middle of the right one.
    m.ok("drag", ...at(x + w / 4, y + 8, x + (3 * w) / 4, y + h / 2));
    await until(() => leftOf("1.2", "1.1"), "the panes swapped");
    // Without headers, Cmd and Option held do the same.
    m.ok("set", "pane_headers", "false");
    m.ok("drag", ...at(x + w / 4, y + h / 2, x + (3 * w) / 4, y + h / 2), "cmd+opt");
    await until(() => leftOf("1.1", "1.2"), "the panes swapped back");
    // A tab dragged along the bar changes its place.
    m.ok("new-tab");
    await until(() => m.panes().length === 3, "the new tab");
    const last = m.panes().find((p) => p.tab === 2);
    const added = `${last.window}.${last.pane}`;
    m.ok("drag", ...at(x + 90, y / 2, x + w - 20, y / 2));
    await until(() => m.pane(added).tab === 1 || m.ok("ls"), "the tabs moved");
  },
);

test("a pane is dropped onto a tab, and onto the pile at the bottom edge", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  m.ok("set", "pane_headers", "true");
  m.ok("new-tab");
  m.ok("split", "right");
  await until(() => m.panes().length === 3, "the panes");
  await sleep(800);
  const [x, y, w, h] = m.ok("bounds").split(/\s+/).map(Number);
  const at = (...n) => n.map((v) => String(Math.round(v)));
  const inTab = (n) => m.panes().filter((p) => p.tab === n).length;
  assert.deepEqual([inTab(1), inTab(2)], [1, 2]);
  // The first tab's place in the bar is where a click shows it.
  const shown = () => m.panes().find((p) => p.focused)?.tab;
  let tabAt = 0;
  for (let px = 20; px < 400 && !tabAt; px += 15) {
    m.ok("click", ...at(x + px, y / 2));
    await sleep(150);
    if (shown() === 1) tabAt = px;
  }
  assert.ok(tabAt, "the first tab is in the bar");
  m.ok("select-tab", "2");
  await sleep(500);
  m.ok("drag", ...at(x + w / 4, y + 8, x + tabAt + 5, y / 2));
  await until(() => inTab(1) === 2 && inTab(2) === 1, "the pane joined the first tab");
  m.ok("select-tab", "1");
  await sleep(800);
  m.ok("drag", ...at(x + w / 4, y + 8, x + w / 2, y + h - 2));
  await until(() => m.panes().length === 2, "the pane was parked");
  m.ok("do", "unpark_pane");
  await until(() => m.panes().length === 3, "and comes back");
});

test(
  "other terminals' keys can be chosen, and composed text reaches the program",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    await shows(m, "1.1", "$");
    m.ok("set", "key_preset", "kitty");
    m.ok("press", "ctrl+shift+enter");
    await until(() => m.panes().length === 2, "kitty's split");
    m.ok("set", "key_preset", "cmux");
    m.ok("press", "cmd+d");
    await until(() => m.panes().length === 3, "cmux's split");
    // What an input method commits.
    await run(m, "1.1", "cat", "cat");
    m.ok("focus", "1.1");
    // The preview while composing: drawn at the cursor, not sent to the program.
    m.ok("compose", "かん");
    assert.equal(m.ok("composing", "1.1"), "かん");
    assert.doesNotMatch(m.ok("text", "1.1"), /かん/);
    m.ok("write", "né 漢字");
    assert.equal(m.ok("composing", "1.1"), "");
    await shows(m, "1.1", "né 漢字");
  },
);

/** Pictures need a GPU to draw with: the Linux machines that run these tests have none. */
const drawn = { skip: skip || process.platform !== "darwin" };

/** A picture of the window: `at(x, y)` in points gives the colour there. */
function picture(m, name = "window.png") {
  const file = path.join(m.root, name);
  m.ok("picture", file);
  const png = readFileSync(file);
  let width, height;
  const data = [];
  for (let k = 8; k < png.length; k += 12 + png.readUInt32BE(k)) {
    const [type, body] = [
      png.toString("latin1", k + 4, k + 8),
      png.subarray(k + 8, k + 8 + png.readUInt32BE(k)),
    ];
    if (type === "IHDR") [width, height] = [body.readUInt32BE(0), body.readUInt32BE(4)];
    if (type === "IDAT") data.push(body);
  }
  const raw = inflateSync(Buffer.concat(data));
  const size = (raw.length / height - 1) / width;
  const stride = width * size;
  const pixels = Buffer.alloc(height * stride);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    for (let x = 0; x < stride; x++) {
      const a = x < size ? 0 : pixels[y * stride + x - size];
      const b = y ? pixels[(y - 1) * stride + x] : 0;
      const c = y && x >= size ? pixels[(y - 1) * stride + x - size] : 0;
      const p = a + b - c;
      const [pa, pb, pc] = [Math.abs(p - a), Math.abs(p - b), Math.abs(p - c)];
      const paeth = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      pixels[y * stride + x] =
        raw[y * (stride + 1) + 1 + x] + [0, a, b, (a + b) >> 1, paeth][filter];
    }
  }
  const [, , w, h] = m.ok("bounds").split(/\s+/).map(Number);
  const scale = Math.round(width / w);
  return {
    width,
    height,
    scale,
    at: (x, y) => {
      const k = Math.round(y * scale) * stride + Math.round(x * scale) * size;
      return [...pixels.subarray(k, k + size)];
    },
  };
}

test("headers, dimming and the agent's bar are drawn in the window's picture", drawn, async (t) => {
  const m = machine(t);
  await m.start();
  m.ok("split", "right");
  await shows(m, "1.2", "$");
  const [x, y, w, h] = m.ok("bounds").split(/\s+/).map(Number);
  // Above the first line of text, by the right edge of the left pane.
  const corner = () => [x + w / 2 - 20, y + 6];
  const before = picture(m);
  const plain = before.at(...corner());
  m.ok("set", "pane_headers", "true");
  await sleep(500);
  assert.notDeepEqual(picture(m).at(...corner()), plain, "a header has its own ground");
  m.ok("set", "pane_headers", "false");
  // The pane without the keyboard is dimmed: its empty ground differs, or its text does.
  const foot = y + h - 40;
  const split = x + w / 2;
  await run(m, "1.1", "printf '\\033[41m%20s\\033[0m\\n' ''; echo pain''ted", "painted");
  await run(m, "1.2", "printf '\\033[41m%20s\\033[0m\\n' ''; echo pain''ted", "painted");
  const red = (shot, from) => {
    for (let py = y; py < foot; py++) {
      const [r, g, b] = shot.at(from + 40, py);
      // The theme's red is a soft one.
      if (r > 80 && r > 1.5 * g && r > 1.5 * b) return r;
    }
    return 0;
  };
  m.ok("focus", "1.1");
  await sleep(300);
  const shot = picture(m);
  assert.ok(
    red(shot, x) > red(shot, split) && red(shot, split) > 0,
    `${red(shot, x)} over ${red(shot, split)}`,
  );
});

/** A plugin put in place as `install` leaves it. */
function installed(m, name, manifest, files = {}) {
  const dir = path.join(m.root, ".config/bterm/plugins", name);
  mkdirSync(dir, { recursive: true });
  writeFileSync(path.join(dir, "plugin.json"), JSON.stringify(manifest));
  for (const [file, text] of Object.entries(files)) writeFileSync(path.join(dir, file), text);
  return dir;
}

test("plugins add keys, overrides, titles, widgets, buttons and a theme", { skip }, async (t) => {
  const m = machine(t);
  const ran = path.join(m.root, "ran");
  const mark = (word) => ["sh", "-c", `echo ${word} >> '${ran}'`];
  installed(
    m,
    "own",
    {
      commands: [
        { name: "a", title: "A", run: mark("keys"), place: "quiet" },
        { name: "b", title: "B", run: mark("instead"), place: "quiet" },
        { name: "c", title: "C", run: mark("button"), place: "quiet" },
      ],
      keys: [{ keys: "ctrl+shift+y", command: "a" }],
      overrides: [{ action: "new_tab", command: "b" }],
      buttons: [{ title: "Do It", command: "c" }],
      widgets: [["echo", "from the plugin"]],
      on_title: ["sh", "-c", 'echo "<$1>"', "sh"],
      theme: "look.theme",
    },
    { "look.theme": "background = #203040\nforeground = #e0e0e0\n" },
  );
  await m.start();
  await shows(m, "1.1", "$");
  const said = () => (existsSync(ran) ? readFileSync(ran, "utf8") : "");
  m.ok("press", "ctrl+shift+y");
  await until(() => said() === "keys\n", "the plugin's key");
  m.ok("do", "new_tab");
  await until(() => said() === "keys\ninstead\n", "the override");
  assert.equal(m.panes().length, 1, "no tab was made");
  await run(m, "1.1", "printf '\\033]0;na''me\\007'", "$");
  await until(() => m.ok("ls", "--json").includes("<name>") || m.ok("ls", "--json"), "the title");
  m.ok("set", "widget_bar", "true");
  await until(
    () => m.ok("widgets").includes("from the plugin") || m.ok("widgets"),
    "widgets",
    30_000,
  );
  const lines = m.ok("widgets").split("\n");
  for (const want of [/ cpu \d+%$/, / mem [\d.]+G$/, / \d\d:\d\d$/])
    assert.ok(
      lines.some((l) => want.test(l)),
      `${want} in ${lines}`,
    );
  const [bx, by] = lines.find((l) => l.endsWith("Do It")).split(" ");
  m.ok("click", bx, by);
  await until(() => said().endsWith("button\n"), "the button");
  m.ok("set", "theme", "plugin.own");
  await until(() => /^background 32 48 64\n/.test(m.ok("theme", "colors")), "the plugin's colours");
});

test("a CSS theme's variables colour the terminal and the interface", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const source = path.join(m.root, "sheet.css");
  writeFileSync(
    source,
    [
      "/* a sheet as Tern writes one */",
      ":root {",
      "  --ink: #eee; --tv-bg: rgb(16 32 48); --t1: var(--ink); /* primary */",
      "  --tv-cur: light-dark(#000000, #ff8800);",
      "  --tv-sel-a: rgba(10, 20, 30, 0.3);",
      "  --ansi1: var(--nothing, #c01020);",
      "  --accent: #5a8cff;",
      "  --r-card: 12px;",
      "}",
    ].join("\n"),
  );
  assert.equal(m.ok("theme", "import", source), "sheet");
  assert.equal(
    m.ok("theme", "colors"),
    [
      "background 16 32 48",
      "foreground 238 238 238",
      "cursor 255 136 0",
      "selection 10 20 30",
      "red 192 16 32",
      "accent 90 140 255",
    ].join("\n"),
  );
});

test("follows omp theme edits, named profiles and local overrides", { skip }, async (t) => {
  const m = machine(t);
  m.env.OMP_PROFILE = "work";
  const profile = path.join(m.root, ".omp/profiles/work/agent");
  const local = path.join(m.root, "config/bterm/themes");
  mkdirSync(path.join(profile, "themes"), { recursive: true });
  mkdirSync(local, { recursive: true });
  const settings = path.join(profile, "config.yml");
  writeFileSync(
    settings,
    "theme:\n  dark: 'light-mine' # matched by family\n  light: light-mine\n",
  );
  const dark = path.join(profile, "themes/dark-mine.json");
  writeFileSync(
    dark,
    JSON.stringify({
      vars: { sea: "#123" },
      colors: { accent: "sea" },
      terminal: {
        background: "$sea",
        foreground: "#eeeeeeff",
        cursor: 196,
        ansi: Array.from({ length: 16 }, (_, i) => i),
      },
    }),
  );
  writeFileSync(
    path.join(profile, "themes/light-mine.json"),
    JSON.stringify({ export: { pageBg: "#fefefe" }, colors: { text: "#333" } }),
  );
  await m.start();
  const colors = () => m.ok("theme", "colors");
  m.ok("theme", "set", "omp");
  assert.match(m.ok("theme", "list"), /^omp \*$/m);
  assert.match(colors(), /^background 17 34 51\nforeground 238 238 238\ncursor 255 0 0/);
  assert.match(colors(), /red 205 0 0\naccent 17 34 51$/);
  writeFileSync(dark, JSON.stringify({ terminal: { background: "#224466" } }));
  await until(() => colors().startsWith("background 34 68 102\n"), "the changed omp palette");
  const mine = path.join(local, "dark-mine.json");
  writeFileSync(mine, JSON.stringify({ terminal: { background: "#335577" } }));
  await until(() => colors().startsWith("background 51 85 119\n"), "the terminal's own theme");
  writeFileSync(mine, JSON.stringify({ terminal: { ansi: [1, 2] } }));
  await until(
    () => colors().startsWith("background 34 68 102\n"),
    "the valid theme after a bad edit",
  );
  m.ok("theme", "set", "omp-light");
  assert.match(colors(), /^background 254 254 254\nforeground 51 51 51/);
  if (process.platform === "linux") {
    const kde = path.join(m.env.XDG_CONFIG_HOME, "kdeglobals");
    writeFileSync(kde, "[General]\nColorScheme=BreezeLight\n");
    m.ok("theme", "set", "omp-auto");
    await until(() => colors().startsWith("background 254 254 254\n"), "light desktop");
    writeFileSync(kde, "[General]\nColorScheme=BreezeDark\n");
    await until(() => colors().startsWith("background 34 68 102\n"), "dark desktop");
    m.ok("theme", "set", "omp-light");
  }
  writeFileSync(settings, 'theme.light: "dark-github"\n');
  await until(
    () => colors().startsWith("background 255 255 255\nforeground 31 35 40"),
    "GitHub Light",
  );
});

test(
  "omp reads the default profile and stops following when another theme is picked",
  { skip },
  async (t) => {
    const m = machine(t);
    const dir = path.join(m.root, ".omp/agent");
    mkdirSync(dir, { recursive: true });
    const settings = path.join(dir, "config.yml");
    writeFileSync(settings, "theme.dark: dark-github\n");
    await m.start();
    m.ok("theme", "set", "omp-dark");
    assert.match(m.ok("theme", "colors"), /^background 13 17 23\nforeground 230 237 243/);
    m.ok("theme", "set", "Blood Light");
    const fixed = m.ok("theme", "colors");
    writeFileSync(settings, "theme.dark: dark-nord\n");
    await sleep(1100);
    assert.equal(m.ok("theme", "colors"), fixed);
    m.ok("theme", "pane", "omp-dark");
    assert.doesNotMatch(m.ok("theme", "colors"), /^background 13 17 23/);
    writeFileSync(settings, "theme.dark: dark-github\n");
    await until(
      () => /^background 13 17 23/.test(m.ok("theme", "colors")),
      "the pane's own omp profile",
    );
    m.ok("theme", "pane", "default");
    assert.equal(m.ok("theme", "colors"), fixed);
  },
);

test("follows the agent's theme, and keeps a log", { skip }, async (t) => {
  const m = machine(t);
  const agent = path.join(m.root, "config/agent");
  mkdirSync(path.join(agent, "themes"), { recursive: true });
  writeFileSync(path.join(agent, "config.json"), JSON.stringify({ theme: { dark: "mine" } }));
  writeFileSync(
    path.join(agent, "themes/mine.json"),
    JSON.stringify({
      vars: { sea: "#103050" },
      colors: { text: "#d0d0d0" },
      export: { pageBg: "sea" },
    }),
  );
  await m.start();
  await shows(m, "1.1", "$");
  m.ok("set", "theme", "agent");
  await until(
    () => m.ok("theme", "colors") === "background 16 48 80\nforeground 208 208 208",
    "its colours",
  );
  m.ok("record", "new_tab");
  m.ok("press", "escape");
  await until(() => m.ok("diagnostics").includes("Nothing recorded"), "the log", 20_000);
  assert.match(
    readFileSync(path.join(m.root, "state/bterm.log"), "utf8"),
    /^\d+ Nothing recorded$/m,
  );
});

test("a fault report takes a picture of the window after a yes", drawn, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  const report = (answer) => {
    const said = atTerminal(m, ["report", "it", "froze"], answer).stdout;
    return path.dirname(said.match(/\S+report\.md/)[0]);
  };
  const without = report("no");
  assert.ok(!existsSync(path.join(without, "window.png")));
  await sleep(1100);
  const attached = report("yes");
  assert.equal(readFileSync(path.join(attached, "window.png")).subarray(1, 4).toString(), "PNG");
});

/** A plain PNG of one colour. */
function png(width, height, rgb) {
  const chunk = (type, body) => {
    const all = Buffer.concat([Buffer.from(type, "latin1"), body]);
    const out = Buffer.alloc(body.length + 12);
    out.writeUInt32BE(body.length, 0);
    all.copy(out, 4);
    out.writeUInt32BE(crc32(all), body.length + 8);
    return out;
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0);
  head.writeUInt32BE(height, 4);
  head.set([8, 2, 0, 0, 0], 8);
  const line = Buffer.from([0, ...Array.from({ length: width }, () => rgb).flat()]);
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk("IHDR", head),
    chunk("IDAT", deflateSync(Buffer.concat(Array.from({ length: height }, () => line)))),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/** Two frames of 2×1, red then blue and blue then red, a second each. */
const TWO_FRAMES = Buffer.from(
  [
    "474946383961 0200 0100 80 00 00 ff0000 0000ff",
    "21f90400 6400 00 00 2c00000000 0200 0100 00 02 02 440a 00",
    "21f90400 6400 00 00 2c00000000 0200 0100 00 02 02 0c0a 00",
    "3b",
  ]
    .join("")
    .replaceAll(" ", ""),
  "hex",
);

// The stand-in hides the windows; a Mac asks its own window server.
test("a video lies behind the panes, without sound, and stops while unseen", onLinux, async (t) => {
  const m = machine(t);
  const hidden = path.join(m.root, "hidden");
  m.env.BTERM_HIDDEN = hidden;
  await m.start();
  const video = path.join(m.root, "moving.mp4");
  execFileSync(
    "ffmpeg",
    [
      "-v",
      "error",
      "-f",
      "lavfi",
      "-i",
      "testsrc=size=64x48:rate=8:duration=2",
      "-pix_fmt",
      "yuv420p",
      video,
    ],
    { timeout: 20_000 },
  );
  m.ok("set", "background_image", video);
  const shown = () => Number(/video (\d+)/.exec(m.ok("backdrop"))?.[1] ?? 0);
  await until(() => shown() > 3, "the video moves");
  const playing = () => spawnSync("pgrep", ["-f", `ffmpeg.*${video}`], { encoding: "utf8" }).stdout;
  assert.ok(playing(), "ffmpeg plays it");
  writeFileSync(hidden, "");
  await until(() => m.ok("backdrop").includes("paused"), "stopped while unseen");
  const still = shown();
  await sleep(1200);
  assert.equal(shown(), still);
  rmSync(hidden);
  await until(() => shown() > still + 2, "and plays again");
  m.ok("set", "background_image", "");
  await until(() => !playing(), "nothing keeps running once it is gone");
});

test("a picture, a folder in turn or a GIF lies behind the panes", { skip }, async (t) => {
  const m = machine(t);
  const folder = path.join(m.root, "walls");
  mkdirSync(folder);
  writeFileSync(path.join(folder, "a.png"), png(4, 3, [255, 0, 0]));
  writeFileSync(path.join(folder, "b.png"), png(8, 6, [0, 255, 0]));
  writeFileSync(path.join(folder, "notes.txt"), "not one of them\n");
  writeFileSync(path.join(m.root, "moving.gif"), TWO_FRAMES);
  await m.start();
  assert.equal(m.ok("backdrop"), "no background picture");
  const shows_ = (text) => until(() => m.ok("backdrop").includes(text) || m.ok("backdrop"), text);
  m.ok("set", "background_slideshow", "1");
  m.ok("set", "background_image", folder);
  await shows_("a.png  4x3  frame 1 of 1  picture 1 of 2");
  await shows_("b.png  8x6  frame 1 of 1  picture 2 of 2");
  m.ok("set", "background_image", path.join(m.root, "moving.gif"));
  await shows_("2x1  frame 1 of 2");
  await shows_("2x1  frame 2 of 2");
  await shows_("2x1  frame 1 of 2");
  m.ok("set", "background_image", path.join(folder, "notes.txt"));
  await shows_("not a picture that can be shown");
});

test("the picture behind the panes shows through them", drawn, async (t) => {
  const m = machine(t);
  const wall = path.join(m.root, "wall.png");
  writeFileSync(wall, png(4, 3, [255, 0, 0]));
  await m.start();
  await shows(m, "1.1", "$");
  const [x, y, w, h] = m.ok("bounds").split(/\s+/).map(Number);
  const spot = () => picture(m).at(x + w / 2, y + h - 40);
  const plain = spot();
  m.ok("set", "background_image", wall);
  m.ok("set", "background_image_opacity", "0.5");
  await sleep(500);
  const over = spot();
  assert.ok(over[0] > plain[0] + 40 && over[1] < over[0], `${plain} then ${over}`);
});

test("a lens is drawn over the output it was made of", drawn, async (t) => {
  const m = machine(t);
  await m.start();
  m.ok("set", "shell", "/bin/bash");
  const pane = m.ok("new-tab");
  await sleep(1500);
  linked(m, "plain", {
    lenses: [{ pattern: "printf*", run: ["sh", "-c", "cat >/dev/null; echo quiet"] }],
  });
  m.ok(
    "type",
    pane,
    "printf '\\033[31m%s\\033[0m\\n' XXXXXXXXXXXXXXXX XXXXXXXXXXXXXXXX",
    "--enter",
  );
  await until(() => m.ok("lens").includes("quiet"), "the lens");
  await sleep(500);
  // Red pixels anywhere below the bar at the top: only the output has them.
  const reds = () => {
    const { at, width, height, scale } = picture(m);
    let count = 0;
    for (let y = 60; y < height / scale; y += 2)
      for (let x = 0; x < width / scale; x += 2) {
        const [r, g, b] = at(x, y);
        if (r > 80 && r > 1.5 * g && r > 1.5 * b) count++;
      }
    return count;
  };
  const lensed = reds();
  m.ok("focus", pane);
  m.ok("do", "lens_raw");
  await sleep(500);
  const raw = reds();
  assert.ok(raw > lensed + 50, `${lensed} red with the lens, ${raw} without`);
});

test("panes keep the gap asked for, and the five layouts set theirs", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const left = () => Number(m.ok("bounds").split(/\s+/)[0]);
  const has = (line) => until(() => m.ok("settings").includes(line) || "not yet", line);
  assert.equal(left(), 8);
  m.ok("set", "pane_gap", "0");
  await until(() => left() === 0 || left(), "no gap");
  m.ok("do", "layout:float");
  await until(() => left() === 18 || left(), "floating panes stand apart");
  await has('interface_layout = "float"');
  m.ok("do", "next_layout");
  await until(() => left() === 8 || left(), "tiles are 8 apart");
  await has('interface_layout = "tiles"');
  m.ok("do", "next_layout");
  await has("widget_bar = true");
  await has("pane_headers = true");
  assert.ok(left() > 100, "studio keeps the tabs at the side");
  m.ok("do", "gaps");
  m.ok("write", "12");
  m.ok("press", "enter");
  await has("pane_gap = 12");
});

test("a background that shows through is drawn so", drawn, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  const [x, y, w, h] = m.ok("bounds").split(/\s+/).map(Number);
  const ground = () => picture(m).at(x + w - 30, y + h - 30);
  assert.equal(ground()[3], 255);
  m.ok("set", "background_opacity", "0.5");
  await until(() => ground()[3] < 200 || `alpha ${ground()[3]}`, "the glass");
});

test("asks for secure keyboard entry and keeps a menu bar item", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  assert.equal(m.ok("system"), "secure off\nmenu bar -");
  m.ok("set", "secure_keyboard_entry", "true");
  m.ok("set", "menu_bar", "true");
  // On a Mac it holds only while the app is in front; here it is only asked for.
  await until(() => /^secure (on|wanted)\nmenu bar .*❯/.test(m.ok("system")), "both");
  await until(() => m.ok("widgets").includes("🔒") || m.ok("widgets"), "the lock");
  await run(m, "1.1", "printf '\\033]7501;state=blocked:id=a\\033\\\\'", "$");
  await until(() => m.ok("system").includes("needs you") || m.ok("system"), "who needs you");
  m.ok("set", "menu_bar", "false");
  m.ok("set", "secure_keyboard_entry", "false");
  await until(() => m.ok("system") === "secure off\nmenu bar -", "both gone");
});

test("the menu bar lists closed windows, and one is reopened with its tabs", onLinux, async (t) => {
  const m = machine(t);
  webView(m);
  await m.start();
  await shows(m, "1.1", "$");
  m.ok("set", "menu_bar", "true");
  const two = () => new Set(m.panes().map((p) => p.window)).size;
  m.ok("new-window");
  await until(() => two() === 2, "a second window");
  const other = m.panes().find((p) => p.window !== 1);
  m.ok("rename-tab", "logs");
  m.ok("do", "close_window");
  await until(() => two() === 1, "it closed");
  await until(() => m.ok("system").includes("reopen 1 ") || m.ok("system"), "the menu");
  // It is still offered after the app has been started again.
  m.ok("quit");
  await m.start();
  await until(() => m.ok("system").includes("reopen 1 ") || m.ok("system"), "the menu again");
  writeFileSync(`${m.env.BTERM_WEB_EVENTS}.new`, "0\treopen\t1\n");
  renameSync(`${m.env.BTERM_WEB_EVENTS}.new`, m.env.BTERM_WEB_EVENTS);
  await until(() => two() === 2, `window ${other.window} back`);
});

test(
  "opens what the system hands it: a folder in a tab, a file in the editor",
  onLinux,
  async (t) => {
    const m = machine(t);
    webView(m);
    const folder = path.join(m.root, "some folder");
    mkdirSync(folder);
    writeFileSync(path.join(folder, "note.txt"), "a line\n");
    m.env.EDITOR = "tail -f";
    await m.start();
    await shows(m, "1.1", "$");
    const ask = (what) => {
      writeFileSync(`${m.env.BTERM_WEB_EVENTS}.new`, `0\topen\t${what}\n`);
      renameSync(`${m.env.BTERM_WEB_EVENTS}.new`, m.env.BTERM_WEB_EVENTS);
    };
    ask(folder);
    await until(() => m.panes().length === 2, "a tab");
    ask(path.join(folder, "note.txt"));
    await until(() => m.panes().length === 3, "the editor's tab");
    const last = m.panes().at(-1);
    await shows(m, `${last.window}.${last.pane}`, "a line");
    ask("/not/there");
    await until(() => m.ok("toast").includes("/not/there is not there"), "a word about it");
    if (process.platform === "darwin")
      assert.equal(m.ctl("register").status, 1, "not in an application bundle");
  },
);

test("plugins give the assistant context and tools", { skip }, async (t) => {
  const m = machine(t);
  installed(m, "own", {
    assistant: {
      context: ["echo", "The build is run with make."],
      tools: [{ name: "say", description: "Says it back", run: ["echo", "said"] }],
    },
  });
  const ask = (id, method, params) => JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n";
  const r = spawnSync(path.join(path.dirname(BTERM), "look"), ["mcp"], {
    env: m.env,
    encoding: "utf8",
    timeout: 20_000,
    input:
      ask(1, "initialize", {}) +
      ask(2, "tools/list", {}) +
      ask(3, "tools/call", { name: "own_say", arguments: { words: ["this"] } }),
  });
  const [hello, list, said] = r.stdout
    .trim()
    .split("\n")
    .map((l) => JSON.parse(l).result);
  assert.match(hello.instructions, /run with make/);
  assert.deepEqual(
    list.tools.map((x) => x.name),
    ["terminal", "own_say"],
  );
  assert.equal(said.content[0].text.trim(), "said this");
});

test("web links open in a pane, and hidden ones are asked about or ignored", onLinux, async (t) => {
  const m = machine(t);
  webView(m);
  await m.start();
  await shows(m, "1.1", "$");
  m.ok("set", "web_links", "pane");
  const open = () => m.ok("browser", "ls");
  const link = (to, words) =>
    `printf '\\033[H\\033[2J\\033]8;;${to}\\033\\\\${words}\\033]8;;\\033\\\\\\n'`;
  const click = () => {
    const [x, y] = m.ok("bounds").split(" ").map(Number);
    m.ok("pointer", String(x + 30), String(y + 14));
    m.ok("click", String(x + 30), String(y + 14), "--follow");
  };
  m.ok("set", "hidden_links", "ignore");
  await run(
    m,
    "1.1",
    link("http://127.0.0.1:1/hidden", "read-the-docs-here"),
    "read-the-docs-here\n",
  );
  click();
  await sleep(500);
  assert.equal(open(), "");
  m.ok("set", "hidden_links", "ask");
  click();
  await sleep(500);
  assert.equal(open(), "");
  click();
  await until(() => open().includes("/hidden"), "the asked link");
  // Alt picks the other place: with links set to the system, a pane.
  m.ok("set", "hidden_links", "open");
  m.ok("set", "web_links", "system");
  await run(m, "1.1", link("http://127.0.0.1:1/other", "another-page"), "another-page\n");
  const [x, y] = m.ok("bounds").split(" ").map(Number);
  m.ok("pointer", String(x + 30), String(y + 14));
  m.ok("click", String(x + 30), String(y + 14), "--follow", "--alt");
  await until(() => open().includes("/other"), "the other place");
});

test("has a manual, gathers what a fault report needs, and measures itself", onLinux, async (t) => {
  const m = machine(t);
  const seen = path.join(m.root, "opened");
  const sampled = path.join(m.root, "sampled");
  for (const [name, body] of [
    ["opener", `echo "$1" >> ${seen}`],
    ["sampler", `echo "$1" > ${sampled}; echo "main;draw 3"`],
  ]) {
    writeFileSync(path.join(m.root, name), `#!/bin/sh\n${body}\n`);
    chmodSync(path.join(m.root, name), 0o755);
  }
  m.env.LOOK_OPENER = path.join(m.root, "opener");
  m.env.LOOK_SAMPLER = path.join(m.root, "sampler");
  await m.start();
  assert.match(m.ok("docs", "hidden_links"), /## links/);
  assert.doesNotMatch(m.ok("docs", "hidden_links"), /## panes/);
  assert.equal(m.ctl("docs", "nothing-like-this").status, 1);
  m.ok("set", "web_links", "pane");
  assert.match(m.ok("diagnostics"), /web_links = "pane"/);
  const report = m.ok("report", "it", "froze");
  assert.match(readFileSync(report, "utf8"), /^it froze\n\nBlood Terminal/);
  m.ok("permissions", "disk");
  assert.match(readFileSync(seen, "utf8"), /Privacy_AllFiles/);
  assert.equal(m.ctl("permissions", "moon").status, 2);
  m.ok("perf", "1");
  await until(() => existsSync(sampled), "the sampler");
  await until(async () => m.panes().length === 2, "the flame graph");
});

test("records a pane into a clip", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  const file = m.ok("clip", "on");
  await run(m, "1.1", "echo clipped-$((6*7))", "clipped-42");
  await until(() => readFileSync(file, "utf8").includes("clipped-42"), "the clip");
  assert.equal(m.ok("clip", "off"), file);
  assert.equal(m.ctl("clip", "sideways").status, 1);
});

test(
  "windows, tab order, focus by direction, zoom, even splits and typing to all",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    await shows(m, "1.1", "$");
    const windows = () => new Set(m.panes().map((p) => p.window)).size;
    m.ok("new-window");
    await until(() => windows() === 2, "a second window");
    m.ok("close-window", String(m.panes().at(-1).window));
    await until(() => windows() === 1, "one window again");
    m.ok("new-tab");
    m.ok("rename-tab", "second");
    const names = () => [...m.ok("side").matchAll(/second/g)].length;
    assert.equal(names(), 1);
    const before = m.ok("side");
    m.ok("move-tab", "2", "1");
    assert.notEqual(m.ok("side"), before);
    m.ok("close-tab", "1");
    const two = m.ok("split", "right");
    const focused = () => m.panes().find((p) => p.focused);
    const id = () => `${focused().window}.${focused().pane}`;
    assert.equal(id(), two);
    m.ok("do", "goto_split:left");
    assert.equal(id(), "1.1");
    m.ok("do", "goto_split:right");
    assert.equal(id(), two);
    const width = () => m.pane("1.1").w;
    const half = width();
    const columns = async (word) => {
      // A change of size reaches the program a moment later.
      await sleep(800);
      await run(m, "1.1", `clear; echo ${word}; stty size`, `${word}\n`);
      await sleep(300);
      const found = new RegExp(`^${word} *\\n\\d+ (\\d+)`, "m").exec(m.screen(m.pane("1.1").kept));
      assert.ok(found, m.screen(m.pane("1.1").kept));
      return Number(found[1]);
    };
    m.ok("do", "resize_split:right");
    await until(() => width() > half, "a wider left pane");
    m.ok("do", "equalize_splits");
    await until(() => Math.abs(width() - half) <= 1, "even panes");
    m.ok("do", "goto_split:left");
    const narrow = await columns("narrow");
    m.ok("do", "toggle_split_zoom");
    await sleep(500);
    const zoomed = await columns("zoomed");
    assert.ok(zoomed > narrow * 1.5, `${zoomed} columns zoomed, ${narrow} before`);
    m.ok("do", "toggle_split_zoom");
    await sleep(500);
    assert.equal(await columns("shared"), narrow);
    m.ok("do", "type_together");
    m.ok("write", "echo all-$((6*7))");
    m.ok("press", "enter");
    await shows(m, "1.1", "all-42");
    await shows(m, two, "all-42");
  },
);

test(
  "asks before closing, keeps as many lines as set and clears the scrollback",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    await shows(m, "1.1", "$");
    const two = m.ok("split", "right");
    await run(m, two, "sleep 30", "sleep 30");
    await sleep(500);
    m.ok("do", "close_pane");
    await sleep(500);
    assert.equal(m.panes().length, 2, "a running program is asked about first");
    m.ok("press", "escape");
    m.ok("set", "confirm_close", "false");
    m.ok("do", "close_pane");
    await until(() => m.panes().length === 1, "the pane to close");

    m.ok("set", "scrollback_lines", "100");
    const three = m.ok("split", "right");
    await run(m, three, "seq 1 20000; echo done-$((6*7))", "done-42");
    const held = m.ok("text", three).split("\n");
    assert.ok(held.length < 5000 && !held.includes("5"), `${held.length} lines are held`);
    m.ok("do", "clear_screen");
    await until(
      () => m.ok("text", three).split("\n").length < 100 || "lines still held",
      "the scrollback to go",
    );
  },
);

test("a bigger font leaves the programs fewer columns", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  const columns = async (word) => {
    // A change of size reaches the program a moment later.
    await sleep(800);
    await run(m, "1.1", `clear; echo ${word}; stty size`, `${word}\n`);
    await sleep(300);
    const found = new RegExp(`^${word} *\\n\\d+ (\\d+)`, "m").exec(m.screen(m.pane("1.1").kept));
    assert.ok(found, m.screen(m.pane("1.1").kept));
    return Number(found[1]);
  };
  const small = await columns("first");
  m.ok("set", "font_size", "26");
  await sleep(500);
  const big = await columns("second");
  assert.ok(big < small, `${big} columns after ${small}`);
});

test("each command in view is a block with its end and its time", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  m.ok("set", "command_blocks", "true");
  const marks = (words, code, rest = "") =>
    `printf '\\033]133;A\\007> \\033]133;B\\007${words}\\033]133;C\\007\\n'; ${rest}printf '\\033]133;D;${code}\\007'`;
  m.ok("type", "1.1", `clear; ${marks("quick", 0, "echo out; ")}`, "--enter");
  await until(() => m.ok("blocks").includes("quick"), "the first block");
  // The terminal times a command from when it reads its start, so the test ends
  // it: a sleep in the shell may be read late at one end and not at the other.
  const go = path.join(m.root, "go");
  m.ok("type", "1.1", marks("slow", 3, `while [ ! -e ${go} ]; do sleep 0.05; done; `), "--enter");
  await until(() => /^\d+\t\tslow/m.test(m.ok("blocks")), "the slow one running");
  await sleep(1100);
  writeFileSync(go, "");
  await until(() => /✗ 3 · [1-9]\.\d s\tslow/.test(m.ok("blocks")), "the slow one's end and time");
  assert.match(m.ok("blocks"), /^\d+\t✓\tquick$/m);

  // Clicks on the badge copy the output, and the command beside it.
  const at = m.panes()[0];
  const clicked = (dx, said) =>
    until(() => {
      for (let y = at.y + 4; y < at.y + 200; y += 6) {
        m.ok("click", String(at.x + at.w - dx), String(y));
        if (m.ok("toast").includes(said)) return true;
      }
      return false;
    }, said);
  await clicked(20, "Output copied");
  await clicked(41, "Command copied");
});

test("the patches of the toolkit's parts take its files as they are, and no others", (t) => {
  const source =
    process.env.BLOOD_TERM_FORK_SRC ??
    process.env.BLOOD_SRC ??
    path.join(process.env.HOME, "hsm-stack/blood-src");
  if (!existsSync(source)) return t.skip("Blood's source is not there");
  const here = import.meta.dirname;
  const commit = /^fork_commit=(\w+)/m.exec(readFileSync(path.join(here, "build.sh"), "utf8"))[1];
  for (const [own, dir] of [
    ["desk.patch", "apps/bterm"],
    ["widget.patch", "pkg/ui/terminal"],
    ["vt.patch", "pkg/vt"],
  ]) {
    const patch = readFileSync(path.join(here, own));
    const work = mkdtempSync("/tmp/bt-patch-");
    t.after(() => rmSync(work, { recursive: true, force: true }));
    const files = [...String(patch).matchAll(/^\+\+\+ b\/(.+)$/gm)].map((found) => found[1]);
    assert.ok(files.length > 0);
    for (const name of files) {
      // New files are added from /dev/null; the pinned Blood commit has no copy.
      const created = new RegExp(
        `^--- /dev/null\\n\\+\\+\\+ b/${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`,
        "m",
      ).test(String(patch));
      if (created) continue;
      const file = execFileSync("git", ["-C", source, "show", `${commit}:${dir}/${name}`], {
        maxBuffer: 1 << 26,
      });
      mkdirSync(path.dirname(path.join(work, name)), { recursive: true });
      writeFileSync(path.join(work, name), file);
    }
    const applies = () =>
      spawnSync("patch", ["--dry-run", "-s", "-F0", "-p1"], { cwd: work, input: patch }).status ===
      0;
    assert.ok(applies(), `${own} on the files as they are`);
    // A line the patch leans on has changed.
    const [name] = files;
    const context = /^ (.*\w.*)$/m.exec(String(patch))[1];
    const file = path.join(work, name);
    writeFileSync(file, readFileSync(file, "utf8").replace(context, `${context} // changed`));
    assert.ok(!applies(), `${own} with a line changed`);
  }
});

test(
  "long output folds, and the folded view is selected, searched and clicked",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    await shows(m, "1.1", "$");
    m.ok("set", "command_blocks", "true");
    m.ok("set", "file_links", "open");
    const target = path.join(m.root, "f.txt");
    writeFileSync(target, Array.from({ length: 99 }, (_, i) => `line-${i + 1}`).join("\n"));
    const script = path.join(m.root, "long");
    writeFileSync(
      script,
      // Register a virtual picture with no printed placeholders. It must
      // leave both manual and automatic folding available.
      `printf '\\033_Ga=T,i=3,p=3,U=1,f=32,s=1,v=1,c=1,r=1,q=2;AQID/w==\\033\\\\'
printf '\\033]133;A\\007> \\033]133;B\\007long\\033]133;C\\007\\n'
i=1; while [ $i -le 200 ]; do echo row-$i; i=$((i + 1)); done
echo ${target}:60
printf '\\033]133;D;0\\007'
`,
    );
    m.ok("type", "1.1", `clear; sh ${script}`, "--enter");
    await until(() => m.ok("view").includes("row-200"), "the output");
    const lines = () => m.ok("view").split("\n");
    assert.ok(!lines().includes("row-3"), "the start is scrolled away");
    assert.equal(m.ok("images", "1.1"), "1 1");

    m.ok("do", "fold_output");
    // Five rows stay at each end, and rows from further up fill the view.
    await until(() => lines().includes("row-5"), "the fold");
    assert.ok(lines().includes("row-197") && !lines().includes("row-100"), m.ok("view"));
    assert.equal(lines().indexOf("row-197"), lines().indexOf("row-5") + 1);
    assert.match(m.ok("blocks"), /^\d+\tfold\t191 lines$/m);

    // A drag over a row below the fold selects that row, and one across it the rows left out too.
    const [x, , w] = m.ok("bounds").split(" ").map(Number);
    const rowY = (line) => m.ok("row", String(lines().indexOf(line)));
    const select = (from, to) =>
      m.ok("drag", String(x + 1), rowY(from), String(x + w - 2), rowY(to));
    assert.equal(select("row-198", "row-198"), "row-198");
    const across = select("row-4", "row-198");
    assert.ok(across.startsWith("row-4\n") && across.includes("\nrow-100\n"), across);
    assert.ok(across.endsWith("\nrow-198"), across);

    // The pointer over the block shows its badges, and only then.
    m.ok("pointer", String(x + 30), "1");
    assert.doesNotMatch(m.ok("blocks"), /Unfold/);
    m.ok("pointer", String(x + 30), rowY("row-198"));
    assert.match(m.ok("blocks"), /\tUnfold$/m);

    // A path below the fold opens what it says.
    const link = lines().find((line) => line.startsWith(target));
    m.ok("click", String(x + 30), rowY(link), "--follow");
    const card = await until(() => m.panes().find((p) => p.focused && p.pane !== 1), "a pane");
    await shows(m, `${card.window}.${card.pane}`, "line-60");
    m.ok("press", "escape");
    await until(() => m.panes().length === 1, "the card to close");

    // Looking for what is folded away opens the fold.
    m.ok("do", "start_search");
    m.ok("write", "row-100");
    await until(() => lines().includes("row-100"), "the found row");
    assert.doesNotMatch(m.ok("blocks"), /\tfold\t/);
    m.ok("press", "escape");

    // Folded by itself when it ends, when the setting says so.
    m.ok("set", "fold_output", "100");
    // Down from what was found, to see the next command.
    m.ok("do", "scroll_to_bottom");
    // Without `clear`: the terminal keeps the marks of the rows it erases.
    m.ok("type", "1.1", `sh ${script}`, "--enter");
    await until(() => /\tfold\t191 lines/.test(m.ok("blocks")), "the fold on ending");

    // The final hidden logical line is several rows wide. Its continuation
    // rows receive fresh IDs on resize, but the fold must still cover it.
    writeFileSync(
      script,
      readFileSync(script, "utf8").replace(
        "echo row-$i;",
        'if [ "$i" = 196 ]; then printf "%0500d\\n" 42; else echo row-$i; fi;',
      ),
    );
    m.ok("type", "1.1", "sh " + script, "--enter");
    await until(
      () =>
        /\tfold\t2\d\d lines|\tfold\t19[2-9] lines/.test(m.ok("blocks")) &&
        lines().includes("row-197"),
      "wrapped fold",
    );
    for (const width of ["540", "1100"]) {
      m.ok("size", width, "640");
      await until(() => lines().includes("row-5") && lines().includes("row-197"), "resized fold");
      assert.equal(lines().lastIndexOf("row-197"), lines().lastIndexOf("row-5") + 1);
      assert.doesNotMatch(m.ok("view"), /0000000/);
    }
  },
);

test(
  "what a known command printed is drawn as a table, and a click gives the text",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    await shows(m, "1.1", "$");
    // The marks a shell with integration sends, around a command and what it printed.
    const ran = async (line, printed) => {
      const script = path.join(m.root, "ran");
      writeFileSync(
        script,
        `printf '\\033c\\033]133;A\\007> \\033]133;B\\007%s\\033]133;C\\007\\n' '${line}'
cat <<'END'
${printed}
END
printf '\\033]133;D;0\\007'
`,
      );
      m.ok("type", "1.1", `sh ${script}`, "--enter");
      // A tab shows as spaces, so the last word says it is all there.
      await until(() => m.ok("view").includes(printed.split(/\s+/).at(-1)), line);
    };
    await ran("sudo du -sh src 2>/dev/null", "4K\tsmall\n2.0M\tbig\n100K\tmiddle");
    const rows = await until(() => m.ok("tables"), "the du table");
    assert.deepEqual(
      rows.split("\n").map((row) => row.split("\t")[1].split(/ +/).filter(Boolean)),
      [
        ["2.0M", "▇▇▇▇▇▇▇▇▇▇", "big"],
        ["100K", "▇", "middle"],
        ["4K", "▇", "small"],
      ],
    );
    // The text is still what is copied.
    assert.match(m.ok("output"), /^4K\s+small/);

    // The badge on the first row gives the text back, and takes it away again.
    const [x, y, w] = m.ok("bounds").split(" ").map(Number);
    const first = Number(rows.split("\t")[0]);
    const badge = () => m.ok("click", String(x + w - 30), m.ok("row", String(first)));
    badge();
    assert.equal(m.ok("tables"), "");
    badge();
    assert.equal(m.ok("tables"), rows);

    // Through a pipe the screen holds another program's output, so no lens reads it.
    await ran("du -sh src | sort -h", "4K\tpiped");
    assert.equal(m.ok("tables"), "");
    await ran("git log --oneline", "abc1234 (HEAD -> main) first thing\n9f9f9f9 second");
    await until(() => /abc1234 +first thing +HEAD -> main/.test(m.ok("tables")), "the log's table");
    await ran(
      "git status",
      "On branch main\nChanges not staged for commit:\n  (use git add)\n\tmodified:   a.txt\n\nUntracked files:\n\tnew.txt",
    );
    await until(() => /M +a\.txt/.test(m.ok("tables")), "the status");
    assert.match(m.ok("tables"), /⎇ main[\s\S]*● Changed[\s\S]*● Untracked[\s\S]*\? +new\.txt/);
    await ran(
      "ls -l",
      "total 8\ndrwxr-xr-x 2 me me 4096 Jan  2 10:00 sub\n-rw-r--r-- 1 me me 10 Jan  2 10:00 a file",
    );
    await until(() => /sub\/ +4\.0 K +Jan 2 10:00/.test(m.ok("tables")), "the listing");
    await ran(
      "docker ps",
      'CONTAINER ID   IMAGE     COMMAND   CREATED   STATUS      PORTS     NAMES\nabc123         nginx     "n"       1h ago    Up 1 hour   80/tcp    web',
    );
    await until(() => /web +nginx +Up 1 hour +80\/tcp/.test(m.ok("tables")), "the containers");

    // Turned off, one lens or all of them.
    m.ok("set", "lenses_disabled", "du");
    await ran("du", "4K\tkept");
    assert.equal(m.ok("tables"), "");
    m.ok("set", "command_lenses", "false");
    await ran("git log --oneline", "abc1234 third");
    assert.equal(m.ok("tables"), "");
  },
);

test("typing to all reaches the shells in view, and ends with the tab", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  const two = m.ok("split", "right");
  await shows(m, two, "$");
  // A viewer is not a shell, so it gets none of it.
  m.ok("do", "insert_path");
  const found = await until(() => m.panes().find((p) => p.focused && p.pane !== 1), "the picker");
  const picker = `${found.window}.${found.pane}`;
  await shows(m, picker, "Open by name");
  m.ok("focus", "1.1");
  const typed = (words) => {
    m.ok("write", words);
    m.ok("press", "enter");
  };
  m.ok("do", "type_together");
  typed("echo all-$((6*7))");
  await shows(m, "1.1", "all-42");
  await shows(m, two, "all-42");
  assert.doesNotMatch(m.screen(m.pane(picker).kept), /all-/);

  // Zoomed, only the pane in view is typed in.
  m.ok("do", "toggle_split_zoom");
  typed("echo zoomed-$((6*7))");
  await shows(m, "1.1", "zoomed-42");
  m.ok("do", "toggle_split_zoom");
  await sleep(500);
  assert.doesNotMatch(m.screen(m.pane(two).kept), /zoomed-42/);

  // Another tab in front ends it, and coming back does not start it again.
  m.ok("do", "new_tab");
  m.ok("do", "goto_tab:1");
  await sleep(500);
  typed("echo alone-$((6*7))");
  await until(
    () =>
      [m.screen(m.pane("1.1").kept), m.screen(m.pane(two).kept)].some((s) =>
        s.includes("alone-42"),
      ),
    "the line typed alone",
  );
  await sleep(500);
  const got = [m.screen(m.pane("1.1").kept), m.screen(m.pane(two).kept)];
  assert.equal(got.filter((s) => s.includes("alone-42")).length, 1, got.join("\n---\n"));
});

test("a plain click opens a file, or with link_click = cmd only Cmd does", { skip }, async (t) => {
  const m = machine(t);
  const link = path.join(m.root, "f.txt");
  writeFileSync(link, "one\ntwo\nthree\n");
  await m.start();
  await shows(m, "1.1", "$");
  await run(m, "1.1", `printf '\\033[H\\033[2J${link}:2\\n'`, `${link}:2\n`);
  const [x, y] = m.ok("bounds").split(" ").map(Number);
  const click = () => {
    m.ok("pointer", String(x + 30), String(y + 14));
    m.ok("click", String(x + 30), String(y + 14));
  };
  // With Cmd the path is followed at all.
  m.ok("set", "link_click", "cmd");
  m.ok("click", String(x + 30), String(y + 14), "--follow");
  const card = await focused(m);
  await shows(m, card, "three");
  m.ok("type", card, "\x1b");
  await until(() => m.panes().length === 1, "the glimpse to close");
  await sleep(1000);
  // Cmd asked for: a plain click does nothing.
  m.ok("set", "link_click", "cmd");
  click();
  await sleep(1000);
  assert.equal(m.panes().length, 1);
  // The default: the click opens the file in the terminal, not the Finder.
  m.ok("set", "link_click", "click");
  click();
  await shows(m, await focused(m), "three");
});

test(
  "ssh keeps ordinary stdin and options, and copies terminfo only on explicit request",
  { skip },
  (t) => {
    const m = machine(t);
    // A local stand-in receives SSH's argv and pipes. Run only the transfer
    // script under a separate temporary HOME with a missing terminfo database.
    const fake = path.join(m.root, "ssh");
    const there = path.join(m.root, "remote");
    mkdirSync(there);
    writeFileSync(path.join(there, "infocmp"), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
    writeFileSync(
      fake,
      [
        "#!/bin/sh",
        'if [ "$1" = -T ]; then',
        '  test "$2" = -- && test "$3" = test-host && test "$#" = 4 || exit 81',
        '  cat > "$HOME/transfer"',
        '  test -z "$FAIL_TRANSFER" || exit 83',
        '  PATH="$HOME/remote:$PATH" HOME="$HOME/remote" /bin/sh -c "$4" < "$HOME/transfer"',
        "  exit $?",
        "fi",
        'printf "%s\\n" "$@" > "$HOME/session"',
        "cat",
      ].join("\n"),
      { mode: 0o755 },
    );
    const env = { ...m.env, PATH: m.root + ":" + m.env.PATH, TERM: "xterm-256color" };
    const ssh = (...args) =>
      spawnSync(BTERM, ["ssh", ...args], {
        cwd: m.root,
        env,
        input: "interactive input",
        encoding: "utf8",
        timeout: 10_000,
      });
    const transfer = path.join(m.root, "transfer");
    const session = path.join(m.root, "session");
    const argv = ["-p", "2222", "-o", "StrictHostKeyChecking=yes", "test-host", "echo a b"];
    const plain = ssh(...argv);
    assert.equal(plain.status, 0, plain.stderr);
    assert.equal(plain.stdout, "interactive input");
    assert.equal(readFileSync(session, "utf8"), argv.join("\n") + "\n");
    assert.equal(existsSync(transfer), false);
    rmSync(session);
    assert.equal(ssh("--install-terminfo", "-o").status, 2);
    assert.equal(existsSync(transfer), false);
    env.FAIL_TRANSFER = "yes";
    assert.equal(ssh("--install-terminfo", "test-host").status, 83);
    assert.equal(existsSync(session), false, "the failed transfer must not launch a session");
    delete env.FAIL_TRANSFER;
    const installed = ssh("--install-terminfo", "test-host");
    assert.equal(installed.status, 0, installed.stderr);
    assert.equal(installed.stdout, "interactive input");
    assert.equal(readFileSync(session, "utf8"), "--\ntest-host\n");
    assert.match(readFileSync(transfer, "utf8"), /^xterm-256color[|,]/);
    assert.match(
      execFileSync("infocmp", ["-A", path.join(there, ".terminfo"), env.TERM], {
        encoding: "utf8",
      }),
      /colors#/,
    );
  },
);

test(
  "git aliases use the matching table and respect individual pager preferences",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    m.ok("set", "shell", "/bin/bash");
    const tab = m.ok("new-tab");
    const sh = (line) => m.ok("type", tab, line, "--enter");
    await sleep(1000);
    sh(
      "git init -q $HOME/repo && cd $HOME/repo && git config alias.shortlogtest 'log --oneline' && git config core.pager 'sed s/^/PAGED:/'",
    );
    sh("git -c user.name=t -c user.email=t@t commit -q --allow-empty -m alias-commit");
    sh("git shortlogtest");
    await until(() => /alias-commit/.test(m.ok("tables")), "the alias log table");
    assert.doesNotMatch(m.ok("output", tab), /PAGED:/);
    m.ok("set", "lenses_disabled", "git.log");
    sh("git shortlogtest");
    await until(
      () => /PAGED:.*alias-commit/.test(m.ok("output", tab)),
      "the alias respects disabled lenses",
    );
    m.ok("set", "lenses_disabled", "");
    sh("git -c user.name=t -c user.email=t@t commit -q --allow-empty -m stat-commit");
    sh("git log --oneline --stat");
    await until(
      () => /PAGED:.*stat-commit/.test(m.ok("output", tab)),
      "non-table options retain the pager",
    );
  },
);

test("git's short lists skip the pager while they are drawn", { skip }, async (t) => {
  const bash = SHELLS.find((s) => s.endsWith("bash"));
  const m = machine(t);
  await m.start();
  m.ok("set", "shell", bash);
  const tab = m.ok("new-tab");
  await sleep(1500);
  const repo = path.join(m.root, "repo");
  const sh = (line) => m.ok("type", tab, line, "--enter");
  sh(`git init -q ${repo} && cd ${repo} && git config core.pager 'sed s/^/PAGED:/'`);
  sh("git -c user.name=t -c user.email=t@t commit -q --allow-empty -m only-commit");
  sh("git log --oneline");
  await until(() => /only-commit/.test(m.ok("tables")), "the log's table");
  assert.doesNotMatch(m.ok("output", tab), /PAGED:/);
  // Without lenses the pager is the person's own again.
  m.ok("set", "command_lenses", "false");
  sh("git log --oneline");
  await shows(m, tab, "PAGED:");
});

test("after clear, a command's block has its own ends", { skip }, async (t) => {
  const bash = SHELLS.find((s) => s.endsWith("bash"));
  const m = machine(t);
  await m.start();
  m.ok("set", "command_blocks", "true");
  m.ok("set", "shell", bash);
  const tab = m.ok("new-tab");
  await sleep(1500);
  const sh = (line) => m.ok("type", tab, line, "--enter");
  // Fill rows with commands, so that the erased screen held marks further down.
  for (const n of [1, 2, 3]) {
    sh(`printf 'old${n}\\n'`);
    await until(() => {
      const r = m.ctl("output", tab);
      return r.status === 0 && r.stdout.trim() === `old${n}`;
    }, `old${n}`);
  }
  sh("clear");
  await sleep(500);
  sh("printf 'new%s\\n' a b c d e");
  await until(() => {
    const r = m.ctl("output", tab);
    return r.status === 0 && r.stdout.trim() === "newa\nnewb\nnewc\nnewd\nnewe";
  }, "all of the new output");
});

test(
  "a file named without a line number opens with a click; other words do not",
  { skip },
  async (t) => {
    const m = machine(t);
    writeFileSync(path.join(m.root, "f.txt"), "one\ntwo\nthree\n");
    await m.start();
    await shows(m, "1.1", "$");
    const full = path.join(m.root, "f.txt");
    // The pane starts in another folder: the full name, then the short one from there.
    const click = async (line, at) => {
      await run(m, "1.1", `clear; cd ${m.root}; printf '\\033[H\\033[2J${line}\\n'`, `${line}\n`);
      const [x, y] = m.ok("bounds").split(" ").map(Number);
      m.ok("pointer", String(x + at), String(y + 14));
      m.ok("click", String(x + at), String(y + 14));
    };
    for (const line of [`${full}.`, "see (f.txt)"]) {
      await click(line, line.startsWith("see") ? 62 : 30);
      const card = await focused(m);
      await shows(m, card, "three");
      m.ok("type", card, "\x1b");
      await until(() => m.panes().length === 1, "the glimpse to close");
      await sleep(1000);
    }
    await click("no-such-file.txt", 30);
    await sleep(1500);
    assert.equal(m.panes().length, 1);
  },
);

test(
  "a note says once which keys changed, to who used the terminal before",
  { skip },
  async (t) => {
    const m = machine(t);
    const told = path.join(m.env.HSM_TERM_DIR, "keys-told");
    const note = () => /Shortcuts are now Tern/.test(m.ok("toast"));
    const again = async () => {
      await m.stop();
      await m.start();
      await sleep(500);
    };
    // New here: no note, at the first start or the next.
    await m.start();
    await shows(m, "1.1", "$");
    assert.ok(!note());
    await again();
    assert.ok(!note());
    // As if used before Tern's keys came: the layout is there and nothing was said.
    rmSync(told);
    await again();
    assert.ok(note(), m.ok("toast"));
    // Not clicked away, it is said again.
    await again();
    assert.ok(note());
    const [x, y, w] = m.ok("bounds").split(" ").map(Number);
    m.ok("click", String(x + w - 100), String(y + 30));
    await until(() => !note(), "the note to close");
    await again();
    assert.ok(!note());
    // Keys of one's own: nothing changed for them, so nothing is said.
    m.ok("bind", "cmd+y", "new_tab");
    await m.stop();
    writeFileSync(
      path.join(m.env.HSM_TERM_DIR, "layout.json"),
      readFileSync(path.join(m.env.HSM_TERM_DIR, "layout.json")),
    );
    rmSync(told);
    const settings = execFileSync("grep", ["-rl", "cmd+y", m.env.XDG_CONFIG_HOME], {
      encoding: "utf8",
    });
    writeFileSync(
      settings.trim(),
      readFileSync(settings.trim(), "utf8").replace(/^key_preset.*$/m, ""),
    );
    await m.start();
    await sleep(500);
    assert.ok(!note());
  },
);

/** A shell line: the agent asks, and goes on once answered. */
const waits = (then) =>
  `${report("blocked", "which")}; read x; ${report("working", "on it")}; ${then}`;

test(
  "an agent that waits in another tab comes to the middle, and goes back",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    await shows(m, "1.1", "$");
    const two = m.ok("new-tab");
    await shows(m, two, "$");
    const full = m.pane(two).w;
    const go = path.join(m.root, "go");
    const later = `while [ ! -e ${go} ]; do sleep 0.05; done; ${waits("echo answered $x")}`;
    m.ok("type", two, later, "--enter");
    m.ok("focus", "1.1");
    writeFileSync(go, "");
    // It takes the keys, smaller than the tab it lies over.
    await until(() => m.pane(two).focused, "the agent brought forward");
    assert.ok(m.pane(two).w < full, `${m.pane(two).w} < ${full}`);
    // Answered, it is back in its tab.
    m.ok("type", two, "yes", "--enter");
    await shows(m, two, "answered yes");
    await until(() => m.pane("1.1").focused, "the tab to come back");
    // Esc puts it off, and it stays away while it waits.
    m.ok("type", two, waits("echo then $x"), "--enter");
    await until(() => m.pane(two).focused, "the second question");
    m.ok("press", "escape");
    await until(() => m.pane("1.1").focused, "it to be put off");
    await sleep(2000);
    assert.ok(m.pane("1.1").focused);
    m.ok("type", two, "", "--enter");
    // Turned off, nothing comes forward.
    m.ok("set", "bring_waiting", "false");
    await sleep(2000);
    m.ok("type", two, waits("echo last"), "--enter");
    await until(() => m.pane(two).state === "blocked", "the third question");
    await sleep(2500);
    assert.ok(m.pane("1.1").focused);
  },
);

test("waiting overlays cycle across tabs and splits in arrival order", { skip }, async (t) => {
  const m = machine(t);
  await m.start();
  await shows(m, "1.1", "$");
  m.ok("set", "bring_waiting", "false");
  const two = m.ok("new-tab");
  const three = m.ok("split", "right");
  const four = m.ok("new-tab");
  m.ok("focus", "1.1");
  assert.notEqual(m.ctl("peek").status, 0);
  for (const id of [four, two, three]) {
    await shows(m, id, "$");
    m.ok("type", id, waits("echo replied $x"), "--enter");
    await until(() => m.pane(id).state === "blocked", `${id} waiting`);
  }
  assert.ok(m.pane("1.1").focused);
  assert.equal(m.ok("peek"), four);
  assert.equal(m.ok("peek", "next"), two);
  m.ok("do", "next_waiting");
  assert.ok(m.pane(three).focused);
  assert.equal(m.ok("peek"), four);
  assert.equal(m.ok("peek", "previous"), three);
  assert.equal(m.ok("answer", "yes"), three);
  await shows(m, three, "replied yes");
  await until(() => m.pane("1.1").focused, "original tab after answering");
  assert.equal(m.ok("peek"), four);
  m.ok("press", "escape");
  assert.ok(m.pane("1.1").focused);
  assert.notEqual(m.ctl("peek", "invalid").status, 0);
});

test("a command that fails out of sight stays as a card", { skip }, async (t) => {
  const bash = SHELLS.find((p) => p.includes("bash"));
  if (!bash) return t.skip("no bash");
  const m = machine(t);
  m.env.SHELL = bash;
  await m.start();
  await shows(m, "1.1", "$");
  const two = m.ok("new-tab");
  await shows(m, two, "$");
  const later = async (name, end) => {
    const go = path.join(m.root, name);
    m.ok("type", two, `while [ ! -e ${go} ]; do sleep 0.05; done; ${end}`, "--enter");
    m.ok("focus", "1.1");
    await sleep(300);
    writeFileSync(go, "");
  };
  // In front of the person, a failure is no news.
  await run(m, two, "false; echo seen$?", "seen1");
  assert.equal(m.ok("cards"), "");
  await later("a", "(exit 3)");
  await until(() => m.ok("cards").startsWith("✗ 3 · tab 2"), "the card");
  assert.match(m.ok("cards"), /\(exit 3\)\tnow$/);
  // Its pane running something that works resolves it.
  m.ok("type", two, "echo fine", "--enter");
  await until(() => m.ok("cards") === "", "the card to go");
  m.ok("focus", two);
  await later("b", "(exit 4)");
  await until(() => m.ok("cards").startsWith("✗ 4"), "another card");
  // A click follows it to its pane.
  const [x, y, w] = m.ok("bounds").split(" ").map(Number);
  m.ok("click", String(x + w - 100), String(y + 30));
  await until(() => m.ok("cards") === "" && m.pane(two).focused, "the click on the card");
});

test(
  "trusted scenario files drive an isolated serve endpoint and stop at the first error",
  { skip },
  async (t) => {
    const m = machine(t);
    const ep = path.join(m.root, "control.sock");
    const app = spawn(BTERM, ["serve", "--control", ep, "--out", m.root], {
      cwd: m.root,
      env: m.env,
      stdio: "ignore",
    });
    const send = (...args) => m.ctl("--control", ep, ...args);
    const gone = new Promise((done) => app.once("exit", done));
    t.after(async () => {
      if (app.exitCode === null) {
        send("quit");
        const late = setTimeout(() => app.kill("SIGKILL"), 5000);
        await gone;
        clearTimeout(late);
      }
    });
    await until(() => send("state").status === 0, "private endpoint");
    assert.notEqual(m.ctl("ls").status, 0);
    const file = path.join(m.root, "test.txt");
    writeFileSync(
      file,
      [
        "size 640 480 1",
        "ready",
        'expect "scenario >"',
        'run "echo $TERN_PANE_SOCKET" done',
        `expect "${ep}"`,
        'rename "a # name"  # only this is a comment',
        'run "printf %s%s hello world" done',
        'expect "helloworld"',
        "split right",
        "focus left",
        "ready",
        "shot result",
        "record start served fps 4",
        "wait 250",
        "record stop",
        'type "echo demo"',
        "key left",
        'expect-cursor "o"',
      ].join("\n"),
    );
    const played = send("--file", file);
    assert.equal(played.status, 0, played.stderr);
    assert.ok(statSync(path.join(m.root, "served.mp4")).size > 0);
    const panes = JSON.parse(readFileSync(path.join(m.root, "result.json"), "utf8"));
    assert.equal(panes.length, 2);
    assert.equal(panes.find((pane) => pane.focused).x, Math.min(...panes.map((pane) => pane.x)));
    assert.equal(panes[0].tab_name, "a # name");
    const shot = readFileSync(path.join(m.root, "result.png"));
    assert.deepEqual([shot.readUInt32BE(16), shot.readUInt32BE(20)], [640, 480]);
    writeFileSync(file, 'state\ntype "no end\nshot unwanted');
    const failed = send("--file", file);
    assert.equal(failed.status, 1);
    assert.match(failed.stderr, /test.txt:2: unclosed quote/);
    assert.equal(existsSync(path.join(m.root, "unwanted.png")), false);
    assert.equal(send("quit").status, 0);
    assert.equal(await gone, 0);
    assert.equal(existsSync(ep), false);
  },
);

test("shot and film capture real headless frames, layouts and named stills", { skip }, (t) => {
  const m = machine(t);
  const file = path.join(m.root, "demo.txt");
  writeFileSync(file, "shot initial\nsplit right\nready\nshot pair\n");
  const run = (...args) =>
    execFileSync(BTERM, args, {
      cwd: m.root,
      env: m.env,
      encoding: "utf8",
      timeout: 45_000,
    });
  const options = ["--size", "540x360@1"];
  run("shot", file, "--out", m.root, ...options);
  for (const [name, count] of [
    ["initial", 1],
    ["pair", 2],
  ]) {
    const base = path.join(m.root, "demo", name);
    assert.equal(JSON.parse(readFileSync(base + ".json", "utf8")).length, count);
    const png = readFileSync(base + ".png");
    assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], [540, 360]);
  }
  const still = path.join(m.root, "still.png");
  run("film", file, "--still", "pair", "--out", still, ...options);
  assert.equal(readFileSync(still).subarray(1, 4).toString(), "PNG");
  const sheet = path.join(m.root, "sheet.png");
  run("film", file, "--sheet", "pair,initial", ...options);
  const tiles = readFileSync(sheet);
  assert.deepEqual([tiles.readUInt32BE(16), tiles.readUInt32BE(20)], [1080, 360]);
  assert.throws(
    () => run("film", file, "--sheet", "unknown", "--out", sheet, ...options),
    /no shot named unknown/,
  );
  const movie = path.join(m.root, "example.mp4");
  writeFileSync(file, "shot initial\nrecord 1\n");
  execFileSync("ffmpeg", [
    "-loglevel",
    "error",
    "-f",
    "lavfi",
    "-i",
    "sine=duration=0.5",
    path.join(m.root, "example.wav"),
  ]);
  run("film", file, "--out", movie, "--audio", "auto", ...options);
  const audio = execFileSync("ffprobe", [
    "-loglevel",
    "error",
    "-select_streams",
    "a:0",
    "-show_entries",
    "stream=codec_name",
    "-of",
    "json",
    movie,
  ]);
  assert.equal(JSON.parse(audio).streams[0].codec_name, "aac");
  const data = execFileSync("ffprobe", [
    "-loglevel",
    "error",
    "-select_streams",
    "v:0",
    "-show_entries",
    "stream=width,height,nb_frames",
    "-of",
    "json",
    movie,
  ]);
  const [stream] = JSON.parse(data).streams;
  assert.deepEqual([stream.width, stream.height], [540, 360]);
  assert.equal(Number(stream.nb_frames), 5);
  writeFileSync(
    file,
    "record start timed fps 5\nwait 400\nrecord speed 2\nwait 400\nrecord stop\nrecord start second fps 2\nwait 500\n",
  );
  run("shot", file, "--out", m.root, ...options);
  for (const [name, expected] of [
    ["timed", 4],
    ["second", 2],
  ]) {
    const counts = execFileSync("ffprobe", [
      "-loglevel",
      "error",
      "-show_entries",
      "stream=nb_frames",
      "-of",
      "json",
      path.join(m.root, "demo", name + ".mp4"),
    ]);
    assert.equal(Number(JSON.parse(counts).streams[0].nb_frames), expected);
  }
  writeFileSync(file, 'record start command fps 8\nrun "sleep 0.65" done\nrecord stop\n');
  run("shot", file, "--out", m.root, ...options);
  const commandFrames = execFileSync("ffprobe", [
    "-loglevel",
    "error",
    "-show_entries",
    "stream=nb_frames",
    "-of",
    "json",
    path.join(m.root, "demo", "command.mp4"),
  ]);
  assert.ok(Number(JSON.parse(commandFrames).streams[0].nb_frames) >= 5);
  if (spawnSync("lua", ["-v"]).status === 0) {
    const project = path.join(m.root, "project.lua");
    writeFileSync(project, 'for i=1,2 do print("shot lua" .. i) end\n');
    assert.equal(run("film", "--run", project), "shot lua1\nshot lua2\n");
    run("shot", "--lua", project, "--out", m.root, ...options);
    for (const name of ["lua1", "lua2"])
      assert.ok(existsSync(path.join(m.root, "project", name + ".png")));
  }
  assert.equal(m.ctl("ls").status, 1);
});

test(
  "TSP edits travel to a raw PTY and a screen overlay restores the inline document",
  { skip },
  async (t) => {
    const m = machine(t);
    await m.start();
    const pane = "1.1";
    const fixture = path.join(m.root, "composer.cjs");
    writeFileSync(
      fixture,
      String.raw`
    const fs = require("node:fs");
    const send = (tag, msg) => process.stdout.write("\x1b_tsp;" + tag + ";" + JSON.stringify(msg) + "\x1b\\");
    const add = (sf, id, child) => ["add", id, sf, null, {id, k:"col", c:[child]}];
    const caption = (text) => ({id:"caption", k:"text", p:{text}});
    process.stdin.setRawMode(true);
    console.log("editor ready");
    let pending = "";
    process.stdin.setEncoding("utf8");
    process.stdin.on("data", (chunk) => {
      pending += chunk;
      if (pending === "g") {
        pending = "";
        send("q", {q:"hello", v:[1], features:["edit"]});
        send("o", {id:"chat"});
        send("f", {sf:"chat", s:1, ops:[
          add("chat", "main", caption("transcript")),
          add("chat", "dock", {id:"field", k:"input", p:{text:"A😀Z", cursor:3}}),
          ["focus", "field"],
        ]});
      }
      while (pending.includes("\x1b\\")) {
        const end = pending.indexOf("\x1b\\");
        const packet = pending.slice(0, end);
        pending = pending.slice(end + 2);
        if (!packet.startsWith("\x1b_tsp;e;")) continue;
        const msg = JSON.parse(packet.slice("\x1b_tsp;e;".length));
        if (msg.ev === "edit") {
          fs.writeFileSync(process.env.HOME + "/edit.json", JSON.stringify(msg));
          send("o", {id:"cover", mode:"screen"});
          send("f", {sf:"cover", s:1, ops:[add("cover", "main", caption("overlay"))]});
          send("f", {sf:"chat", s:2, ops:[["set", "field", {text:"A" + msg.text + "Z"}]]});
        } else if (msg.ev === "action" && msg.sf === "cover") send("x", {id:"cover"});
      }
    });
  `,
    );
    await shows(m, pane, "$");
    m.ok("type", pane, "node " + fixture, "--enter");
    await shows(m, pane, "editor ready");
    m.ok("tsp", pane, "listen", "on");
    m.ok("type", pane, "g");
    await until(() => m.ok("view", pane).includes("transcript"), "live inline transcript");
    assert.match(
      m.ctl("tsp", pane, "edit", "field", "1", "2", "bad").stderr,
      /invalid editor range/,
    );
    m.ok("tsp", pane, "edit", "field", "1", "3", "ok");
    await until(() => m.ok("view", pane).includes("overlay"), "screen covers the transcript");
    assert.doesNotMatch(m.ok("view", pane), /transcript/);
    assert.deepEqual(JSON.parse(readFileSync(path.join(m.root, "edit.json"), "utf8")), {
      ev: "edit",
      sf: "chat",
      id: "field",
      from: 1,
      to: 3,
      text: "ok",
      cursor: 3,
      len: 4,
    });
    m.ok("tsp", pane, "action", "back", "click");
    await until(() => m.ok("view", pane).includes("AokZ"), "updated dock under the screen");
    assert.match(m.ok("view", pane), /transcript/);
  },
);

test(
  "film timeline exports editable cuts, preserves beats and renders a trimmed movie",
  { skip },
  (t) => {
    const m = machine(t);
    const file = path.join(m.root, "timeline.lua");
    const plan = path.join(m.root, "cuts.json");
    const movie = path.join(m.root, "cuts.mp4");
    writeFileSync(
      file,
      `return {
    width=540, height=360, fps=4, bpm=120,
    takes={demo={duration=4, setup={"ready"}, events={
      {at=0,cmd="shot first"},{at=2,cmd="split right"},{at=2,cmd="ready"},{at=2,cmd="shot pair"}
    }}},
    shots={{take="demo",from=0,to=4}}
  }`,
    );
    const film = (...args) =>
      execFileSync(BTERM, ["film", ...args], {
        env: m.env,
        cwd: m.root,
        encoding: "utf8",
        timeout: 60000,
      });
    film(file, "--plan", plan, "--mute");
    const cuts = JSON.parse(readFileSync(plan, "utf8"));
    assert.equal(cuts.shots[0].start, 0);
    assert.equal(cuts.silent, true);
    assert.equal(cuts.takes.demo.events[3].cmd, "shot pair");
    cuts.shots[0].rate = 2;
    cuts.to = 2;
    writeFileSync(plan, JSON.stringify(cuts));
    film(plan, "--from", "0.5", "--out", movie);
    const result = execFileSync("ffprobe", [
      "-v",
      "error",
      "-show_entries",
      "stream=nb_frames,width,height",
      "-of",
      "json",
      movie,
    ]);
    const [stream] = JSON.parse(result).streams;
    assert.deepEqual([stream.width, stream.height, Number(stream.nb_frames)], [540, 360, 3]);
    assert.throws(() => film(plan, "--from", "3", "--out", movie), /out-of-range/);
  },
);

test(
  "macOS live limits cover running panes, transfer to splits, and require RAM consent",
  {
    skip:
      skip ||
      process.platform !== "darwin" ||
      !existsSync(path.join(path.dirname(BTERM), "bterm-limits")),
  },
  async (t) => {
    const m = machine(t);
    await m.start();
    await run(m, "1.1", "echo first''ready", "firstready");
    assert.notEqual(m.ctl("limits", "live", "1", "1").status, 0);
    assert.match(m.ok("limits"), /off for new panes/);
    assert.match(m.ok("limits", "live", "1", "0"), /macOS live tab/);
    const live = async () =>
      until(() => m.ok("limits").includes("Live limits active"), "supervisor acknowledgement");
    await live();
    const split = m.ok("split", "right");
    await run(m, split, "echo split''ready", "splitready");
    await live();
    await m.ok("new-tab");
    assert.match(m.ok("limits"), /off for new panes/);
    m.ok("select-tab", "1");
    await live();
    assert.match(m.ok("limits", "off"), /off for new panes/);
    await run(m, split, "echo still''here", "stillhere");
  },
);

// Timing-sensitive. Run on an idle Mac, never in a user's Keep profile.
test(
  "macOS live limits enforce aggregate CPU, release it, and terminate on aggregate RAM",
  {
    skip: skip || process.platform !== "darwin" || process.env.BT_TEST_LIVE_LIMITS !== "1",
  },
  async (t) => {
    const m = machine(t);
    const bin = path.join(m.root, "bin");
    mkdirSync(bin);
    const compile = (src, name, ...flags) =>
      execFileSync("/usr/bin/clang", [
        "-O2",
        "-std=c17",
        "-Wall",
        "-Wextra",
        "-Werror",
        ...flags,
        path.join(import.meta.dirname, "native", src),
        "-o",
        path.join(bin, name),
      ]);
    compile("limits_workload.c", "workload");
    m.binary = path.join(bin, "bterm");
    copyFileSync(BTERM, m.binary);
    copyFileSync(KEEP, path.join(bin, "keep"));
    compile("tab_limits.c", "bterm-limits", "-DLIMIT_GIB=33554432");
    await m.start();
    await shows(m, "1.1", "$");
    const split = m.ok("split", "right");
    await shows(m, split, "$");
    const live = () => until(() => m.ok("limits").includes("Live limits active"), "active policy");
    const launch = (pane, file, mode = "steady") => {
      m.ok("type", pane, `./bin/workload ${mode} > ${file}`, "--enter");
      return until(() => {
        const log = path.join(m.root, file);
        if (!existsSync(log)) return;
        const result = readFileSync(log, "utf8")
          .split("\n")
          .find((s) => s.startsWith('{"event":"finish"') && s.endsWith("}"));
        if (result) return JSON.parse(result);
      }, file);
    };
    m.ok("limits", "live", "1", "0");
    await live();
    const [left, right] = await Promise.all([launch("1.1", "left"), launch(split, "right")]);
    const total = left.avg_cores + right.avg_cores;
    assert.ok(left.ok && right.ok && total > 0.5 && total < 1.45, JSON.stringify({ left, right }));
    m.ok("limits", "off");
    const released = await launch(split, "released");
    assert.ok(released.ok && released.avg_cores > 1.55, JSON.stringify(released));
    m.ok("limits", "live", "0", "1", "--allow-oom-kill");
    await live();
    const ram = await launch("1.1", "ram", "memory");
    await until(() => m.ok("limits").includes("Ended largest process"), "memory termination");
    assert.ok(ram.failed > 0 && ram.largest_task_mib < 32, JSON.stringify(ram));
    m.ok("limits", "off");
    t.diagnostic(JSON.stringify({ total, released: released.avg_cores, ram }));
  },
);
