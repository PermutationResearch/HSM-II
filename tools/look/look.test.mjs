// Drives the built program as a person would, in a terminal that `keep` holds.
// Build both first: (cd ../keep && blood build -o keep) && blood build -o look && node --test
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { after, test } from "node:test";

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
  names.push(name);
  const r = keep("start", name, "--size", "90x20", "--", LOOK, ...args);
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
  assert.equal(keep("list").stdout, "");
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
  w.see("space mark");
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
