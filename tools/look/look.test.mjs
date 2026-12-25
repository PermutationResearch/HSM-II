// Drives the built program as a person would, in a terminal that `keep` holds.
// Build both first: (cd ../keep && blood build -o keep) && blood build -o look && node --test
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  chmodSync,
  existsSync,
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
import vm from "node:vm";
import { sealed, webCall } from "../keep/webcall.mjs";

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
  assert.equal(keep("list").stdout, "");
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
  w.press("left");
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
  w.see("Merge this pull request?");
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
  for (const c of ["pr comment 7 --body looks good", "pr merge 7 --merge", "run rerun 99"])
    assert.ok(said.includes(c), `${c} in\n${said}`);
  w.type("q");
});

test("lists processes and ends one after a yes", () => {
  const child = spawn("sleep", ["6543"]);
  const w = open("procs", "processes");
  w.see("Processes");
  w.type("/sleep 6543");
  w.press("enter");
  w.type("x");
  w.see(`End process ${child.pid}?`);
  w.type("y");
  w.see(`Ended ${child.pid}`);
  w.type("q");
  child.kill();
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
  r.type(".a.b + 40");
  r.press("enter");
  r.see("41");
  r.see("42");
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

test("reviews a pull request's diff and sends several comments together", () => {
  const dir = repo("prreview");
  const handed = path.join(base, "review-handed");
  const bin = stubs("prreview-bin", {
    gh: `case "$1 $2" in
"pr list") echo '[{"number":7,"title":"Add pears","state":"OPEN"}]' ;;
"pr view") echo "body" ;;
"pr diff") printf 'diff --git a/x b/x\\n@@ -1 +1,2 @@\\n+pear\\n+plum\\n' ;;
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

test("the reader and the editor show colors", async () => {
  const d = desk("ed-raw", { "r.py": "x = 1\n# hello\n" });
  for (const [id, mode] of [
    ["raw-read", ""],
    ["raw-edit", "edit"],
  ]) {
    const log = path.join(d.dir, `${id}.log`);
    names.push(id);
    const set = Object.entries(d.own).map(([k, v]) => `${k}=${v}`);
    const r = keep(
      "start",
      id,
      "--size",
      "90x20",
      "--",
      "env",
      ...set,
      // macOS's `script` takes the file first and the command after it.
      ...(process.platform === "darwin"
        ? ["script", "-q", "-F", log, LOOK, ...(mode ? [mode] : []), path.join(d.dir, "r.py")]
        : ["script", "-qfc", `${LOOK} ${mode} ${path.join(d.dir, "r.py")}`, log]),
    );
    assert.equal(r.status, 0, r.stderr);
    assert.equal(keep("wait", id, "--text", "hello", "--timeout", "6").status, 0);
    await settled();
    assert.match(readFileSync(log, "utf8"), /\u001b\[90m[^\n]*# hello/);
  }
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

test("asks a language server for completion, definition, rename and actions", async () => {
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

test("chats with an agent over ACP: blocks, permission, diffs, subagents, files", async () => {
  const d = desk("acp", {});
  actor(d);
  const w = openWith("acp", d.own, "chat", "fake");
  w.see("bterm://chat/fake/s1");
  w.type("change it");
  w.press("enter");
  w.see("write src/a.txt");
  w.see("Hello bold world");
  w.see("thought");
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
  const heard = d.read("heard");
  assert.match(
    heard,
    /"mcpServers":\[\{"name":"docs","command":"docs-server","args":\["--port","1"\],"env":\[\{"name":"K","value":"v"\}\]\}\]/,
  );
  assert.match(heard, /"outcome":\{"outcome":"selected","optionId":"y"\}/);
  w.press("ctrl-q");

  writeFileSync(path.join(d.dir, "version"), "2.0");
  const again = openWith("acp-2", d.own, "chat", "fake", "--load", "s1");
  again.see("an earlier question");
  again.see("an earlier answer");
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

test("shows a screen and passes clicks and keys to it", () => {
  const png = path.join(base, "screen.png");
  const head = Buffer.alloc(32);
  head.set([137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82]);
  head.writeUInt32BE(640, 16);
  head.writeUInt32BE(320, 20);
  writeFileSync(png, head);
  const did = path.join(base, "screen.did");
  const capture = standIn("capture", `cp ${png} "$2"`);
  const input = standIn("input", `echo "$@" >> ${did}`);
  const w = openWith("screen", { LOOK_CAPTURE: capture, LOOK_INPUT: input }, "screen");
  w.see("Ctrl-] leaves");
  w.type("hi");
  w.press("enter");
  // In a 90x20 pane the picture takes 76 cells by 19, so this cell is at 105, 75.
  w.type("\u001b[<0;13;5M");
  w.see("clicked 105, 75");
  const done = readFileSync(did, "utf8");
  assert.match(done, /^\s*type h/m);
  assert.match(done, /key 36/);
  assert.match(done, /click 105 75/);
  w.type("\u001d");
});

test("plays another machine's sound when asked, and stops", async () => {
  const png = path.join(base, "screen.png");
  const capture = standIn("capture2", `cp ${png} "$2"`);
  const asked = path.join(base, "sound.asked");
  const heard = path.join(base, "sound.heard");
  const ssh = standIn("sound-ssh", `echo "$@" > ${asked}; echo pcm; exec sleep 30`);
  const play = standIn("sound-play", `exec cat > ${heard}`);
  const w = openWith(
    "screen",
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
    writeFileSync(path.join(base, "qr.pbm"), pbm);
    const read = execFileSync("zbarimg", ["-q", "--raw", path.join(base, "qr.pbm")], {
      encoding: "utf8",
    });
    assert.equal(read.trimEnd(), text);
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
