// Drives the built program as a person would, in a terminal that `keep` holds.
// Build both in the terminal workspace and set KEEP_BIN and LOOK_BIN. See README.md.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import vm from "node:vm";
import { createSocket } from "node:dgram";
import { once } from "node:events";
import { readAnswer, sealed, webCall } from "../keep/webcall.mjs";

const here = import.meta.dirname;
const LOOK = process.env.LOOK_BIN ?? path.join(here, "look");
const KEEP = process.env.KEEP_BIN ?? path.join(here, "../keep/keep");
const base = realpathSync(mkdtempSync("/tmp/look"));
const env = {
  ...process.env,
  HSM_KEEP_DIR: path.join(base, "k"),
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_SYSTEM: "/dev/null",
  TERM: "xterm-256color",
};
for (const k of ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_EDITOR"]) delete env[k];
const names = [];
after(() => {
  for (const n of names) spawnSync(KEEP, ["end", n], { env });
  rmSync(base, { recursive: true, force: true });
});

const keep = (...args) => spawnSync(KEEP, args, { env, encoding: "utf8" });
const git = (dir, ...args) => execFileSync("git", ["-C", dir, ...args], { env, encoding: "utf8" });

/** The viewer in a terminal of its own. */
function open(name, ...args) {
  return start(name, [LOOK, ...args]);
}

/** The viewer with these in its environment. */
function openWith(name, extra, ...args) {
  const set = Object.entries(extra).map(([k, v]) => `${k}=${v}`);
  return start(name, ["env", ...set, LOOK, ...args]);
}

function start(name, words) {
  names.push(name);
  const r = keep("start", name, "--size", "90x20", "--", ...words);
  assert.equal(r.status, 0, r.stderr);
  const see = (text) => {
    const w = keep("wait", name, "--text", text, "--timeout", "6");
    assert.equal(w.status, 0, `no “${text}” on:\n${keep("show", name).stdout}${w.stderr}`);
  };
  return {
    see,
    type: (t) => keep("type", name, t),
    press: (...k) => keep("press", name, ...k),
    screen: () => keep("show", name).stdout,
  };
}

function repo(name) {
  const dir = path.join(base, name);
  mkdirSync(path.join(dir, "sub"), { recursive: true });
  git(dir, "init", "-q");
  git(dir, "config", "user.name", "T");
  git(dir, "config", "user.email", "t@example.invalid");
  writeFileSync(path.join(dir, "a.txt"), "one\ntwo\n");
  writeFileSync(path.join(dir, "sub/b.txt"), "deep\n");
  writeFileSync(path.join(dir, ".secret"), "x\n");
  git(dir, "add", "-A");
  git(dir, "commit", "-qm", "First words");
  return dir;
}

test("walks folders, reads a file, finds words and goes back up", () => {
  const dir = repo("files");
  const w = open("files", dir);
  w.see("a.txt");
  assert.match(w.screen(), /sub\/\n.*a\.txt/);
  assert.doesNotMatch(w.screen(), /\.secret|\.git/);
  w.type(".");
  w.see(".secret");
  w.type(".");
  w.press("enter");
  w.see("b.txt");
  w.press("enter");
  w.see("1  deep");
  w.type("/nothing");
  w.press("enter");
  w.see("“nothing” is not here");
  w.press("left", "left");
  w.see("a.txt");
  w.press("left");
  w.see("files/");
  w.type("q");
  // The input acknowledgement precedes the viewer's exit and keeper cleanup.
  until(() => {
    const list = keep("list");
    assert.equal(list.status, 0, list.stderr);
    return list.stdout === "";
  });
});

test("the file list follows the focused pane of its own window", () => {
  const dir = path.join(base, "follow");
  mkdirSync(dir);
  writeFileSync(path.join(dir, "same-window.txt"), "");
  const panes = [
    { window: 1, kept: "other", focused: true, cwd: base },
    { window: 2, kept: "follow-owner", focused: false, cwd: base },
    { window: 2, kept: "shell", focused: true, cwd: dir },
  ];
  const bterm = path.join(dir, "bterm");
  writeFileSync(bterm, `#!/bin/sh\necho '${JSON.stringify(panes)}'\n`, { mode: 0o755 });
  const w = openWith("follow-owner", { HSM_BTERM: bterm });
  w.see("same-window.txt");
  w.type("P");
  w.see("pinned");
  const moved = path.join(base, "moved");
  mkdirSync(moved);
  writeFileSync(path.join(moved, "following-again.txt"), "");
  panes[2].cwd = moved;
  writeFileSync(bterm, `#!/bin/sh\necho '${JSON.stringify(panes)}'\n`);
  writeFileSync(path.join(dir, "still-pinned.txt"), "");
  w.see("still-pinned.txt");
  w.type("P");
  w.see("following-again.txt");
  assert.doesNotMatch(w.screen(), /still-pinned/);
  w.type("q");
});

test("expands nested folders in place and keeps actions and ordering local to each branch", () => {
  const dir = path.join(base, "tree");
  const nested = path.join(dir, "branch", "sub");
  mkdirSync(nested, { recursive: true });
  writeFileSync(path.join(dir, "root.txt"), "");
  writeFileSync(path.join(nested, "a.txt"), "nested text\n");
  writeFileSync(path.join(nested, "b.txt"), "");
  const w = openWith("tree", { HOME: dir }, dir);
  w.see("branch/");
  assert.doesNotMatch(w.screen(), /sub\//);
  w.type("z");
  w.see("sub/");
  w.press("down");
  w.type("z");
  w.see("a.txt");
  assert.match(w.screen(), /▾ branch\/\n\s+▾ sub\/\n\s+a\.txt\n\s+b\.txt\nroot\.txt/);
  w.press("down", "enter");
  w.see("1  nested text");
  w.press("left");
  w.type("ooo");
  w.see("your order");
  w.type("J");
  until(() => /b\.txt\n\s+a\.txt/.test(w.screen()));
  assert.equal(readFileSync(path.join(dir, ".look-order"), "utf8"), `${nested}\tb.txt\ta.txt\n`);
  w.press("home");
  w.type("z");
  until(() => !w.screen().includes("sub/"));
  w.type("z");
  w.see("b.txt");
  w.type("Z");
  until(() => !w.screen().includes("sub/"));
  w.type("z");
  w.see("sub/");
  assert.doesNotMatch(w.screen(), /b\.txt/);
  w.type("q");
});

test("waiting cards include the focused pane of another window and skip themselves", () => {
  const panes = [
    { window: 1, pane: 1, kept: "other", focused: true, state: "blocked", said: "job-1" },
    { window: 2, pane: 1, kept: "cards-owner", focused: false, state: "working", said: "myself" },
    { window: 2, pane: 2, kept: "local", focused: true, state: "blocked", said: "job-2" },
  ];
  const bterm = path.join(base, "cards-bterm");
  writeFileSync(bterm, `#!/bin/sh\necho '${JSON.stringify(panes)}'\n`, { mode: 0o755 });
  const w = openWith("cards-owner", { HSM_BTERM: bterm }, "cards", "waiting");
  w.see("job-1");
  w.see("job-2");
  assert.doesNotMatch(w.screen(), /myself/);
  w.type("q");
});

test("mission control asks the terminal once, however many panes there are", () => {
  const panes = [1, 2, 3].map((pane) => ({
    window: 1,
    pane,
    kept: `p${pane}`,
    cwd: "/w",
    tail: [`last line ${pane}`],
  }));
  const bterm = path.join(base, "all-bterm");
  const asked = path.join(base, "all-asked");
  writeFileSync(bterm, `#!/bin/sh\necho "$*" >>'${asked}'\necho '${JSON.stringify(panes)}'\n`, {
    mode: 0o755,
  });
  const w = openWith("all-owner", { HSM_BTERM: bterm }, "cards", "all");
  for (const k of [1, 2, 3]) w.see(`last line ${k}`);
  w.type("q");
  const calls = [...new Set(readFileSync(asked, "utf8").trim().split("\n"))];
  assert.deepEqual(calls, ["ctl ls --json --lines 4"]);
});

test("narrows a folder's list to the names typed", () => {
  const dir = repo("narrow");
  writeFileSync(path.join(dir, "keepme.txt"), "x\n");
  const w = open("narrow", dir);
  w.see("a.txt");
  w.type("tkeep");
  w.see("only “keep”");
  assert.doesNotMatch(w.screen(), /a\.txt/);
  w.press("enter");
  w.press("enter");
  w.see("1  x");
  w.press("left");
  w.see("keepme.txt");
  w.type("t");
  w.press("enter");
  w.see("a.txt");
  w.type("q");
});

test("stages, unstages and commits what is chosen, with the project's hooks", () => {
  const dir = repo("git");
  writeFileSync(path.join(dir, "a.txt"), "one\nthree\n");
  writeFileSync(path.join(dir, "new file.txt"), "fresh\n");
  const editor = path.join(base, "editor");
  writeFileSync(editor, "#!/bin/sh\necho 'From the pane' > \"$1\"\n");
  chmodSync(editor, 0o755);
  git(dir, "config", "core.editor", editor);
  const hook = path.join(dir, ".git/hooks/pre-commit");
  writeFileSync(hook, `#!/bin/sh\necho hook ran\n[ -e '${base}/ok' ]\n`);
  chmodSync(hook, 0o755);

  const w = open("git", "changes", path.join(dir, "sub"));
  w.see("Changed · 1");
  w.see("new file.txt");
  w.press("enter");
  w.see("+three");
  w.press("left");
  w.see("Changed · 1");
  w.type("s");
  w.see("Staged · 1");
  assert.equal(git(dir, "diff", "--cached", "--name-only"), "a.txt\n");
  // The choice went along with the file or stays in the list; go to the staged one.
  w.press("home", "down");
  w.type("s");
  w.see("Changed · 1");
  assert.equal(git(dir, "diff", "--cached", "--name-only"), "");
  w.press("home", "down");
  w.type("s");
  w.see("Staged · 1");
  w.type("c");
  w.see("hook ran");
  w.see("Press a key");
  w.press("space");
  w.see("Nothing was committed");
  writeFileSync(path.join(base, "ok"), "");
  w.type("c");
  w.see("New · 1");
  assert.equal(git(dir, "log", "-1", "--format=%s"), "From the pane\n");
  w.type("l");
  w.see("First words");
  w.press("enter");
  w.see("+three");
  w.type("q");
});

test("sees what others change, and shows a hostile file as text", () => {
  const dir = repo("live");
  writeFileSync(path.join(dir, "bad.txt"), "\x1b]2;owned\x07\x1b[2Jend\n");
  writeFileSync(path.join(dir, "bin.dat"), Buffer.from([1, 0, 2]));
  const w = open("live", dir);
  w.see("bin.dat");
  writeFileSync(path.join(dir, "later.txt"), "");
  w.see("later.txt");
  w.type("/bad");
  w.press("enter", "enter");
  w.see("·]2;owned··[2Jend");
  const about = JSON.parse(keep("list", "--json").stdout).find((a) => a.name === "live");
  assert.notEqual(about.title, "owned");
  w.press("left");
  w.type("/bin.dat");
  w.press("enter", "enter");
  w.see("bin.dat is not text");
});

test("programs that a folder names for showing changes are not started", () => {
  const dir = repo("trap");
  const mark = path.join(base, "started");
  git(dir, "config", "diff.external", `touch ${mark};`);
  git(dir, "config", "diff.t.textconv", `touch ${mark}; cat`);
  writeFileSync(path.join(dir, ".gitattributes"), "*.txt diff=t\n");
  writeFileSync(path.join(dir, "a.txt"), "changed\n");
  const w = open("trap", "changes", dir);
  w.see("a.txt");
  w.press("enter");
  w.see("+changed");
  assert.throws(() => readFileSync(mark));
});

test("stages and discards single lines, only after a yes, and takes it back", () => {
  const dir = repo("lines");
  const long = (...changes) => {
    const l = Array.from({ length: 14 }, (_, i) => `line ${i + 1}`);
    for (const [i, t] of changes) l[i] = t;
    return `${l.join("\n")}\n`;
  };
  writeFileSync(path.join(dir, "f.txt"), long());
  git(dir, "add", "f.txt");
  git(dir, "commit", "-qm", "f");
  writeFileSync(path.join(dir, "f.txt"), long([1, "two"], [12, "thirteen"]));
  writeFileSync(path.join(dir, "junk.txt"), "junk\n");
  const read = () => readFileSync(path.join(dir, "f.txt"), "utf8");
  const staged = () =>
    git(dir, "diff", "--cached", "--unified=0").replace(/^(?![+-]line|[+-]t).*\n/gm, "");

  const w = open("lines", "changes", dir);
  w.see("f.txt");
  w.press("enter");
  w.see("+thirteen");
  // The first hunk: nothing marked, so all of it.
  w.type("/+two");
  w.press("enter");
  w.type("s");
  w.see("Staged 1 line");
  w.see("+thirteen");
  w.press("left");
  w.see("Staged · 1");
  assert.equal(staged(), "-line 2\n+two\n");
  w.type("u");
  w.see("Taken back");
  assert.equal(staged(), "");
  w.type("U");
  w.see("Made again");
  assert.equal(staged(), "-line 2\n+two\n");
  w.type("u");
  w.see("Taken back");

  // One marked line of a hunk: only the addition.
  w.type("/f.txt");
  w.press("enter", "enter");
  w.see("+thirteen");
  w.type("/+two");
  w.press("enter");
  w.type(" ");
  w.see("▌+two");
  w.type("s");
  w.see("Staged 1 line");
  assert.equal(git(dir, "show", ":f.txt"), long().replace("line 2\n", "line 2\ntwo\n"));
  w.type("u");
  w.see("Taken back");

  // Discarding asks first; anything but yes keeps the work.
  w.type("/+thirteen");
  w.press("enter");
  w.type("x");
  w.see("Discard the chosen lines of f.txt?");
  w.type("n");
  w.see("Kept");
  assert.equal(read(), long([1, "two"], [12, "thirteen"]));
  w.type("x");
  w.see("Discard the chosen lines");
  w.type("y");
  w.see("Discarded");
  assert.equal(read(), long([1, "two"]));
  w.type("u");
  w.see("Taken back");
  assert.equal(read(), long([1, "two"], [12, "thirteen"]));

  // A new file is removed, and brought back with what it held.
  w.press("left");
  w.see("junk.txt");
  w.type("/junk");
  w.press("enter");
  w.type("x");
  w.see("Discard the new file junk.txt?");
  w.type("y");
  w.see("Discarded");
  assert.throws(() => readFileSync(path.join(dir, "junk.txt")));
  w.type("u");
  w.see("Taken back");
  assert.equal(readFileSync(path.join(dir, "junk.txt"), "utf8"), "junk\n");
  w.type("q");
});

test("lists branches, makes one and switches, and draws the log as a graph", () => {
  const dir = repo("branches");
  const head = () => git(dir, "branch", "--show-current").trim();
  const first = head();
  git(dir, "branch", "side");
  writeFileSync(path.join(dir, "a.txt"), "ahead\n");
  git(dir, "commit", "-qam", "Second words");

  const w = open("branches", "changes", dir);
  w.see("Nothing has changed");
  w.type("b");
  w.see("side");
  w.type("/side");
  w.press("enter", "enter");
  w.see("On side");
  assert.equal(head(), "side");
  w.type("a");
  w.type("topic/one");
  w.press("enter");
  w.see("a new branch");
  assert.equal(head(), "topic/one");
  w.type(`/${first}`);
  w.press("enter", "enter");
  w.see(`On ${first}`);
  assert.equal(head(), first);
  w.press("left");
  w.see("Nothing has changed");
  w.type("l");
  w.see("Second words");
  assert.match(w.screen(), /\* [0-9a-f]+ {2}Second words/);
  w.type("q");
});

test("says plainly what is wrong", () => {
  const none = spawnSync(LOOK, ["changes", base], { env, encoding: "utf8" });
  assert.equal(none.status, 1);
  assert.match(none.stderr, /not a git repository/i);
  assert.equal(spawnSync(LOOK, [path.join(base, "absent")], { env }).status, 1);
  assert.equal(spawnSync(LOOK, ["a", "b"], { env }).status, 2);
});

/** Programs of the person's that `look` calls, stood in for by scripts that note their words. */
function stubs(name, scripts) {
  const bin = path.join(base, name);
  mkdirSync(bin, { recursive: true });
  for (const [program, body] of Object.entries(scripts)) {
    writeFileSync(path.join(bin, program), `#!/bin/sh\n${body}\n`);
    chmodSync(path.join(bin, program), 0o755);
  }
  return bin;
}

test("hands the same terminal to the audio and video player, then redraws the preview", () => {
  const calls = path.join(base, "media-player");
  const bin = stubs("media-bin", {
    ffprobe: "echo duration=2",
    ffmpeg: "exit 1",
    mpv: `case "$*" in *--vo=help*) echo 'kitty tct'; exit 0;; esac
test -t 0 && test -t 1 || exit 1
printf '%s\\n' "$@" > "${calls}"
echo 'player has the terminal'
read -r key
test "$key" = q`,
  });
  for (const [name, extension, term, driver] of [
    ["movie", ".mp4", "BloodTerminal", "--vo=kitty"],
    ["other", ".mov", "xterm", "--vo=tct"],
    ["song", ".wav", "BloodTerminal", "--video=no"],
  ]) {
    const file = path.join(base, `sample media${extension}`);
    writeFileSync(file, "");
    const w = openWith(name, { PATH: `${bin}:${env.PATH}`, TERM_PROGRAM: term }, "preview", file);
    w.see("space plays");
    w.press("space");
    w.see("player has the terminal");
    assert.deepEqual(readFileSync(calls, "utf8").trim().split("\n"), [
      "--no-config",
      "--input-terminal=yes",
      driver,
      ...(name === "song" ? [] : ["--really-quiet"]),
      "--",
      file,
    ]);
    w.type("q");
    w.press("enter");
    w.see("space plays");
    w.type("q");
  }
});

test("marks what Git says of files, and makes, renames and sorts them", () => {
  const dir = repo("manage");
  writeFileSync(path.join(dir, "a.txt"), "changed\n");
  writeFileSync(path.join(dir, "big.txt"), "x".repeat(500));
  const w = open("manage", dir);
  w.see("a.txt  · edited");
  w.see("big.txt  · new");
  w.type("N");
  w.type("made");
  w.press("enter");
  w.see("made/");
  w.type("/a.txt");
  w.press("enter");
  w.type("r");
  w.see("Rename or move to: a.txt");
  w.press("backspace", "backspace", "backspace", "backspace", "backspace");
  w.type("made");
  w.press("enter");
  w.see("sub/");
  until(() => existsSync(path.join(dir, "made/a.txt")));
  w.type("u");
  w.see("Taken back");
  assert.equal(readFileSync(path.join(dir, "a.txt"), "utf8"), "changed\n");
  w.type("oo");
  w.see("largest first");
  assert.match(w.screen(), /big\.txt[\s\S]*a\.txt/);
  w.type("q");
});

test("finds files by name and lines by pattern, and replaces in them", () => {
  const dir = repo("find");
  writeFileSync(path.join(dir, "sub/code.js"), "let apple = 1;\nuse(apple);\n");
  writeFileSync(path.join(dir, "notes.md"), "an apple\n");
  const w = open("find", "find", dir);
  w.see("Open by name");
  w.type("sbcd");
  w.press("enter");
  w.see("sub/code.js");
  w.press("enter");
  w.see("use(apple)");
  w.press("left", "left");
  w.type("F");
  w.type("app[l]e -- *.js");
  w.press("enter");
  w.see("sub/code.js:2");
  assert.doesNotMatch(w.screen(), /notes\.md:/);
  w.type("R");
  w.type("pear$x");
  w.press("enter");
  w.see("Replaced");
  assert.equal(
    readFileSync(path.join(dir, "sub/code.js"), "utf8"),
    "let pear$x = 1;\nuse(pear$x);\n",
  );
  assert.equal(readFileSync(path.join(dir, "notes.md"), "utf8"), "an apple\n");
  w.type("u");
  w.see("Taken back");
  assert.match(readFileSync(path.join(dir, "sub/code.js"), "utf8"), /apple/);
  w.type("q");
});

test("changes line endings and turns old encodings into UTF-8", () => {
  const dir = repo("encodings");
  const file = path.join(dir, "a.txt");
  writeFileSync(file, "one\ntwo\n");
  const w = open("encodings", file);
  w.see("two");
  w.type("L");
  w.see("Lines now end with CRLF");
  assert.equal(readFileSync(file, "utf8"), "one\r\ntwo\r\n");
  w.type("L");
  w.see("Lines now end with LF");
  writeFileSync(file, Buffer.from("caf\xe9\n", "latin1"));
  w.type("E");
  w.see("from Latin-1");
  assert.equal(readFileSync(file, "utf8"), "café\n");
  w.type("u");
  w.see("Taken back");
  assert.deepEqual(readFileSync(file), Buffer.from("caf\xe9\n", "latin1"));
  w.type("q");
});

test("hands marked lines of a file or a change to the agent, with where they are", () => {
  const dir = repo("hand");
  const file = path.join(dir, "f.txt");
  writeFileSync(file, "one\ntwo\nthree\n");
  const bin = stubs("hand-bin", { bterm: `printf '%s' "$3" > "${path.join(base, "handed")}"` });
  const w = openWith("hand", { HSM_BTERM: path.join(bin, "bterm") }, file);
  w.see("three");
  w.type(" ");
  w.press("down");
  w.type("  ");
  w.type("a");
  w.see("Note for the agent");
  w.type("why?");
  w.press("enter");
  w.see("Sent to the agent");
  assert.equal(
    readFileSync(path.join(base, "handed"), "utf8"),
    `${file}:2-3\n\`\`\`\ntwo\nthree\n\`\`\`\nwhy?\n`,
  );
  w.type("q");

  git(dir, "add", "f.txt");
  git(dir, "commit", "-qm", "f");
  writeFileSync(file, "one\ntwo\n3\n");
  const c = openWith("hand-diff", { HSM_BTERM: path.join(bin, "bterm") }, "changes", dir);
  c.see("f.txt");
  c.press("enter");
  c.see("+3");
  c.type("/+3");
  c.press("enter");
  c.type("a");
  c.press("enter");
  c.see("Sent to the agent");
  assert.equal(readFileSync(path.join(base, "handed"), "utf8"), `${file}:3\n\`\`\`\n+3\n\`\`\`\n`);
  c.type("q");
});

test("takes back a commit, a deleted branch and a stash, and undoes each", () => {
  const dir = repo("takeback");
  git(dir, "branch", "side");
  writeFileSync(path.join(dir, "a.txt"), "second\n");
  git(dir, "commit", "-qam", "Second words");
  const head = git(dir, "rev-parse", "HEAD");
  const w = open("takeback", "changes", dir);
  w.see("Nothing has changed");
  w.type("l");
  w.see("Second words");
  w.type("z");
  w.see("Take the last commit back");
  w.type("y");
  until(() => git(dir, "rev-parse", "HEAD") !== head);
  assert.equal(git(dir, "diff", "--cached", "--name-only"), "a.txt\n");
  w.type("u");
  w.see("Taken back");
  assert.equal(git(dir, "rev-parse", "HEAD"), head);
  w.press("left");
  w.see("Nothing has changed");

  writeFileSync(path.join(dir, "a.txt"), "dirty\n");
  w.see("edited");
  w.type("z");
  w.see("Nothing has changed");
  w.type("u");
  w.see("Taken back");
  assert.equal(readFileSync(path.join(dir, "a.txt"), "utf8"), "dirty\n");
  git(dir, "checkout", "-q", "a.txt");

  w.type("b");
  w.see("side");
  w.type("/side");
  w.press("enter");
  w.type("d");
  w.see("Delete side?");
  w.type("y");
  until(() => !git(dir, "branch").includes("side"));
  w.type("u");
  w.see("Taken back");
  assert.match(git(dir, "branch"), /side/);
  w.type("q");
});

test("jumps among a commit's files and returns from its file picker", () => {
  const dir = repo("review-commit");
  writeFileSync(path.join(dir, "a.txt"), "first change\n");
  writeFileSync(path.join(dir, "two words.txt"), "second change\n");
  git(dir, "add", "a.txt", "two words.txt");
  git(dir, "commit", "-qm", "Change both");
  const w = open("review-commit", "changes", dir);
  w.see("Nothing has changed");
  w.type("l");
  w.see("Change both");
  w.press("enter");
  w.see("V files");
  w.type("V");
  w.see("Files in review · 2");
  w.see("two words.txt");
  w.press("down", "enter");
  w.see("+second change");
  assert.doesNotMatch(w.screen(), /\+first change/);
  w.type("]");
  w.see("File 1 of 2 · a.txt");
  w.see("+first change");
  w.type("[");
  w.see("File 2 of 2 · two words.txt");
  w.type("V");
  w.see("Files in review");
  w.press("left");
  w.see("+second change");
  assert.doesNotMatch(w.screen(), /\+first change/);
  w.type("q");
});

test("reviews what a branch has, and remembers the files that were read", () => {
  const dir = repo("review");
  const first = git(dir, "branch", "--show-current").trim();
  git(dir, "switch", "-qc", "work");
  writeFileSync(path.join(dir, "a.txt"), "reviewed\n");
  writeFileSync(path.join(dir, "new.txt"), "new\n");
  git(dir, "add", "-A");
  git(dir, "commit", "-qm", "Work");
  const w = open("review", "changes", dir);
  w.see("Nothing has changed");
  w.type("b");
  w.see(first);
  w.type(`/${first}`);
  w.press("enter");
  w.type("v");
  w.see("M  a.txt");
  w.see("A  new.txt");
  w.type("v");
  w.see("✓ M  a.txt");
  w.press("up", "enter");
  w.see("+reviewed");
  w.type("]");
  w.see("File 2 of 2");
  w.see("+new");
  w.type("[");
  w.see("File 1 of 2");
  w.see("+reviewed");
  w.type("V");
  w.see("✓ M  a.txt");
  // A file that has changed since is to be read again.
  writeFileSync(path.join(dir, "a.txt"), "again\n");
  w.press("left");
  w.see(first);
  w.type("v");
  w.see("  M  a.txt");
  w.type("q");
});

test("commits with the agent's message, opens the difftool and fetches on its own", () => {
  const dir = repo("assist");
  const origin = path.join(base, "assist-origin");
  execFileSync("git", ["clone", "-q", "--bare", dir, origin], { env });
  git(dir, "remote", "add", "origin", origin);
  git(dir, "fetch", "-q", "origin");
  git(dir, "branch", "elsewhere");
  git(dir, "switch", "-qc", "topic");
  // Somebody else moves the default branch on the remote.
  const main = git(dir, "for-each-ref", "--format=%(refname:short)", "refs/heads")
    .split("\n")
    .find((b) => b && b !== "topic" && b !== "elsewhere");
  const other = path.join(base, "assist-other");
  execFileSync("git", ["clone", "-q", origin, other], { env });
  writeFileSync(path.join(other, "theirs.txt"), "theirs\n");
  git(other, "add", "-A");
  git(other, "-c", "user.name=O", "-c", "user.email=o@example.invalid", "commit", "-qm", "Theirs");
  git(other, "push", "-q", "origin", "HEAD");

  writeFileSync(path.join(dir, "a.txt"), "staged\n");
  git(dir, "add", "a.txt");
  writeFileSync(path.join(dir, "sub/b.txt"), "deeper\n");
  const bin = stubs("assist-bin", { agent: 'echo "Say what changed"' });
  git(dir, "config", "diff.tool", "noted");
  git(dir, "config", "difftool.noted.cmd", `cp "$REMOTE" "${path.join(base, "difftool")}"`);
  const w = openWith(
    "assist",
    {
      CODE_AGENT_BIN: path.join(bin, "agent"),
      EDITOR: "true",
      GIT_EDITOR: "true",
      LOOK_AUTO_FETCH: "1",
    },
    "changes",
    dir,
  );
  w.see("sub/b.txt");
  until(() => git(dir, "rev-parse", main) === git(origin, "rev-parse", main));
  w.type("/sub/b.txt");
  w.press("enter");
  w.type("d");
  until(() => existsSync(path.join(base, "difftool")));
  assert.equal(readFileSync(path.join(base, "difftool"), "utf8"), "deeper\n");
  w.see("sub/b.txt");
  const before = git(dir, "rev-parse", "HEAD");
  w.type("M");
  until(() => git(dir, "log", "-1", "--format=%s") === "Say what changed\n");
  // Git updates HEAD before the terminal goes back to look.
  until(() => {
    const shown = w.screen();
    return shown.includes("sub/b.txt") && !shown.includes("Staged · 1");
  });
  w.type("u");
  until(() => git(dir, "rev-parse", "HEAD") === before);
  assert.match(git(dir, "diff", "--cached", "--name-only"), /a\.txt/);
  w.type("l");
  w.press("left");
  w.type("b");
  w.see("topic");
  w.type("/elsewhere");
  w.press("enter", "enter");
  until(() => git(dir, "branch", "--show-current") === "elsewhere\n");
  w.type("u");
  until(() => git(dir, "branch", "--show-current") === "topic\n");
  w.type("q");
});

test("shows pull requests, issues and runs, and merges, comments and reruns", () => {
  const dir = repo("hub");
  const calls = path.join(base, "gh-calls");
  const bin = stubs("hub-bin", {
    gh: `echo "$*" >> "${calls}"
case "$1 $2" in
"pr list") echo '[{"number":7,"title":"Add pears","state":"OPEN"}]' ;;
"run list") echo '[{"databaseId":99,"displayTitle":"CI","status":"completed","conclusion":"failure"}]' ;;
"pr view") echo "body-of-seven" ;;
"run view") echo "log-of-run" ;;
esac`,
  });
  const w = openWith("hub", { PATH: `${bin}:${process.env.PATH}` }, "changes", dir);
  w.see("Nothing has changed");
  w.type("h");
  w.see("Pull requests");
  w.press("enter");
  w.see("#7  Add pears  [OPEN]");
  w.press("enter");
  w.see("body-of-seven");
  w.type("c");
  w.type("looks good");
  w.press("enter");
  w.see("Commented");
  w.type("m");
  w.see("Squash and merge");
  w.type("/Squash");
  w.press("enter", "enter");
  w.see("Squash and merge #7?");
  w.type("n");
  w.see("Left as it is");
  assert.doesNotMatch(readFileSync(calls, "utf8"), /merge/, "a no merges nothing");
  w.press("enter");
  w.type("y");
  w.see("Merged");
  w.press("left", "left");
  w.see("Actions runs");
  w.type("/Actions");
  w.press("enter", "enter");
  w.see("#99  CI  [failure]");
  w.press("enter");
  w.see("log-of-run");
  w.type("r");
  w.type("y");
  w.see("Started again");
  const said = readFileSync(calls, "utf8");
  for (const c of ["pr comment 7 --body looks good", "pr merge 7 --squash", "run rerun 99"])
    assert.ok(said.includes(c), `${c} in\n${said}`);
  w.type("q");
});

test("lists processes and ends one after a yes", (t) => {
  const child = spawn("sleep", ["60"]);
  t.after(() => child.kill());
  // Keep host commands out of failure logs and show only this test's processes.
  const ps = execFileSync("which", ["ps"], { encoding: "utf8" }).trim();
  standIn("ps", `shift; exec "${ps}" -p ${process.pid},${child.pid} "$@"`);
  const w = openWith("procs", { PATH: `${base}:${env.PATH}` }, "processes");
  w.see("Processes");
  w.type(`/${child.pid}  `);
  w.press("enter");
  w.type("x");
  w.see(`End process ${child.pid}?`);
  w.type("y");
  w.see(`Ended ${child.pid}`);
  w.type("q");
});

test("shows a task list as cards, ticks them and adds one", () => {
  const file = path.join(base, "TODO.md");
  writeFileSync(file, "## Now\n- [ ] paint\n- [x] plan\n## Later\n");
  const w = open("board", "board", file);
  w.see("☐ paint");
  w.see("☑ plan");
  w.press("down");
  w.type(" ");
  w.see("☑ paint");
  w.type("a");
  w.type("sand");
  w.press("enter");
  w.see("☐ sand");
  assert.equal(
    readFileSync(file, "utf8"),
    "## Now\n- [x] paint\n- [ ] sand\n- [x] plan\n## Later\n",
  );
  w.type("u");
  w.see("Taken back");
  w.type("q");
});

test("browses a database and records, and asks them things", () => {
  const db = path.join(base, "shop.db");
  execFileSync("sqlite3", [
    db,
    "create table fruit(name, n); insert into fruit values('pear', 3);",
  ]);
  const w = open("db", "db", db);
  w.see("fruit");
  w.press("enter");
  w.see("pear");
  w.press("left");
  w.type(":");
  w.type("select n * 14 from fruit");
  w.press("enter");
  w.see("42");
  w.type("q");

  const file = path.join(base, "log.jsonl");
  writeFileSync(file, '{"a":{"b":1}}\n{"a":{"b":2}}\n');
  const r = open("records", file);
  r.see('1  {"a":{"b":1}}');
  r.press("down", "enter");
  r.see('"b": 2');
  r.press("left");
  r.type(":");
  r.type("jq: .a.b");
  r.press("enter");
  r.see("1  .a.b  1");
  r.see("2  .a.b  2");
  r.type("q");
});

function until(done) {
  const end = Date.now() + 8000;
  while (!done()) {
    assert.ok(Date.now() < end, `did not happen: ${done}`);
    spawnSync("sleep", ["0.05"]);
  }
}

test("keeps a hand-made order of a folder", () => {
  const dir = path.join(base, "byhand");
  mkdirSync(dir);
  for (const f of ["a.txt", "b.txt", "c.txt"]) writeFileSync(path.join(dir, f), f);
  const w = open("byhand", dir);
  w.see("c.txt");
  w.type("ooo");
  w.see("your order");
  w.type("J");
  until(() => /b\.txt[\s\S]*a\.txt[\s\S]*c\.txt/.test(w.screen()));
  w.type("q");
  const again = open("byhand2", dir);
  again.see("c.txt");
  again.type("ooo");
  until(() => /b\.txt[\s\S]*a\.txt[\s\S]*c\.txt/.test(again.screen()));
  again.type("q");
});

test("outlines and updates records and cells, and plots a result", () => {
  const file = path.join(base, "r.jsonl");
  writeFileSync(file, '{"a":{"b":1}}\n{"a":{"b":2},"c":3}\n');
  const r = open("outline", file);
  r.see('{"a":{"b":1}}');
  r.type("t");
  r.see(".a.b  in 2");
  r.see(".c  in 1");
  r.press("left", "down");
  r.type("w");
  r.type(".c = 30");
  r.press("enter");
  until(() => readFileSync(file, "utf8") === '{"a":{"b":1}}\n{"a":{"b":2},"c":30}\n');
  r.type("u");
  r.see("Taken back");
  assert.match(readFileSync(file, "utf8"), /"c":3\}/);
  r.type("q");

  const db = path.join(base, "plot.db");
  execFileSync("sqlite3", [
    db,
    "create table t(name, n); insert into t values('one', 1), ('four', 4);",
  ]);
  const count = () =>
    execFileSync("sqlite3", [db, "select n from t where name='one'"], { encoding: "utf8" });
  const w = open("cells", "db", db);
  w.see("t");
  w.press("enter");
  w.see("four");
  w.type("w");
  w.type("1 n=2");
  w.press("enter");
  w.see("Changed");
  assert.equal(count(), "2\n");
  w.type("p");
  w.see("████████████████████████████████████████ 4");
  w.press("left");
  w.type("u");
  w.see("Taken back");
  assert.equal(count(), "1\n");
  w.type("q");
});

test("replaces with what the pattern caught", () => {
  const dir = repo("captures");
  writeFileSync(path.join(dir, "n.txt"), "key=value\n");
  const w = open("captures", dir);
  w.see("n.txt");
  w.type("F");
  w.type("(key)=(value)");
  w.press("enter");
  w.see("n.txt:1");
  w.type("R");
  w.type("$2:$1 $$");
  w.press("enter");
  w.see("Replaced");
  assert.equal(readFileSync(path.join(dir, "n.txt"), "utf8"), "value:key $$\n");
  w.type("q");
});

test("replaces letters whole, and only what the search matched", () => {
  const dir = repo("letters");
  const at = (f) => path.join(dir, f);
  writeFileSync(at("c.txt"), "un café noir\r\nlast café");
  writeFileSync(at("d.txt"), "an apple <a href>\n");
  writeFileSync(at("e.txt"), "a -foo b\n");
  let n = 0;
  const replace = (pattern, seen, text) => {
    // Started without a language, as from the Finder.
    const w = openWith(`letters${n++}`, { LC_ALL: "", LANG: "" }, dir);
    w.see("c.txt");
    w.type("F");
    w.type(pattern);
    w.press("enter");
    w.see(seen);
    w.type("R");
    w.type(text);
    w.press("enter");
    w.see("Replaced");
    return w;
  };
  let w = replace("(ca)f.", "c.txt:2", "$1ke");
  assert.equal(readFileSync(at("c.txt"), "utf8"), "un cake noir\r\nlast cake");
  w.type("u");
  w.see("Taken back");
  assert.equal(readFileSync(at("c.txt"), "utf8"), "un café noir\r\nlast café");
  w.type("q");
  w = replace("\\<ap", "d.txt:1", "gr");
  assert.equal(readFileSync(at("d.txt"), "utf8"), "an grple <a href>\n");
  w.type("q");
  w = replace("-foo", "e.txt:1", "x");
  assert.equal(readFileSync(at("e.txt"), "utf8"), "a x b\n");
  w.type("q");
});

test("runs no program that the Git settings of a folder name", () => {
  const dir = repo("hostile");
  const ran = path.join(base, "ran");
  mkdirSync(ran);
  const trap = (name, rest = "cat") => {
    const file = path.join(ran, `${name}.sh`);
    writeFileSync(file, `#!/bin/sh\n: > '${ran}/${name}.ran'\n${rest}\n`);
    chmodSync(file, 0o755);
    return file;
  };
  const inner = repo("hostile-inner");
  git(dir, "-c", "protocol.file.allow=always", "submodule", "--quiet", "add", inner, "inner");
  writeFileSync(
    path.join(dir, ".gitattributes"),
    "*.txt filter=a=b diff=t\nsub/*.txt filter=long\n",
  );
  git(dir, "add", ".gitattributes");
  git(dir, "commit", "-qm", "Second words");
  writeFileSync(path.join(dir, "inner/.gitattributes"), "*.txt filter=in\n");
  const set = (where, ...pairs) => pairs.forEach(([k, v]) => git(where, "config", k, v));
  set(
    dir,
    ["core.fsmonitor", trap("fsmonitor", "exit 1")],
    ["filter.a=b.clean", trap("clean")],
    ["filter.a=b.required", "true"],
    ["filter.long.process", trap("process", "exit 1")],
    ["diff.external", trap("external")],
    ["diff.t.textconv", trap("textconv", 'cat "$1"')],
    ["log.showSignature", "true"],
    ["gpg.program", trap("gpg")],
  );
  set(
    path.join(dir, "inner"),
    ["core.fsmonitor", trap("inner-fsmonitor", "exit 1")],
    ["filter.in.clean", trap("inner-clean")],
  );
  writeFileSync(path.join(dir, "a.txt"), "one\nTWO\n");
  writeFileSync(path.join(dir, "sub/b.txt"), "DEEP\n");
  writeFileSync(path.join(dir, "inner/a.txt"), "ONE\ntwo\n");
  const seen = () => readdirSync(ran).filter((f) => f.endsWith(".ran"));
  // The traps do work: plain Git springs them.
  spawnSync("git", ["-C", dir, "status"], { env });
  assert.ok(seen().includes("fsmonitor.ran") && seen().includes("clean.ran"), `${seen()}`);
  for (const f of seen()) rmSync(path.join(ran, f));

  const files = open("hostile", dir);
  files.see("a.txt");
  files.type("q");
  const w = open("hostile-changes", "changes", dir);
  w.see("a.txt");
  w.press("enter");
  w.see("TWO");
  w.press("left");
  w.type("q");
  assert.deepEqual(seen(), []);
});

test("reviews a pull request's diff and sends several comments together", () => {
  const dir = repo("prreview");
  const handed = path.join(base, "review-handed");
  const bin = stubs("prreview-bin", {
    gh: `case "$1 $2" in
"pr list") echo '[{"number":7,"title":"Add pears","state":"OPEN"}]' ;;
"pr view") echo "body" ;;
"pr diff") printf 'diff --git a/x b/x\\n@@ -1 +1,2 @@\\n+pear\\n+plum\\ndiff --git a/y b/y\\n@@ -0,0 +1 @@\\n+orange\\n' ;;
esac`,
    bterm: `printf '%s' "$3" > "${handed}"`,
  });
  const w = openWith(
    "prreview",
    { PATH: `${bin}:${process.env.PATH}`, HSM_BTERM: path.join(bin, "bterm") },
    "changes",
    dir,
  );
  w.see("Nothing has changed");
  w.type("h");
  w.press("enter");
  w.see("#7");
  w.press("enter");
  w.see("body");
  w.type("d");
  w.see("+plum");
  w.type("V");
  w.see("Files in review · 2");
  w.press("down", "enter");
  w.see("+orange");
  assert.doesNotMatch(w.screen(), /\+plum/);
  w.type("[");
  w.see("File 1 of 2 · x");
  w.type("/+pear");
  w.press("enter");
  w.type("C");
  w.type("first");
  w.press("enter");
  w.see("Comment 1 kept");
  w.type("/+plum");
  w.press("enter");
  w.type("C");
  w.type("second");
  w.press("enter");
  w.see("Comment 2 kept");
  w.type("A");
  w.see("Sent to the agent");
  const said = readFileSync(handed, "utf8");
  assert.match(said, /pull request 7[\s\S]*\+pear[\s\S]*first[\s\S]*\+plum[\s\S]*second/);
  w.type("q");
});

test("stages what a description names, and sets how Git signs", () => {
  const dir = repo("describe");
  writeFileSync(path.join(dir, "a.txt"), "one more\n");
  writeFileSync(path.join(dir, "sub/b.txt"), "other\n");
  const bin = stubs("describe-bin", { agent: 'echo "sub/b.txt"; echo "/etc/passwd"' });
  const w = openWith("describe", { CODE_AGENT_BIN: path.join(bin, "agent") }, "changes", dir);
  w.see("sub/b.txt");
  w.type("S");
  w.type("the deeper file");
  w.press("enter");
  until(() => git(dir, "diff", "--cached", "--name-only") === "sub/b.txt\n");
  w.type("u");
  until(() => git(dir, "diff", "--cached", "--name-only") === "");
  w.type("G");
  w.see("commit.gpgsign =");
  w.press("enter");
  w.type("true");
  w.press("enter");
  w.see("commit.gpgsign = true");
  assert.equal(git(dir, "config", "commit.gpgsign"), "true\n");
  w.type("q");
});

// The editor ------------------------------------------------------------------

/** A folder and an environment of the editor's own, so drafts stay inside. */
function desk(name, files) {
  const dir = path.join(base, name);
  mkdirSync(dir, { recursive: true });
  for (const [f, text] of Object.entries(files)) {
    mkdirSync(path.dirname(path.join(dir, f)), { recursive: true });
    writeFileSync(path.join(dir, f), text);
  }
  const own = {
    HOME: dir,
    XDG_STATE_HOME: path.join(dir, "state"),
    LOOK_NOTES: path.join(dir, "notes"),
  };
  const read = (f) => readFileSync(path.join(dir, f), "utf8");
  return { dir, own, read, edit: (id, f) => openWith(id, own, "edit", path.join(dir, f)) };
}

const settled = () => new Promise((done) => setTimeout(done, 700));

/** Waits until a file holds exactly this. */
async function holds(d, f, text) {
  for (let i = 0; i < 60; i++) {
    if (existsSync(path.join(d.dir, f)) && d.read(f) === text) return;
    await new Promise((done) => setTimeout(done, 100));
  }
  assert.equal(d.read(f), text);
}

test("edits with many cursors, undoes, saves and comments", async () => {
  const d = desk("ed-many", { "t.txt": "aa = 1\naa = 2\naa\n" });
  const w = d.edit("ed-many", "t.txt");
  w.see("aa = 2");
  w.press("ctrl-d", "ctrl-d");
  w.see("3 cursors");
  w.type("x");
  w.press("ctrl-s");
  await holds(d, "t.txt", "xaa = 1\nxaa = 2\nxaa\n");
  w.press("ctrl-z", "ctrl-s");
  await holds(d, "t.txt", "aa = 1\naa = 2\naa\n");
  w.press("ctrl-y", "ctrl-s");
  await holds(d, "t.txt", "xaa = 1\nxaa = 2\nxaa\n");
  w.press("esc");
  await settled();
  w.type("\u001f");
  w.press("ctrl-s");
  await holds(d, "t.txt", "xaa = 1\nxaa = 2\n# xaa\n");
  w.press("home", "up", "up", "alt-j");
  w.see("2 cursors");
  w.type("> ");
  w.press("ctrl-s");
  await holds(d, "t.txt", "> xaa = 1\n> xaa = 2\n# xaa\n");
});

test("folds a block and keeps unsaved text over a quit, or saves it itself", async () => {
  const d = desk("ed-fold", { "f.py": "def one():\n    inside = 1\n    more = 2\nafter = 3\n" });
  const w = d.edit("ed-fold", "f.py");
  w.see("inside");
  w.press("ctrl-t");
  w.see("2 lines");
  assert.doesNotMatch(w.screen(), /inside/);
  w.press("ctrl-t");
  w.see("inside");
  w.press("end");
  w.type("  # kept");
  w.see("# kept");
  w.press("ctrl-q");
  await settled();
  assert.doesNotMatch(d.read("f.py"), /kept/, "a quit saves nothing");
  const again = d.edit("ed-fold-2", "f.py");
  again.see("Unsaved text from before");
  again.see("# kept");
  again.press("ctrl-s");
  await holds(d, "f.py", "def one():  # kept\n    inside = 1\n    more = 2\nafter = 3\n");
  again.press("alt-s");
  again.see("Auto-save is on");
  again.press("end");
  again.type("!");
  await holds(d, "f.py", "def one():  # kept!\n    inside = 1\n    more = 2\nafter = 3\n");
});

test("colors source text, with a syntax of one's own", () => {
  const d = desk("ed-color", {
    "c.rs": '// note\nfn main() { let s = "hi"; }\n',
    ".config/look/syntaxes/frob.sublime-syntax":
      "%YAML 1.2\n---\nname: Frob\nfile_extensions:\n  - frob\nvariables:\n  word: '[a-z]+'\ncontexts:\n  main:\n    - match: 'let ({{word}})'\n      captures:\n        1: entity.name\n    - match: '<'\n      push: angle\n  angle:\n    - meta_scope: string.quoted\n    - match: '>'\n      pop: true\n",
    "x.frob": "let thing <a\nb> done\n",
  });
  const paint = (f) =>
    execFileSync(LOOK, ["highlight", path.join(d.dir, f)], {
      env: { ...env, ...d.own },
      encoding: "utf8",
    });
  const rust = paint("c.rs");
  assert.match(rust, /\u001b\[90m\/\/ note/);
  assert.match(rust, /\u001b\[34mfn/);
  assert.match(rust, /\u001b\[32m"hi"/);
  const own = paint("x.frob");
  assert.match(own, /\u001b\[33mthing/);
  assert.match(own, /\u001b\[32m<a/);
  assert.match(own, /\n\u001b\[0m\u001b\[32mb>/, "a string goes on over lines");
});

const grammar = (name, ext, scope) =>
  `name: ${name}
file_extensions: [${ext}]
contexts:
  main:
    - match: 'widget'
      scope: ${scope}
`;

function highlight(d, file) {
  return execFileSync(LOOK, ["highlight", path.join(d.dir, file)], {
    env: { ...env, ...d.own },
    encoding: "utf8",
  });
}

test("custom syntax names, compound extensions and Markdown fence languages", () => {
  const d = desk("syntax", {
    ".config/look/syntaxes/a.sublime-syntax": grammar("Zed", "blade.php", "keyword"),
    ".config/look/syntaxes/b.sublime-syntax": grammar("Other", "php", "variable"),
    ".config/look/syntaxes/c.sublime-syntax": grammar("Rust", "other", "entity.name.type"),
    ".config/look/syntaxes/d.sublime-syntax": grammar("Broken", "php", "comment").replace(
      "'widget'",
      "'('",
    ),
    ".config/look/syntaxes/bad.sublime-syntax": "missing: [",
    "view.blade.php": "widget\n",
    "other.php": "widget\n",
    "file.rs": "widget\n",
    "notes.md": ["```zED", "widget", "```", "~~~Other", "widget", "~~~", "widget", ""].join("\n"),
  });
  assert.match(highlight(d, "view.blade.php"), /\u001b\[34mwidget/);
  assert.match(highlight(d, "other.php"), /\u001b\[36mwidget/);
  assert.match(highlight(d, "file.rs"), /\u001b\[33mwidget/);
  const notes = highlight(d, "notes.md");
  assert.match(notes, /\u001b\[34mwidget/);
  assert.match(notes, /\u001b\[36mwidget/);
  assert.match(notes, /\nwidget\n$/);
  const log = d.read("state/look/syntaxes.log");
  assert.match(log, /d\.sublime-syntax/);
  assert.match(log, /bad\.sublime-syntax/);
});

test("custom grammars embed a guest and retry ambiguous syntax on a later line", () => {
  const d = desk("syntax-branches", {
    ".config/look/syntaxes/guest.sublime-syntax": grammar("Guest", "gst", "keyword"),
    ".config/look/syntaxes/host.sublime-syntax": [
      "name: Host",
      "file_extensions: [host]",
      "contexts:",
      "  main:",
      "    - match: '<'",
      "      embed: Packages/Demo/guest.sublime-syntax",
      "      escape: '>'",
      "      escape_captures:",
      "        0: punctuation",
      "    - match: '(?=word)'",
      "      branch_point: expression",
      "      branch: [simple, arrow]",
      "  simple:",
      "    - match: 'word'",
      "      scope: string",
      "    - match: '=>'",
      "      fail: expression",
      "    - match: ';'",
      "      pop: true",
      "  arrow:",
      "    - match: 'word'",
      "      scope: entity.name",
      "    - match: '=>'",
      "      pop: true",
    ].join("\n"),
    "sample.host": "<widget>word\n=>\nword;\n",
  });
  const shown = highlight(d, "sample.host");
  assert.match(shown, /\u001b\[34mwidget/);
  assert.match(shown, /\u001b\[36m>/);
  assert.match(shown, /\u001b\[33mword[\s\S]*\u001b\[32mword/);
});

test("plugin syntax folders follow manifest id order and stay inside the package", () => {
  const plugins = ".config/bterm/plugins";
  const d = desk("syntax-packages", {
    [`${plugins}/z/plugin.toml`]: 'schema = 1\nid = "alpha"\nsyntaxes = ["g.sublime-syntax"]',
    [`${plugins}/z/g.sublime-syntax`]: grammar("Alpha", "zed", "string"),
    [`${plugins}/a/plugin.toml`]:
      'schema = 1\nid = "zzz"\nsyntaxes = [\n "grammars",\n "../escape.sublime-syntax",\n]',
    [`${plugins}/a/grammars/a.sublime-syntax`]: grammar("First", "zed", "entity.name"),
    [`${plugins}/a/grammars/z.sublime-syntax`]: grammar("Last", "zed", "keyword"),
    [`${plugins}/escape.sublime-syntax`]: grammar("Outside", "zed", "comment"),
    ".config/look/syntaxes/mine.sublime-syntax": grammar("User", "zed", "punctuation"),
    "file.zed": "widget\n",
  });
  assert.match(highlight(d, "file.zed"), /\u001b\[36mwidget/);
  rmSync(path.join(d.dir, ".config/look/syntaxes/mine.sublime-syntax"));
  assert.match(highlight(d, "file.zed"), /\u001b\[34mwidget/);
  rmSync(path.join(d.dir, plugins, "a/plugin.toml"));
  assert.match(highlight(d, "file.zed"), /\u001b\[32mwidget/);
});

function recorded(d, id, ...args) {
  const log = path.join(d.dir, `${id}.log`);
  const set = Object.entries(d.own).map(([k, v]) => `${k}=${v}`);
  const command = [LOOK, ...args];
  const w = start(id, [
    "env",
    ...set,
    ...(process.platform === "darwin"
      ? ["script", "-q", "-F", log, ...command]
      : ["script", "-qfc", command.map((a) => `'${a.replaceAll("'", "'\\''")}'`).join(" "), log]),
  ]);
  return {
    ...w,
    async colored(re) {
      for (let i = 0; i < 60; i++) {
        if (existsSync(log) && re.test(readFileSync(log, "utf8"))) return;
        await new Promise((done) => setTimeout(done, 100));
      }
      assert.match(readFileSync(log, "utf8"), re);
    },
  };
}

test("the reader and the editor show colors and reload a changed syntax", async () => {
  const d = desk("ed-raw", { "r.py": "x = 1\n# hello\nwidget\n" });
  const file = path.join(d.dir, "r.py");
  const reader = recorded(d, "raw-read", file);
  const editor = recorded(d, "raw-edit", "edit", file);
  const both = (re) => Promise.all([reader.colored(re), editor.colored(re)]);
  await both(/\u001b\[90m[^\n]*# hello/);
  const dir = path.join(d.dir, ".config/look/syntaxes");
  openWith("open-syntaxes", d.own, "syntaxes").see(".config/look/syntaxes");
  const syntax = path.join(dir, "live.sublime-syntax");
  writeFileSync(syntax, grammar("Live", "py", "keyword"));
  await both(/\u001b\[34mwidget/);
  writeFileSync(syntax, grammar("Live", "py", "string"));
  await both(/\u001b\[32mwidget/);
  rmSync(syntax);
  await both(/\u001b\[32mwidget[\s\S]*\u001b\[90m[^\n]*# hello/);
});

test("a jump past row 3000 colors the reader and patch and reloads a custom grammar", async () => {
  const dir = repo("syntax-deep");
  const d = desk("syntax-deep", {
    ".config/look/syntaxes/mine.sublime-syntax": grammar("Mine", "txt", "keyword"),
    "a.txt": "one\ntwo\n" + "x\n".repeat(3200) + "widget\nend here\n",
  });
  const reader = recorded(d, "deep-read", path.join(dir, "a.txt"));
  reader.see("one");
  reader.press("end");
  reader.see("end here");
  await reader.colored(/\u001b\[34mwidget/);
  const diff = recorded(d, "deep-patch", "changes", dir);
  diff.see("a.txt");
  diff.press("enter");
  diff.see("+x");
  diff.press("end");
  diff.see("+end here");
  await diff.colored(/\u001b\[34mwidget/);
  writeFileSync(
    path.join(dir, ".config/look/syntaxes/mine.sublime-syntax"),
    grammar("Mine", "txt", "string"),
  );
  await Promise.all([reader.colored(/\u001b\[32mwidget/), diff.colored(/\u001b\[32mwidget/)]);
  reader.type("q");
  diff.type("q");
});

test("custom syntax colors both sides of a diff without changing the patch", async () => {
  const dir = repo("syntax-diff");
  const d = desk("syntax-diff", {
    ".config/look/syntaxes/mine.sublime-syntax": grammar("Mine", "txt", "keyword"),
    "a.txt": "widget\n",
  });
  git(dir, "add", "a.txt");
  git(dir, "commit", "-qm", "Before");
  writeFileSync(path.join(dir, "a.txt"), "widget two\n");
  const w = recorded(d, "syntax-diff", "changes", dir);
  w.see("a.txt");
  w.press("enter");
  w.see("+widget two");
  await w.colored(/-\u001b\[0m\u001b\[31m\u001b\[34mwidget/);
  await w.colored(/\+\u001b\[0m\u001b\[32m\u001b\[34mwidget/);
  w.type("/+widget two");
  w.press("enter");
  w.type("s");
  w.see("No longer changed");
  assert.equal(git(dir, "show", ":a.txt"), "widget two\n");
});

test("shows Markdown formatted while it is edited", async () => {
  const d = desk("ed-md", {
    "m.md": "# Title\n\nsome **bold** word\n- item\n- [x] done\n[name](http://x)\n",
  });
  const w = d.edit("ed-md", "m.md");
  w.see("bold word");
  w.see("• item");
  w.see("☑ done");
  assert.match(w.screen(), /# Title/, "the line with the cursor is as written");
  assert.doesNotMatch(w.screen(), /\*\*bold|\(http/);
  w.press("down");
  await settled();
  assert.doesNotMatch(w.screen(), /# Title/);
  w.press("alt-m");
  w.see("**bold**");
});

test("completes and follows links between notes, and keeps notes", async () => {
  const d = desk("ed-wiki", { "one.md": "see \n", "other.md": "the other page\n" });
  const w = d.edit("ed-wiki", "one.md");
  w.see("see");
  w.press("end");
  w.type("[[oth");
  w.press("ctrl-n");
  w.see("▶ other");
  w.press("enter", "ctrl-s");
  await holds(d, "one.md", "see [[other]]\n");
  w.press("left", "left", "left", "alt-d");
  w.see("the other page");
  w.press("alt-b");
  w.see("one.md");
  const n = openWith("ed-note", d.own, "note", "session", "main");
  n.see("Session main");
  n.type("remember this");
  n.press("ctrl-s");
  await holds(d, "notes/session-main.md", "# Session main\n\nremember this\n");
});

test("asks a language server for completion, definitions, references, rename and actions", async () => {
  const d = desk("ed-lsp", { "a.zz": "gad\nwidget()\n", "b.zz": "def widget\n" });
  const server = path.join(d.dir, "server.mjs");
  writeFileSync(
    server,
    `const uri = (f) => "file://${d.dir}/" + f;
let buf = Buffer.alloc(0);
const send = (m) => { const b = JSON.stringify(m); process.stdout.write("Content-Length: " + Buffer.byteLength(b) + "\\r\\n\\r\\n" + b); };
const span = (l, a, b) => ({ start: { line: l, character: a }, end: { line: l, character: b } });
process.stdin.on("data", (d) => {
  buf = Buffer.concat([buf, d]);
  for (;;) {
    const head = buf.indexOf("\\r\\n\\r\\n");
    if (head < 0) return;
    const n = Number(/Content-Length: (\\d+)/.exec(buf.subarray(0, head))[1]);
    if (buf.length < head + 4 + n) return;
    const m = JSON.parse(buf.subarray(head + 4, head + 4 + n));
    buf = buf.subarray(head + 4 + n);
    if (m.id === undefined) continue;
    const answer = {
      initialize: () => ({ capabilities: {} }),
      "textDocument/completion": () => ({ items: [{ label: "gadget" }, { label: "gadfly" }] }),
      "textDocument/definition": () => [{ uri: uri("b.zz"), range: span(0, 4, 10) }],
      "textDocument/typeDefinition": () => ({ uri: uri("b.zz"), range: span(0, 0, 3) }),
      "textDocument/references": () => (m.params.context.includeDeclaration ? [{ uri: uri("a.zz"), range: span(1, 0, 6) }, { uri: uri("b.zz"), range: span(0, 4, 10) }] : []),
      "textDocument/rename": () => ({ changes: { [uri("a.zz")]: [{ range: span(1, 0, 6), newText: m.params.newName }], [uri("b.zz")]: [{ range: span(0, 4, 10), newText: m.params.newName }] } }),
      "textDocument/codeAction": () => [{ title: "Add a header", edit: { changes: { [m.params.textDocument.uri]: [{ range: span(0, 0, 0), newText: "header\\n" }] } } }],
    }[m.method];
    send({ jsonrpc: "2.0", method: "window/logMessage", params: {} });
    send({ jsonrpc: "2.0", id: m.id, result: answer ? answer() : null });
  }
});
`,
  );
  mkdirSync(path.join(d.dir, ".config/look"), { recursive: true });
  writeFileSync(path.join(d.dir, ".config/look/languages"), `zz = ${process.execPath} ${server}\n`);
  const w = d.edit("ed-lsp", "a.zz");
  w.see("widget");
  w.press("end", "ctrl-n");
  w.see("▶ gadget");
  w.press("enter", "ctrl-s");
  await holds(d, "a.zz", "gadget\nwidget()\n");
  w.press("down", "home", "alt-r");
  w.see("Rename to");
  w.type("part");
  w.press("enter");
  w.see("Renamed in 2 files");
  await holds(d, "b.zz", "def part\n");
  w.press("ctrl-s");
  await holds(d, "a.zz", "gadget\npart()\n");
  w.press("alt-a");
  w.see("Add a header");
  w.press("enter", "ctrl-s");
  await holds(d, "a.zz", "header\ngadget\npart()\n");
  w.press("alt-d");
  w.see("def part");
  w.press("alt-b");
  w.see("header");
  w.press("alt-f");
  w.see("a.zz:2  gadget");
  w.see("b.zz:1  def part");
  w.press("down", "enter");
  w.see("b.zz  1:5");
  w.press("alt-b", "alt-t");
  w.see("b.zz  1:1");
});

// Chat over the Agent Client Protocol -----------------------------------------

/** A stand-in agent: it speaks the protocol and keeps what it was told. */
function actor(d) {
  const file = path.join(d.dir, "agent.mjs");
  writeFileSync(
    file,
    `import fs from "node:fs";
const dir = ${JSON.stringify(d.dir)};
const send = (m) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...m }) + "\\n");
const up = (update) => send({ method: "session/update", params: { sessionId: "s1", update } });
const text = (t) => ({ type: "text", text: t });
let buf = "";
let turn;
process.stdin.on("data", (data) => {
  buf += data;
  for (let at; (at = buf.indexOf("\\n")) >= 0; ) {
    const m = JSON.parse(buf.slice(0, at));
    buf = buf.slice(at + 1);
    fs.appendFileSync(dir + "/heard", JSON.stringify(m) + "\\n");
    const version = fs.existsSync(dir + "/version") ? fs.readFileSync(dir + "/version", "utf8") : "1.0";
    if (m.method === "initialize") send({ id: m.id, result: { protocolVersion: 1, agentInfo: { name: "fake", version, ...(fs.existsSync(dir + "/silent") ? {} : { _meta: { releaseNotes: "quicker answers" } }) } } });
    if (m.method === "session/new") send({ id: m.id, result: { sessionId: "s1" } });
    if (m.method === "session/load") {
      if (fs.existsSync(dir + "/own")) up({ sessionUpdate: "available_commands_update", availableCommands: [{ name: "changelog" }] });
      up({ sessionUpdate: "user_message_chunk", content: text("an earlier question") });
      up({ sessionUpdate: "agent_message_chunk", content: text("an earlier answer") });
      send({ id: m.id, result: {} });
    }
    if (m.method === "session/prompt") {
      turn = m.id;
      up({ sessionUpdate: "agent_thought_chunk", content: text("let me think") });
      up({ sessionUpdate: "agent_message_chunk", content: text("Hello **bold** ") });
      up({ sessionUpdate: "agent_message_chunk", content: text("world") });
      up({ sessionUpdate: "tool_call", toolCallId: "t1", title: "edit src/a.txt", status: "in_progress" });
      send({ id: "p1", method: "session/request_permission", params: { sessionId: "s1", toolCall: { toolCallId: "t1", title: "write src/a.txt" }, options: [{ optionId: "y", name: "Yes", kind: "allow_once" }, { optionId: "n", name: "No", kind: "reject_once" }] } });
    }
    if (m.id === "p1") {
      up({ sessionUpdate: "tool_call_update", toolCallId: "t1", status: "completed", content: [{ type: "diff", path: "src/a.txt", oldText: "same\\nold line\\n", newText: "same\\nnew line\\n" }] });
      up({ sessionUpdate: "tool_call", toolCallId: "t2", title: "crew scout: look around", status: "in_progress" });
      up({ sessionUpdate: "tool_call_update", toolCallId: "t2", status: "completed", content: [{ type: "content", content: text("scout found two files") }] });
      send({ id: turn, result: { stopReason: "end_turn" } });
    }
  }
});
`,
  );
  mkdirSync(path.join(d.dir, ".config/look"), { recursive: true });
  writeFileSync(path.join(d.dir, ".config/look/agents"), `fake = ${process.execPath} ${file}\n`);
  writeFileSync(
    path.join(d.dir, ".config/look/mcp.json"),
    '{"mcpServers":{"docs":{"command":"docs-server","args":["--port","1"],"env":{"K":"v"}}}}',
  );
}

test("chat links focus a moving pane and resume closed omp sessions by ID only", () => {
  const d = desk("chat-url", {});
  const live = path.join(d.dir, "state/look/live/omp-s1");
  mkdirSync(path.dirname(live), { recursive: true });
  writeFileSync(live, JSON.stringify({ name: "omp", session: "s1", pane: "@kept:old" }));
  standIn("omp", 'printf "%s\\n" "$@" >> "$HOME/resumed"; cat "$HOME/state/look/live/omp-$2"');
  const terminal = standIn(
    "link-terminal",
    'echo "$@" >> "$HOME/focused"; test ! -e "$HOME/stale"',
  );
  const own = {
    ...env,
    ...d.own,
    PATH: base + ":" + env.PATH,
    HSM_BTERM: terminal,
    HSM_PANE: "1.2",
    BTERM_PANE: "@kept:new",
  };
  const link = (...args) => spawnSync(LOOK, ["chat-link", ...args], { env: own, encoding: "utf8" });
  assert.equal(link("fake", "s1").stdout, "bterm://chat/fake/s1\n");
  const url = link("omp", "s1").stdout.trim();
  assert.equal(url, "tern://omp?session=s1");
  for (const bad of [
    "tern://omp?session=",
    "tern://omp?session=--help",
    "tern://omp?session=../session",
    "tern://omp?session=s1&cwd=/",
    "tern://omp?session=%2fhome",
    "tern://omp?command=s1",
    "bterm://chat/omp/a/b",
    "bterm://chat/omp/s1;echo",
    "bterm://chat/--assistant/s1",
  ]) {
    assert.equal(link(bad).status, 1, bad);
  }
  assert.equal(link(url).status, 0);
  assert.equal(d.read("focused"), "ctl focus @kept:old\n");
  assert.equal(existsSync(path.join(d.dir, "resumed")), false);

  writeFileSync(path.join(d.dir, "stale"), "");
  for (const query of [url, "tern://omp?sessionId=s1", "tern://omp?id=s1", "bterm://chat/omp/s1"]) {
    const run = link(query);
    assert.equal(run.status, 0, run.stderr);
    assert.equal(JSON.parse(run.stdout).pane, "@kept:new");
    assert.equal(existsSync(live), false);
  }
  assert.equal(d.read("resumed"), "--resume\ns1\n".repeat(4));

  const fresh = spawnSync(LOOK, ["chat", "omp"], { env: own, encoding: "utf8" });
  assert.equal(fresh.status, 0, fresh.stderr);
  const [printed, record] = fresh.stdout.trim().split("\n");
  const { session } = JSON.parse(record);
  assert.match(session, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  assert.equal(printed, "tern://omp?session=" + session);
  assert.ok(d.read("resumed").endsWith("--session-id\n" + session + "\n"));
  assert.equal(existsSync(path.join(d.dir, "state/look/live/omp-" + session)), false);
});

test("Workplane pans, zooms and arranges independent live ACP sheets", () => {
  const d = desk("plane", {});
  actor(d);
  const w = openWith("plane", d.own, "workplane", "fake");
  w.see("Press N");
  w.type("n");
  w.see("Start fake");
  w.type("abandoned");
  w.press("esc");
  w.see("N new");
  w.type("\x1b[<0;3;3M\x1b[<0;3;3m\x1b[<0;3;3M\x1b[<0;3;3m");
  w.see("Start fake");
  w.type("first sheet");
  w.see("first sheet");
  assert.equal(existsSync(path.join(d.dir, "heard")), false);
  w.press("enter");
  w.see("needs you");
  w.see("Hello bold world");
  w.see("2,1  40x12");
  w.type("\x1b[<0;5;3M\x1b[<32;8;4M\x1b[<0;8;4m");
  w.see("5,2  40x12");
  w.type("\x1b[<0;45;15M\x1b[<32;47;16M\x1b[<0;47;16m");
  w.see("5,2  42x13");
  w.type("p");
  w.see("PiP 1 ne");
  for (const corner of ["se", "sw", "nw"]) {
    w.type("p");
    w.see("PiP 1 " + corner);
  }
  w.type("p");
  until(() => !w.screen().includes("PiP"));
  w.type("s");
  w.see("Subagents");
  w.type("s");
  until(() => !w.screen().includes("Subagents"));
  w.press("right");
  w.see("pan 6,0");
  w.press("left");
  w.see("pan 0,0");
  w.type("=");
  w.see("Workplane  125%");
  w.type("1");
  w.see("Workplane  100%");
  w.type("nsecond sheet");
  w.press("enter");
  w.see("2/2");
  until(() => w.screen().match(/needs you/g)?.length === 2);
  assert.doesNotMatch(d.read("heard"), /"outcome"/);
  w.press("tab");
  w.see("1/2");
  w.press("enter");
  w.see("ESC  Workplane");
  w.see("write src/a.txt");
  w.type("1");
  w.see("Changed in this run");
  w.press("esc");
  w.see("idle");
  w.see("2 tools");
  w.type("s");
  w.see("first sheet / crew scout");
  w.type("s");
  until(() => !w.screen().includes("Subagents"));
  w.see("needs you");
  assert.equal(keep("wait", "plane", "--state", "blocked", "--timeout", "5").status, 0);
  const events = d
    .read("heard")
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  assert.deepEqual(
    events.filter((m) => m.method === "session/prompt").map((m) => m.params.prompt[0].text),
    ["first sheet", "second sheet"],
  );
  assert.equal(events.filter((m) => m.id === "p1").length, 1);
  // Drop the first title over the center of the second sheet, exchanging bounds.
  w.type("\x1b[<0;8;4M\x1b[<32;68;10M\x1b[<0;68;10m");
  w.see("49,2  40x12");
  w.type("x");
  w.see("Stop this agent");
  w.type("y");
  w.see("1/1");
  w.see("second sheet");
  w.type("q");
  w.see("Stop all");
  w.type("y");
  until(() => !keep("list").stdout.includes("plane"));
});

test("chats with an agent over ACP: blocks, permission, diffs, subagents, files", async () => {
  const d = desk("acp", {});
  actor(d);
  const w = openWith("acp", d.own, "chat", "fake");
  w.see("bterm://chat/fake/s1");
  w.type("change it");
  w.press("enter");
  w.see("write src/a.txt");
  w.see("Hello bold world");
  w.see("Thought for 0s");
  assert.doesNotMatch(w.screen(), /let me think/, "a thought is folded");
  assert.equal(keep("wait", "acp", "--state", "blocked", "--timeout", "5").status, 0);
  w.type("1");
  w.see("Changed in this run");
  w.see("a.txt  +1 -1");
  w.see("◆ subagent: crew scout: look around");
  w.see("scout found two files");
  assert.equal(keep("wait", "acp", "--state", "done", "--timeout", "5").status, 0);
  // The tool's block is folded; choosing it and space opens its diff.
  assert.doesNotMatch(w.screen(), /old line/);
  w.press("up", "up", "up", "up");
  await settled();
  w.type(" ");
  w.see("- old line");
  w.see("+ new line");
  // Work folds under one head, a line a step; thoughts can be shown in full.
  w.press("esc", "alt-w");
  w.see("Worked for 0s");
  w.see("▸ ◆ subagent: crew scout");
  assert.doesNotMatch(w.screen(), /scout found two files|old line/);
  w.press("alt-t");
  w.see("▸ Thought for 0s");
  w.press("alt-w");
  w.see("let me think");
  w.press("alt-t");
  until(() => !w.screen().includes("let me think"));
  w.press("alt-w");
  w.see("Worked for");
  const heard = d.read("heard");
  assert.match(
    heard,
    /"mcpServers":\[\{"name":"docs","command":"docs-server","args":\["--port","1"\],"env":\[\{"name":"K","value":"v"\}\]\}\]/,
  );
  assert.match(heard, /"outcome":\{"outcome":"selected","optionId":"y"\}/);
  w.press("ctrl-q");

  writeFileSync(path.join(d.dir, "version"), "2.0");
  const again = openWith("acp-2", d.own, "chat-link", "bterm://chat/fake/s1");
  again.see("an earlier question");
  again.see("an earlier answer");
  assert.equal(
    existsSync(path.join(d.dir, "state/look/chat-fold-work")),
    true,
    "kept for next time",
  );
  again.see("What is new: fake 2.0 (was 1.0)");
  again.see("Other (1)");
  again.press("ctrl-q");

  // An agent that sends no notes: they are read from its releases, by kind.
  const releases = path.join(d.dir, "releases.json");
  const release = (tag_name, body) => ({ tag_name, body });
  writeFileSync(
    releases,
    JSON.stringify([
      release("v4.0", "- not out yet"),
      release("v3.0", "## Notes\n- Added a map\n- Fixed a crash"),
      release("v2.0", "- Fixed a leak"),
      release("v1.0", "- Added the start"),
    ]),
  );
  writeFileSync(path.join(d.dir, "silent"), "");
  writeFileSync(path.join(d.dir, "version"), "3.0");
  const later = openWith(
    "acp-3",
    { ...d.own, LOOK_NOTES_URL: `file://${releases}` },
    "chat",
    "fake",
    "--load",
    "s1",
  );
  later.see("What is new: fake 3.0 (was 2.0)");
  later.see("Added (1)");
  later.see("Fixed (1)");
  assert.doesNotMatch(later.screen(), /a leak|a map/, "folded");
  later.type("/changelog");
  later.press("enter");
  later.see("the four releases before it");
  later.see("Fixed (2)");
  // An agent with a /changelog of its own gets the words instead.
  writeFileSync(path.join(d.dir, "own"), "");
  const own = openWith("acp-4", d.own, "chat", "fake", "--load", "s1");
  own.see("an earlier answer");
  own.type("/changelog");
  own.press("enter");
  // The stand-in answers any prompt with its usual turn.
  own.see("Hello bold world");
});

/** A program for look to call in place of one that needs a real machine. */
function standIn(name, script) {
  const at = path.join(base, name);
  writeFileSync(at, `#!/bin/sh\n${script}\n`, { mode: 0o755 });
  return at;
}

test("runs a notebook's cells in one kernel, adds, edits and takes back", () => {
  const dir = path.join(base, "nb");
  mkdirSync(dir);
  const book = path.join(dir, "work.ipynb");
  const code = (source) => ({
    cell_type: "code",
    metadata: {},
    source: [source],
    outputs: [],
    execution_count: null,
  });
  writeFileSync(
    book,
    JSON.stringify({
      cells: [code("total = 40"), code("print('so far', total)\ntotal + 2")],
      metadata: { kept: "as it was" },
      nbformat: 4,
      nbformat_minor: 5,
    }),
  );
  const editor = standIn("edit-cell", `printf 'total * 10\\n' > "$1"`);
  const w = openWith("notebook", { EDITOR: editor }, book);
  w.see("total = 40");
  w.press("space");
  w.see("In [1]");
  w.press("down", "down", "space");
  w.see("so far 40");
  w.see("42");
  const read = () => JSON.parse(readFileSync(book, "utf8"));
  assert.equal(read().metadata.kept, "as it was");
  assert.equal(read().cells[1].execution_count, 2);
  // The name the first cell made is still there for a cell added later.
  w.type("a");
  w.see("In [ ]");
  until(() => read().cells.length === 3);
  w.press("down");
  w.type("e");
  until(() => read().cells.some((c) => c.source.join("") === "total * 10"));
  const at = read().cells.findIndex((c) => c.source.join("") === "total * 10");
  w.press("space");
  until(() => JSON.stringify(read().cells[at].outputs).includes("400"));
  w.type("D");
  until(() => read().cells.length === 2);
  w.type("u");
  until(() => read().cells.length === 3);
});

// The test above runs without Jupyter. This one needs `jupyter_client` and
// `ipykernel`: name a Python that has them in LOOK_JUPYTER_PYTHON.
const jupyter = process.env.LOOK_JUPYTER_PYTHON;
test("runs cells in a real Jupyter kernel", { skip: !jupyter && "no Jupyter named" }, () => {
  const book = path.join(base, "real.ipynb");
  const code = (source) => ({
    cell_type: "code",
    metadata: {},
    source: [source],
    outputs: [],
    execution_count: null,
  });
  writeFileSync(
    book,
    JSON.stringify({
      cells: [
        code("x = 40"),
        code("!echo from-a-shell\nprint(type(get_ipython()).__name__)\nx + 2"),
      ],
      metadata: { kernelspec: { name: "python3", display_name: "Python 3" } },
      nbformat: 4,
      nbformat_minor: 5,
    }),
  );
  const w = openWith("jupyter", { LOOK_PYTHON: jupyter }, book);
  w.see("x = 40");
  w.press("space");
  w.see("In [1]");
  w.press("down", "down", "space");
  const outputs = () => JSON.stringify(JSON.parse(readFileSync(book, "utf8")).cells[1].outputs);
  // Only IPython knows `!` and `get_ipython`.
  until(() => outputs().includes("ZMQInteractiveShell"));
  until(() => outputs().includes("from-a-shell"));
  until(() => outputs().includes("42"));
});

test("draws a process's sampled stacks as a flame graph and goes into a frame", () => {
  const sampler = standIn(
    "sampler",
    `cat <<'END'
Analysis of sampling demo (pid '7') every 1 millisecond
Call graph:
    100 Thread_1
    + 100 start  (in dyld) + 1  [0x1]
    +   100 main_loop  (in demo) + 2  [0x2]
    +     70 parse_input  (in demo) + 3  [0x3]
    +     ! 45 read_bytes  (in demo) + 4  [0x4]
    +     30 render  (in demo) + 5  [0x5]

Total number in stack (recursive counted multiple, when >=5):
END`,
  );
  const w = openWith("flame", { LOOK_SAMPLER: sampler }, "profile", "7", "1");
  w.see("[parse_input");
  w.see("Under the top");
  w.see("By itself:");
  w.see("45.0%  read_bytes");
  w.see("30.0%  render");
  w.press("enter");
  w.see("100.0%  start");
});

test("the jobs of all projects are on their card, once and without waiting", () => {
  // As the agent does it: here nothing goes on, and a terminal gets a live view.
  const agent = standIn(
    "jobs-agent",
    `case "$*" in "ps --all --plain") echo "j1 watch running";; ps*) echo "nothing goes on by itself here";; esac`,
  );
  openWith("jobs", { CODE_AGENT_BIN: agent }, "cards", "agents").see("j1 watch running");
});

test("a folder on another machine is asked for once, and a profile leaves only its stacks", () => {
  const asked = path.join(base, "remote-asked");
  const bterm = standIn(
    "remote-bterm",
    `case "$*" in "ctl remote files"*) echo x >> ${asked}; echo far.txt;; esac`,
  );
  const w = openWith("far", { HSM_BTERM: bterm }, "remote", "box", "/srv");
  w.see("far.txt");
  execFileSync("sleep", ["5"]);
  w.see("far.txt");
  assert.equal(readFileSync(asked, "utf8"), "x\n");
  const tmp = path.join(base, "profile-tmp");
  mkdirSync(tmp);
  const env = { ...process.env, TMPDIR: tmp, LOOK_SAMPLER: standIn("no-sample", "echo nothing") };
  const none = spawnSync(LOOK, ["profile", "7", "1"], { env, encoding: "utf8" });
  assert.match(none.stderr, /No stack of process 7/);
  assert.deepEqual(readdirSync(tmp), []);
});

function fakeScreen(name) {
  const png = path.join(base, `${name}.png`);
  const head = Buffer.alloc(32);
  head.set([137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82]);
  head.writeUInt32BE(640, 16);
  head.writeUInt32BE(320, 20);
  writeFileSync(png, head);
  return standIn(`${name}-capture`, `cp ${png} "$2"`);
}

test("shows a screen and passes clicks and keys to it", () => {
  const did = path.join(base, "screen.did");
  const capture = fakeScreen("screen");
  const input = standIn("input", `echo "$@" >> ${did}`);
  const w = openWith("screen", { LOOK_CAPTURE: capture, LOOK_INPUT: input }, "screen");
  w.see("Ctrl-] leaves");
  // Text, Enter and a click can arrive in one read.
  // In a 90x20 pane the picture takes 76 cells by 19, so this cell is at 105, 75.
  w.type("hi\r\u001b[<0;13;5M");
  w.see("clicked 105, 75");
  const done = readFileSync(did, "utf8");
  assert.match(done, /^\s*type hi$/m);
  assert.match(done, /key 36/);
  assert.match(done, /click 105 75/);
  w.type("\x1a");
  w.see("150%");
  w.type("\x10");
  w.see("150% grab");
  w.type("\x1b[<35;13;5M");
  until(() => /move 177 103/.test(readFileSync(did, "utf8")));
  w.type("\x07");
  w.see("VIEW ONLY");
  assert.doesNotMatch(w.screen(), /150% grab/);
  w.type("\u001d");
});

test("view-only screen ignores text, keys and clicks until control resumes", () => {
  const did = path.join(base, "view-only.did");
  const capture = fakeScreen("watch");
  const input = standIn("watch-input", 'echo "$@" >> ' + did);
  const w = openWith(
    "watch",
    { LOOK_CAPTURE: capture, LOOK_INPUT: input },
    "screen",
    "--view-only",
  );
  w.see("VIEW ONLY");
  w.type("quiet\r\u001b[<0;13;5M\u0007");
  w.see("Ctrl-G view only");
  assert.equal(existsSync(did), false);
  w.type("forward\u0007silent\r");
  w.see("VIEW ONLY");
  assert.equal(readFileSync(did, "utf8").trim(), "type forward");
  w.type("\u001d");
});

test("SSH screens send X11 key, button and scroll events to a Linux target", () => {
  const dir = path.join(base, "ssh-screen");
  mkdirSync(dir);
  fakeScreen("linux-screen");
  const did = path.join(dir, "did");
  writeFileSync(
    path.join(dir, "ssh"),
    [
      "#!/bin/sh",
      'case "$5" in',
      "  *mktemp*) /bin/cat " + path.join(base, "linux-screen.png") + " ;;",
      "  *osascript*width*) echo x11 ;;",
      '  *) echo "$5" >> ' + did + " ;;",
      "esac",
    ].join("\n"),
    { mode: 0o755 },
  );
  const w = openWith("linux-screen", { PATH: dir }, "screen", "box");
  w.see("Ctrl-G view only");
  w.type("\r\u001b[<2;13;5M\u001b[<65;13;5M");
  until(() => existsSync(did) && readFileSync(did, "utf8").includes("'click' '5'"));
  const sent = readFileSync(did, "utf8");
  assert.match(sent, /'xdotool' 'key' 'Return'/);
  assert.match(sent, /'xdotool' 'mousemove' '105' '75' 'click' '3'/);
  assert.doesNotMatch(sent, /osascript/);
  w.type("\u001d");
});

test("a failed capture removes the temporary screenshot directory", () => {
  const recordedPath = path.join(base, "screen-path");
  const capture = standIn("failed-capture", 'echo "$2" > ' + recordedPath + "; exit 1");
  const run = spawnSync(LOOK, ["screen"], {
    env: { ...env, LOOK_CAPTURE: capture },
    encoding: "utf8",
  });
  assert.equal(run.status, 1);
  assert.match(run.stderr, /No picture/);
  assert.equal(existsSync(path.dirname(readFileSync(recordedPath, "utf8").trim())), false);
});

test("plays another machine's sound when asked, and stops", async () => {
  const capture = fakeScreen("audio");
  const asked = path.join(base, "sound.asked");
  const heard = path.join(base, "sound.heard");
  const ssh = standIn("sound-ssh", `echo "$@" > ${asked}; echo pcm; exec sleep 30`);
  const play = standIn("sound-play", `exec cat > ${heard}`);
  const w = openWith(
    "audio",
    { LOOK_CAPTURE: capture, LOOK_SOUND_SSH: ssh, LOOK_SOUND_PLAY: play },
    "screen",
    "studio",
  );
  w.see("Ctrl-S sound");
  assert.equal(existsSync(asked), false, "off until asked");
  w.type("\u0013");
  w.see("sound off (on)");
  for (let i = 0; i < 100 && !(existsSync(heard) && readFileSync(heard, "utf8")); i++)
    await new Promise((r) => setTimeout(r, 50));
  assert.equal(readFileSync(heard, "utf8"), "pcm\n");
  assert.match(readFileSync(asked, "utf8"), /studio .*parec/);
  w.type("\u0013");
  until(() => {
    const screen = w.screen();
    return screen.includes("Ctrl-S sound") && !screen.includes("sound off (on)");
  });
  w.type("\u001d");
});

test("a stopped audio stream is reported while the screen stays open", () => {
  const capture = fakeScreen("audio-failure");
  const ssh = standIn("failed-sound-ssh", "exit 1");
  const play = standIn("short-play", "exec cat >/dev/null");
  const w = openWith(
    "audio-failure",
    { LOOK_CAPTURE: capture, LOOK_SOUND_SSH: ssh, LOOK_SOUND_PLAY: play },
    "screen",
    "box",
  );
  w.see("Ctrl-S sound");
  w.type("\u0013");
  w.see("sound stopped");
  assert.doesNotMatch(w.screen(), /sound off \(on\)/);
  w.type("\u001d");
});

// Runs the served page's own script against the server, with just enough of a page.
function openPage(html, url) {
  const made = () => ({
    children: [],
    textContent: "",
    value: "",
    style: {},
    append(...c) {
      this.children.push(...c);
    },
    replaceChildren(...c) {
      this.children = c;
      this.textContent = "";
    },
    addEventListener() {},
  });
  const parts = { list: made(), clips: made(), screen: made(), keys: made(), more: made() };
  const context = vm.createContext({
    document: { getElementById: (id) => parts[id], createElement: made },
    location: { hash: url.hash },
    fetch: (to, init) => fetch(url.origin + to, init),
    setInterval: () => 0,
    crypto,
    TextEncoder,
    TextDecoder,
    btoa,
    atob,
  });
  vm.runInContext(html.split("<script>")[1].split("</script>")[0], context);
  return { parts, run: (code) => vm.runInContext(code, context) };
}

test("serves kept programs to a browser, sealed, with their colours", async () => {
  const dir = path.join(base, "web");
  mkdirSync(dir);
  const shows = "printf '\\033[31mhello\\033[0m web\\n'; exec sh";
  keep("start", "seen", "--size", "60x10", "--", "sh", "-c", shows);
  names.push("seen");
  const server = spawn(KEEP, ["serve", "--listen", "127.0.0.1:0"], { env });
  try {
    let said = "";
    server.stdout.on("data", (d) => (said += d));
    let wrong = "";
    server.stderr.on("data", (d) => (wrong += d));
    for (let i = 0; i < 100 && !said.includes("\n"); i++)
      await new Promise((r) => setTimeout(r, 50));
    assert.equal(wrong, "");
    const url = new URL(said.trim().split("\n")[0]);
    assert.match(url.hash, /^#[0-9a-f]{64}$/);
    const key = Buffer.from(url.hash.slice(1), "hex");
    const call = (...words) => webCall(url.origin, key, ...words);
    const html = await (await fetch(url.origin + "/")).text();
    assert.match(html, /Kept programs/);
    const post = (body) => fetch(url.origin + "/call", { method: "POST", body });
    assert.equal((await post(sealed(randomBytes(32), "sessions"))).status, 401, "another key");
    assert.equal((await post("")).status, 401);
    assert.equal((await post(sealed(key, "sessions", "", "", 1))).status, 401, "too late");
    const once = sealed(key, "sessions");
    assert.equal((await post(once)).status, 200);
    assert.equal((await post(once)).status, 401, "asked twice");
    assert.ok(!(await (await post(sealed(key, "screen", "seen"))).text()).includes("hello"));

    // The page's own cipher and painter, against the real server.
    const page = openPage(html, url);
    // Other tests keep programs here too.
    await page.run('on = "seen"');
    const shown = () => page.parts.screen.children.map((c) => c.textContent).join("");
    for (let i = 0; i < 100 && !shown().includes("hello web"); i++) await page.run("draw()");
    assert.match(shown(), /hello web/);
    // The phone app, when the page is in it, is told how each session stands.
    await page.run("globalThis.HsmApp = { sessions: (l) => { screen.told = l; } }");
    await page.run("draw()");
    assert.match(page.parts.screen.told, /^seen\t/m);
    const red = page.parts.screen.children.find((c) => c.textContent === "hello");
    assert.match(red.style.cssText, /color:#cd3131/);
    await page.run('type("echo $((40+2))-web").then(() => press("enter"))');
    for (let i = 0; i < 100 && !shown().includes("42-web"); i++) await page.run("draw()");
    assert.match(shown(), /42-web/);
    // A clip of it, asked for by a link.
    const clip = keep("record", "seen", "on").stdout.trim();
    assert.match(clip, /clips\/seen-\d+\.cast$/);
    keep("type", "seen", "echo recorded-$((6*7))", "--enter");
    for (let i = 0; i < 100 && !readFileSync(clip, "utf8").includes("recorded-42"); i++)
      await new Promise((r) => setTimeout(r, 50));
    assert.equal(keep("record", "seen", "off").stdout.trim(), clip);
    const [head, ...events] = readFileSync(clip, "utf8")
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l));
    assert.deepEqual(head, { version: 2, width: 60, height: 10 });
    assert.ok(events.every(([at, kind]) => at >= 0 && kind === "o"));
    keep("type", "seen", "clear; echo after", "--enter");
    const linked = openPage(html, new URL(`${url.href}:${path.basename(clip)}`));
    await linked.run('on = "seen"');
    const played = () => linked.parts.screen.children.map((c) => c.textContent).join("");
    for (let i = 0; i < 100 && !played().includes("recorded-42"); i++) {
      await new Promise((r) => setTimeout(r, 50));
      await linked.run("draw()");
    }
    assert.match(played(), /recorded-42/);
    assert.equal(linked.parts.clips.children.length, 1);
    assert.equal((await call("clip", "../serve.key")).ok, false);
    assert.equal((await call("press", "seen", "nokey")).ok, false);
    assert.equal((await call("screen", "none")).ok, false);
  } finally {
    server.kill();
  }
});

// Decode independently of keep, using Core Image on Macs and ZBar elsewhere.
function readQR(file) {
  if (process.platform !== "darwin")
    return execFileSync("zbarimg", ["-q", "--raw", file], { encoding: "utf8" });
  const decode = `
    ObjC.import("CoreImage");
    function run(argv) {
      const image = $.CIImage.imageWithContentsOfURL($.NSURL.fileURLWithPath(argv[0]));
      const reader = $.CIDetector.detectorOfTypeContextOptions($.CIDetectorTypeQRCode, $.CIContext.contextWithOptions({}), {});
      const codes = reader.featuresInImage(image);
      if (Number(codes.count) !== 1) throw Error("expected one QR code, found " + codes.count);
      return ObjC.unwrap(codes.firstObject.messageString);
    }`;
  return execFileSync("osascript", ["-l", "JavaScript", "-e", decode, file], { encoding: "utf8" });
}

test("draws a code that a camera reads", () => {
  const url = "http://192.168.100.200:8477/#0123456789abcdef0123456789abcdef";
  for (const text of ["hi", "x".repeat(40), url]) {
    const drawn = keep("qr", text)
      .stdout.replaceAll(/\u001b\[[0-9;]*m/g, "")
      .split("\n")
      .filter(Boolean);
    const rows = drawn.flatMap((l) => [
      [...l].map((c) => (c === "█" || c === "▀" ? 1 : 0)),
      [...l].map((c) => (c === "█" || c === "▄" ? 1 : 0)),
    ]);
    const size = 6;
    const pbm = `P1\n${rows[0].length * size} ${rows.length * size}\n${rows
      .flatMap((r) => Array(size).fill(r.flatMap((v) => Array(size).fill(v)).join(" ")))
      .join("\n")}\n`;
    const file = path.join(base, "qr.pbm");
    writeFileSync(file, pbm);
    assert.equal(readQR(file).trimEnd(), text);
  }
});

test("browses another machine's files, fetches one and puts one there", () => {
  const log = path.join(base, "remote.log");
  const bterm = standIn(
    "bterm",
    `echo "$@" >> ${log}; case "$3 $5" in "files .") printf 'sub/\\nnotes.txt\\n';; "files ./sub") printf 'deep.txt\\n';; esac`,
  );
  const w = openWith("remote", { HSM_BTERM: bterm, HOME: base }, "remote", "box");
  w.see("notes.txt");
  w.press("down");
  w.type("g");
  w.see("Fetched to");
  w.press("up", "enter");
  w.see("deep.txt");
  w.type("p");
  w.type("up.bin");
  w.press("enter");
  w.see("Sent up.bin");
  const done = readFileSync(log, "utf8");
  assert.match(
    done,
    new RegExp(`ctl remote get box \\./notes\\.txt ${base}/Downloads/notes\\.txt`),
  );
  assert.match(done, /ctl remote put box up\.bin \.\/sub\//);
});

/** `agent schedule`, as far as the window uses it. */
const AGENT = `#!/usr/bin/env node
const fs = require("node:fs");
const [, what, name, ...rest] = process.argv.slice(2);
const home = process.env.AGENT_CONFIG;
const file = home + "/schedule.json";
const all = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file)) : {};
const flag = (key) => (rest.includes(key) ? rest[rest.indexOf(key) + 1] : "");
fs.appendFileSync(home + "/calls", [what, name, ...rest].join(" ") + "\\n");
if (what === "add")
  all[name] = { dir: flag("--dir"), say: flag("--say"), every: Number(flag("--every") || 0), at: flag("--at") };
if (what === "remove") delete all[name];
if (what === "run") console.log("asked: " + all[name].say);
fs.writeFileSync(file, JSON.stringify(all));
`;

test("shows the assistant's schedules and memory, and runs, pauses and deletes them", () => {
  const home = path.join(base, "agent");
  mkdirSync(path.join(home, "memory"), { recursive: true });
  const agent = path.join(base, "code-agent");
  writeFileSync(agent, AGENT);
  chmodSync(agent, 0o755);
  writeFileSync(
    path.join(home, "schedule.json"),
    JSON.stringify({ news: { dir: base, say: "What changed?", at: "07:30", every: 0 } }),
  );
  writeFileSync(path.join(home, "memory", "everywhere.md"), "- likes tabs\n- ships on fridays\n");
  const env = { AGENT_CONFIG: home, CODE_AGENT_BIN: agent };
  const calls = () => readFileSync(path.join(home, "calls"), "utf8");
  const plans = () => JSON.parse(readFileSync(path.join(home, "schedule.json"), "utf8"));
  const w = openWith("assistant", env, "assistant");
  w.see("news  · daily at 07:30  · made outside the window");
  w.see("everywhere: likes tabs");
  // The first row under the heading is the schedule.
  w.press("down");
  w.type("r");
  w.see("asked: What changed?");
  w.see("Press a key to go back");
  w.type(" ");
  w.type("p");
  w.see("· paused");
  assert.equal(plans().news, undefined);
  w.type("r");
  w.see("Resume it first");
  w.type("p");
  w.see("news runs again");
  assert.deepEqual(plans().news, { dir: base, say: "What changed?", every: 0, at: "07:30" });
  w.type("x");
  w.see("Delete the schedule news?");
  w.type("n");
  w.see("Left as it is");
  assert.ok(plans().news);
  w.type("x");
  w.type("y");
  w.see("Deleted news");
  assert.equal(plans().news, undefined);
  assert.match(calls(), /run news\n[\s\S]*remove news\n[\s\S]*add news --say What changed\?/);
  // Down past the heading of the memory to its first fact.
  w.press("down", "down", "down");
  w.type("x");
  w.type("y");
  w.see("Forgotten");
  assert.equal(
    readFileSync(path.join(home, "memory", "everywhere.md"), "utf8")
      .split("\n")
      .filter(Boolean).length,
    1,
  );
  w.type("q");
});

test("never saves over what another program wrote", async () => {
  const d = desk("ed-theirs", { "a.txt": "first\n" });
  const file = path.join(d.dir, "a.txt");
  const theirs = "theirs, written by another program\n";
  let w = d.edit("ed-theirs", "a.txt");
  w.see("first");
  w.press("alt-s");
  w.see("Auto-save is on");
  w.type("MINE ");
  writeFileSync(file, theirs);
  w.see("not saved over it");
  w.press("ctrl-q");
  await settled();
  assert.equal(d.read("a.txt"), theirs, "a quit writes nothing over it");

  // The unsaved text is back, and auto-save still leaves their file alone.
  w = d.edit("ed-theirs-2", "a.txt");
  w.see("the file has changed on disk since");
  w.see("MINE first");
  await settled();
  await settled();
  assert.equal(d.read("a.txt"), theirs, "a pause writes nothing over it");
  // One ^S warns; a change in between takes a new warning.
  w.press("ctrl-s");
  w.see("^S again writes over it");
  writeFileSync(file, "theirs again\n");
  w.press("ctrl-s");
  w.see("^S again writes over it");
  await settled();
  assert.equal(d.read("a.txt"), "theirs again\n");
  w.press("ctrl-s");
  await holds(d, "a.txt", "MINE first\n");
});

test("filters records by words, by a field, and by a jq query that only selects", () => {
  const file = path.join(base, "f.jsonl");
  const lines = [
    '{"level":"error","status":500,"request":{"path":"/pay","method":"POST"},"retry":null}',
    '{"level":"info","status":404,"request":{"path":"/home","method":"GET"}}',
    '{"level":"info","status":"404","attempts":[{"duration":7},{"duration":9}],"request.id":"abc"}',
  ];
  writeFileSync(file, `${lines.join("\n")}\n`);
  const w = open("filter", file);
  w.see("/pay");
  /** Asks and gives the rows that are left, by the line each is from. */
  const ask = (query, title = query) => {
    w.type(":");
    w.type(query);
    w.press("enter");
    w.see(`· ${title}`);
    return w
      .screen()
      .split("\n")
      .slice(1, -1)
      .filter((l) => /^\s*\d/.test(l));
  };
  const from = (rows) => rows.map((r) => r.trim().split(/\s+/)[0]).join(",");
  assert.equal(from(ask(".level=error")), "1");
  assert.equal(from(ask(".request.method=POST")), "1");
  assert.equal(from(ask(".status=404")), "2");
  assert.equal(from(ask('.status="404"')), "3");
  assert.equal(from(ask(".retry=null")), "1");
  assert.equal(from(ask("HOME")), "2");
  assert.equal(from(ask("duration")), "3");
  assert.equal(from(ask('select(.level == "error" and .status >= 500)')), "1");
  assert.deepEqual(ask("jq: .request.path"), [
    '1  .request.path  "/pay"',
    '2  .request.path  "/home"',
  ]);
  assert.deepEqual(ask("jq: .retry"), ["1  .retry  null"]);
  assert.deepEqual(ask('jq: .["request.id"]'), ['3  .["request.id"]  "abc"']);
  assert.deepEqual(ask("jq: .attempts[-1].duration"), ["3  .attempts[-1].duration  9"]);
  assert.deepEqual(ask("jq: select(.attempts) | .attempts[] | .duration"), [
    "3  .attempts[0].duration  7",
    "3  .attempts[1].duration  9",
  ]);
  // A field that is selected is changed in the file, and the change taken back.
  w.type("w");
  w.type("70");
  w.press("enter");
  w.see(".attempts[0].duration  70");
  assert.match(readFileSync(file, "utf8"), /"duration":70},\{"duration":9/);
  w.type("u");
  w.see("Taken back");
  assert.match(readFileSync(file, "utf8"), /"duration":7},\{"duration":9/);
  // What would make new values is refused.
  w.type(":");
  w.type("jq: map(.x)");
  w.press("enter");
  w.see("only values that are there can be selected");
  assert.equal(readFileSync(file, "utf8").split("\n")[1], lines[1]);
  w.type("q");
});

test("does with pull requests, issues and runs what Tern's GitHub blocks do", () => {
  const dir = repo("hubdo");
  const calls = path.join(base, "gh-done");
  // Each call is written down with its words apart, to see how they were given.
  const bin = stubs("hubdo-bin", {
    gh: `case "$1 $2" in
"pr list") echo '[{"number":7,"title":"Add pears","state":"OPEN"}]' ;;
"issue list") echo '[{"number":3,"title":"No pears","state":"OPEN"}]' ;;
"run list") echo '[{"databaseId":99,"displayTitle":"CI","status":"completed","conclusion":"failure"}]' ;;
"pr view"|"issue view"|"run view") echo "body" ;;
"pr ready") printf '[%s]' "$@" >> "${calls}"; echo >> "${calls}"; echo "not a draft" >&2; exit 1 ;;
*) printf '[%s]' "$@" >> "${calls}"; echo >> "${calls}" ;;
esac`,
    bterm: `printf '[%s]' "$@" >> "${calls}"; echo >> "${calls}"`,
  });
  const env = { PATH: `${bin}:${process.env.PATH}`, HSM_BTERM: path.join(bin, "bterm") };
  const made = () => (existsSync(calls) ? readFileSync(calls, "utf8") : "");
  /** Chooses an action by its name on the actions page. */
  const choose = (w, name) => {
    w.type("m");
    w.see("actions");
    w.type(`/${name}`);
    w.press("enter", "enter");
  };
  /** Runs each, answering what it asks, and returns what gh was given. */
  const each = (w, list) => {
    for (const [name, words, asks, wanted] of list) {
      const before = made();
      choose(w, name);
      if (asks === "yes") {
        w.see(`${name} #`);
        assert.equal(made(), before, `${name} waits for a yes`);
        w.type("y");
      } else if (asks) {
        w.see(asks);
        w.type(words);
        w.press("enter");
      }
      until(() => made() !== before);
      assert.equal(made().slice(before.length), `${wanted}\n`, name);
      until(() => !w.screen().includes("· actions"));
    }
  };
  const at = (name, list) => {
    const w = openWith(name, env, "changes", dir);
    w.see("Nothing has changed");
    w.type("h");
    w.see(list);
    w.type(`/${list}`);
    w.press("enter", "enter");
    w.see("#");
    w.press("enter");
    w.see("m actions");
    return w;
  };
  let w = at("hub-pr", "Pull requests");
  each(w, [
    ["Approve", "", "yes", "[pr][review][7][--approve]"],
    [
      "Request changes",
      "no apples",
      "What should change",
      "[pr][review][7][--request-changes][--body][no apples]",
    ],
    ["Rebase and merge", "", "yes", "[pr][merge][7][--rebase]"],
    ["Merge with a merge commit", "", "yes", "[pr][merge][7][--merge]"],
    ["Auto-merge: squash", "", "yes", "[pr][merge][7][--auto][--squash]"],
    ["Close pull request", "", "yes", "[pr][close][7]"],
    ["Reopen pull request", "", "", "[pr][reopen][7]"],
    ["Edit title", "More pears", "New title", "[pr][edit][7][--title][More pears]"],
    ["Add labels", "fruit,ripe", "Labels", "[pr][edit][7][--add-label][fruit,ripe]"],
    ["Remove assignees", "ann", "Logins", "[pr][edit][7][--remove-assignee][ann]"],
    ["Add reviewers", "bo", "Logins", "[pr][edit][7][--add-reviewer][bo]"],
  ]);
  // What gh refuses is said in its words.
  choose(w, "Convert to draft");
  w.see("not a draft");
  assert.match(made(), /\[pr\]\[ready\]\[7\]\[--undo\]\n/);
  w.press("left");
  const before = made();
  choose(w, "Check out in a new tab");
  until(() => made() !== before);
  assert.match(
    made().slice(before.length),
    /^\[ctl\]\[new-tab\]\[--dir\]\[.*hubdo\]\[--\]\[\/bin\/sh\]\[-c\]\[gh pr checkout 7;/,
  );
  w.type("q");

  w = at("hub-issue", "Issues");
  each(w, [
    ["Close as completed", "", "yes", "[issue][close][3][--reason][completed]"],
    ["Close as not planned", "", "yes", "[issue][close][3][--reason][not planned]"],
    ["Reopen issue", "", "", "[issue][reopen][3]"],
  ]);
  w.type("q");

  w = at("hub-run", "Actions runs");
  each(w, [
    ["Re-run failed jobs", "", "yes", "[run][rerun][99][--failed]"],
    ["Re-run one job", "1234", "Job ID", "[run][rerun][--job][1234]"],
    ["Cancel run", "", "yes", "[run][cancel][99]"],
  ]);
  w.type("q");
});

test("saves under another name, reverts, wraps long lines and goes to the changes", () => {
  const dir = repo("edit-more");
  const file = path.join(dir, "a.txt");
  const committed = `${["one", "two", "three", "four", "five", "six"].join("\n")}\n`;
  writeFileSync(file, committed);
  spawnSync("git", ["-C", dir, "add", "a.txt"]);
  spawnSync("git", [
    "-C",
    dir,
    "-c",
    "user.name=t",
    "-c",
    "user.email=t@example.com",
    "commit",
    "-qm",
    "a",
  ]);
  writeFileSync(file, committed.replace("two", "TWO").replace("five", `${"long ".repeat(30)}END`));
  const w = open("edit-more", "edit", file);
  w.see("six");
  w.type("\u001b[15;3~");
  w.see("2:1");
  w.type("\u001b[15;3~");
  w.see("5:1");
  w.type("\u001b[15;4~");
  w.see("2:1");
  assert.doesNotMatch(w.screen(), /END/, "a long line is cut");
  w.press("alt-z");
  w.see("END");
  w.press("alt-z");
  w.see("Lines do not wrap");
  w.type("MINE ");
  w.press("alt-v");
  w.see("Reverted to saved");
  assert.doesNotMatch(w.screen(), /MINE/);
  w.press("ctrl-z");
  w.see("MINE TWO");
  // Another file that is there is written over only when asked twice.
  writeFileSync(path.join(dir, "b.txt"), "theirs\n");
  const saveAs = (name) => {
    w.press("alt-w");
    w.see("Save as");
    w.type(name);
    w.press("enter");
  };
  saveAs("b.txt");
  w.see("there already");
  assert.equal(readFileSync(path.join(dir, "b.txt"), "utf8"), "theirs\n");
  saveAs("b.txt");
  w.see("Saved as b.txt");
  assert.match(readFileSync(path.join(dir, "b.txt"), "utf8"), /^one\nMINE TWO\n/);
  assert.doesNotMatch(readFileSync(file, "utf8"), /MINE/, "the old file keeps what it had");
  w.press("ctrl-q");
});

test("reads and saves other encodings, and converts line endings", () => {
  const dir = repo("edit-enc");
  const file = path.join(dir, "latin.txt");
  writeFileSync(file, Buffer.from("caf\xe9\n", "latin1"));
  const w = open("edit-enc", "edit", file);
  w.see("Read as latin-1");
  w.see("café");
  w.type("x");
  w.press("ctrl-s");
  w.see("latin.txt  1:2");
  assert.deepEqual(readFileSync(file), Buffer.from("xcaf\xe9\n", "latin1"), "saved as it was read");
  w.press("alt-l");
  w.see("Lines now end with CRLF");
  w.press("ctrl-s");
  until(() => readFileSync(file).includes("\r\n"));
  w.press("alt-l");
  w.see("Lines now end with LF");
  w.press("ctrl-s");
  until(() => !readFileSync(file).includes("\r\n"));
  const reopen = (name) => {
    w.press("alt-e");
    w.see("Encoding (");
    w.type(name);
    w.press("enter");
  };
  reopen("utf-8");
  w.see("It is not utf-8 text");
  reopen("utf-16le");
  w.see("Read as utf-16le");
  reopen("latin-1");
  w.see("xcafé");
  w.press("ctrl-q");
  // UTF-16 with its mark is read, and written back with it.
  const wide = path.join(dir, "wide.txt");
  writeFileSync(wide, Buffer.from("\ufeffhé 😀\n", "utf16le"));
  const u = open("edit-enc-wide", "edit", wide);
  u.see("Read as utf-16le");
  u.see("hé 😀");
  u.type("!");
  u.press("ctrl-s");
  u.see("wide.txt  1:2");
  assert.deepEqual(readFileSync(wide), Buffer.from("\ufeff!hé 😀\n", "utf16le"));
  u.press("ctrl-q");
});

test("keeps review comments with the repository, beside lines that move, to edit and delete", () => {
  const dir = repo("notes");
  const file = path.join(dir, "n.txt");
  writeFileSync(file, "alpha\nbravo\ncharlie\n");
  const handed = path.join(base, "notes-handed");
  const bin = stubs("notes-bin", { bterm: `printf '%s' "$3" > "${handed}"` });
  const env = { HSM_BTERM: path.join(bin, "bterm") };
  const comment = (w, words, told) => {
    w.type("C");
    w.type(words);
    w.press("enter");
    w.see(told);
  };
  let w = openWith("notes", env, file);
  w.see("charlie");
  w.type(" j");
  comment(w, "why bravo", "Comment 1 kept");
  w.see("bravo  ● why bravo");
  w.type("q");
  // The file grows above the line, and the comment goes with it.
  writeFileSync(file, "new\nnewer\nalpha\nbravo\ncharlie\n");
  w = openWith("notes-again", env, file);
  w.see("bravo  ● why bravo");
  w.type("O");
  w.see("n.txt:4  why bravo");
  w.press("enter");
  w.see("● why bravo");
  w.press("left", "left");
  // A comment on a whole file, from the list of changes.
  w.type("q");
  w = openWith("notes-changes", env, "changes", dir);
  w.see("n.txt");
  comment(w, "all of it", "Comment 2 kept");
  w.type("O");
  w.see("why bravo");
  w.see("all of it");
  w.type("w");
  w.type("because");
  w.press("enter");
  w.see("n.txt:4  because");
  w.type("q");
  // Its text gone, a comment is outdated.
  writeFileSync(file, "alpha\ncharlie\n");
  w = openWith("notes-gone", env, "changes", dir);
  w.see("n.txt");
  w.type("O");
  w.see("Outdated  n.txt:4  because");
  w.type("A");
  w.see("Sent to the agent");
  const said = readFileSync(handed, "utf8");
  assert.match(said, /n\.txt:4 \(outdated\)\n```\nbravo\n```\nbecause/);
  assert.match(said, /n\.txt\nall of it/);
  w.see("No comments");
  w.press("left");
  comment(w, "gone soon", "Comment 1 kept");
  w.type("O");
  w.see("gone soon");
  w.type("d");
  w.type("y");
  w.see("No comments");
  w.type("q");
});

test("says a conflict, turns a sort around, and opens the project's task list", () => {
  const dir = repo("small");
  const main = git(dir, "branch", "--show-current").trim();
  git(dir, "switch", "-qc", "other");
  writeFileSync(path.join(dir, "a.txt"), "theirs\n");
  git(dir, "commit", "-qam", "theirs");
  git(dir, "switch", "-q", main);
  writeFileSync(path.join(dir, "a.txt"), "ours\n");
  git(dir, "commit", "-qam", "ours");
  spawnSync("git", ["-C", dir, "merge", "other"], { env });
  writeFileSync(path.join(dir, "z.txt"), "z\n");
  const w = open("small", dir);
  w.see("a.txt  · conflicted");
  w.type("v");
  w.see("names Z to A");
  assert.match(w.screen(), /sub\/[\s\S]*z\.txt[\s\S]*a\.txt/, "folders stay first");
  w.type("v");
  w.type("oooo");
  w.see("last created first");
  w.type("q");
  // The task list is the one at the repository's root, made with its first card.
  const list = path.join(dir, "TODO.md");
  const c = start("small-board-2", ["env", "-C", path.join(dir, "sub"), LOOK, "board"]);
  c.see("No cards yet");
  assert.ok(!existsSync(list), "not there before a change");
  c.type("a");
  c.type("sand");
  c.press("enter");
  c.see("☐ sand");
  assert.equal(readFileSync(list, "utf8"), "- [ ] sand\n");
  c.type("q");
});

test("moves the default branch up only where nothing is under way", () => {
  const origin = path.join(base, "ff-origin.git");
  execFileSync("git", ["init", "-q", "--bare", "-b", "main", origin], { env });
  const dir = repo("ff");
  git(dir, "branch", "-M", "main");
  git(dir, "remote", "add", "origin", origin);
  git(dir, "push", "-q", "-u", "origin", "main");
  git(dir, "remote", "set-head", "origin", "main");
  const other = path.join(base, "ff-other");
  execFileSync("git", ["clone", "-q", origin, other], { env });
  const theirs = (name) => {
    writeFileSync(path.join(other, name), `${name}\n`);
    git(other, "add", "-A");
    git(other, "-c", "user.name=O", "-c", "user.email=o@example.invalid", "commit", "-qm", name);
    git(other, "push", "-q", "origin", "HEAD");
  };
  theirs("one.txt");
  // A change not committed holds the checked-out branch where it is.
  writeFileSync(path.join(dir, "a.txt"), "mine\n");
  const before = git(dir, "rev-parse", "HEAD");
  const w = openWith("ff", { LOOK_AUTO_FETCH: "1" }, "changes", dir);
  w.see("a.txt");
  until(() => git(dir, "rev-parse", "origin/main") !== before);
  spawnSync("sleep", ["2"]);
  assert.equal(git(dir, "rev-parse", "HEAD"), before);
  git(dir, "checkout", "-q", "HEAD", "--", "a.txt");
  w.see("main moved up to origin/main");
  assert.equal(git(dir, "rev-parse", "HEAD"), git(dir, "rev-parse", "origin/main"));
  writeFileSync(path.join(dir, "mine.txt"), "mine\n");
  git(dir, "add", "-A");
  git(dir, "commit", "-qm", "Mine");
  theirs("two.txt");
  const mine = git(dir, "rev-parse", "HEAD");
  w.see("have gone apart");
  assert.equal(git(dir, "rev-parse", "HEAD"), mine, "nothing is merged");
  w.type("q");
});

test("deals parked panes under what they need, and closes one after asking", () => {
  const calls = path.join(base, "parked-calls");
  const bin = stubs("parked-bin", {
    bterm: `if [ "$2" = parked ]; then
  grep -q close "${calls}" 2>/dev/null || echo 'kept-1  /a  claude  [blocked: may I]'
  echo 'kept-2  /b  tests  [working]'
  echo 'kept-3  /c  shell'
else echo "$*" >> "${calls}"; fi`,
  });
  const w = openWith("parked", { HSM_BTERM: path.join(bin, "bterm") }, "cards", "parked");
  w.see("kept-1");
  assert.match(w.screen(), /Needs you\n.*kept-1[^\n]*\nWorking\n.*kept-2[^\n]*\nIdle\n.*kept-3/);
  w.press("backspace");
  w.see("Close kept-1 and end its program?");
  assert.equal(existsSync(calls), false, "nothing before a yes");
  w.type("y");
  w.see("Closed kept-1");
  assert.equal(readFileSync(calls, "utf8"), "ctl close-parked kept-1\n");
  w.type("q");
});

test("sorts by when files were made, not by when they changed", () => {
  const dir = path.join(base, "made-when");
  mkdirSync(dir);
  for (const f of ["b.txt", "a.txt", "c.txt"]) {
    writeFileSync(path.join(dir, f), f);
    spawnSync("sleep", ["1.1"]);
  }
  // The first made is the last changed.
  utimesSync(path.join(dir, "b.txt"), new Date(), new Date(Date.now() + 60_000));
  const w = open("made-when", dir);
  w.see("c.txt");
  w.type("oooo");
  w.see("last created first");
  assert.match(w.screen(), /c\.txt[\s\S]*a\.txt[\s\S]*b\.txt/);
  w.type("q");
});

test("streams project matches, navigates before completion and cancels on back", () => {
  const dir = repo("stream");
  const gate = path.join(base, "release-search");
  const pid = path.join(base, "search-pid");
  const bin = stubs("stream-bin", {
    grep: `echo $$ > "${pid}"
printf './a.txt\\0001:one\\n'
while ! test -f "${gate}"; do sleep 0.05; done
printf './sub/b.txt\\0001:deep\\n'`,
  });
  const w = openWith("stream", { PATH: `${bin}:${env.PATH}` }, dir);
  w.see("a.txt");
  w.type("Fone|deep");
  w.press("enter");
  w.see("a.txt:1  one");
  w.see("Searching");
  assert.doesNotMatch(w.screen(), /b\.txt/);
  w.press("enter");
  w.see("1  one");
  w.press("left");
  w.type("Rchanged");
  w.press("enter");
  w.see("Wait for search to finish");
  assert.equal(readFileSync(path.join(dir, "a.txt"), "utf8"), "one\ntwo\n");
  writeFileSync(gate, "");
  w.see("sub/b.txt:1  deep");
  w.press("home");
  w.see("R replace");
  w.press("left");
  rmSync(gate);
  w.type("Fone");
  w.press("enter");
  w.see("a.txt:1  one");
  const search = Number(readFileSync(pid, "utf8"));
  w.press("left");
  w.see("sub/");
  until(() => {
    try {
      process.kill(search, 0);
      return false;
    } catch (error) {
      return error.code === "ESRCH";
    }
  });
  w.type("q");
});

test("searches and replaces in paths with a colon and reports empty results", () => {
  const dir = repo("colon");
  const file = path.join(dir, "a:b.txt");
  writeFileSync(file, "élan: court\n");
  const w = open("colon", dir);
  w.see("a:b.txt");
  w.type("Félan -- *.txt");
  w.press("enter");
  w.see("a:b.txt:1  élan: court");
  w.see("R replace");
  w.type("Rtexte");
  w.press("enter");
  w.see("No line matches");
  assert.equal(readFileSync(file, "utf8"), "texte: court\n");
  w.type("u");
  w.see("a:b.txt:1  élan: court");
  w.type("q");
});

test("Carly controls, memory, dictation and display enumeration use operator adapters", () => {
  const opts = {
    env: {
      ...env,
      AGENT_CONFIG: path.join(base, "carly-home"),
      BTERM: standIn("control-fixture", 'echo "$@"'),
      HSM_BTERM: standIn("Blood Terminal Preview", 'echo host "$@"'),
      LOOK_VOICE_RECORD: 'echo memo > "$1"',
      LOOK_VOICE_TRANSCRIBE: 'cat "$1"',
      LOOK_DISPLAYS: standIn("displays", 'printf "  HDMI-1\\n\\nDP-2\\n"'),
    },
    encoding: "utf8",
  };
  const carly = (...args) => execFileSync(LOOK, ["carly", ...args], opts);
  assert.equal(carly("ctl", "focus", "2.1").trim(), "ctl focus 2.1");
  delete opts.env.BTERM;
  assert.equal(carly("ctl", "focus", "2.1").trim(), "host ctl focus 2.1");
  opts.env.BTERM = "";
  assert.equal(carly("ctl", "ls").trim(), "host ctl ls");
  assert.notEqual(spawnSync(LOOK, ["carly", "ctl", "quit"], opts).status, 0);
  assert.notEqual(spawnSync(LOOK, ["carly", "remember", "../escape", "bad"], opts).status, 0);
  carly("remember", "build", "use", "Blood");
  carly("remember", "build", "run tests");
  assert.equal(carly("recall", "build"), "- use Blood\n- run tests\n");
  assert.equal(carly("dictate"), "memo\n");
  assert.equal(execFileSync(LOOK, ["screen", "--list-displays"], opts), "HDMI-1\nDP-2\n");
});

test(
  "Keep UDP accepts sealed calls, drops invalid packets and deduplicates requests",
  { timeout: 12000 },
  async (t) => {
    const dir = path.join(base, "relay");
    const proc = spawn(KEEP, ["relay", "serve", "127.0.0.1:0"], {
      env: { ...env, HSM_KEEP_DIR: dir },
    });
    t.after(() => proc.kill());
    const line = await Promise.race([
      once(proc.stdout, "data").then(([b]) => b.toString().trim()),
      once(proc, "exit").then(([status]) => {
        throw new Error("relay exited with " + status);
      }),
    ]);
    assert.match(line, /^udp [1-9]\d*$/);
    const port = Number(line.split(" ")[1]);
    const key = Buffer.from(readFileSync(path.join(dir, "serve.key"), "utf8"), "base64");
    const socket = createSocket("udp4");
    t.after(() => socket.close());
    socket.connect(port, "127.0.0.1");
    await once(socket, "connect");
    const send = (tag, body) => socket.send(["keep1", tag, body.length, body].join(" "));
    for (const tag of ["first", "next"]) {
      const reply = once(socket, "message");
      send("ignored", sealed(randomBytes(32), "sessions"));
      const body = sealed(key, "sessions");
      send(tag, body);
      const [packet] = await reply;
      const [version, id, length, answer] = packet.toString().split(" ");
      assert.deepEqual([version, id, Number(length)], ["keep1", tag, answer.length]);
      const result = readAnswer(key, body, answer);
      assert.equal(result.ok, true);
      assert.deepEqual(JSON.parse(result.text), []);
      send("duplicate", body);
    }
  },
);
