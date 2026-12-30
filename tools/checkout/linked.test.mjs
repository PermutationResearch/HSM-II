// What `send` leaves on the other machine: a checkout that reads from here over
// a link made from here. `ssh` is a stand-in (see lab.mjs).

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, mountTable, remoteLab, runningFor, slam } from "./lab.mjs";

const until = async (what, check) => {
  for (let n = 0; n < 100; n++) {
    if (check()) return;
    await new Promise((r) => setTimeout(r, 100));
  }
  assert.fail(`never ${what}`);
};

const exists = (path) => {
  try {
    lstatSync(path);
    return true;
  } catch {
    return false;
  }
};

test("send leaves a checkout that reads from here, only what was sent, while it lasts", async (t) => {
  const l = remoteLab(t, {
    a: "1\n",
    "d/x": "unread\n",
    old: "was here before\n",
    "d/y": "kept\n",
    k: "private\n",
  });
  const id = (rev) => l.git("rev-parse", rev);
  const before = [id("HEAD:old"), id("HEAD")];
  l.put("old", "new\n");
  l.git("commit", "-qam", "change");
  l.ok("new", "--name", "c", "--rule", "hidden k");
  const sent = l.run("send", "c", "far");
  assert.equal(sent.status, 0, sent.stderr);
  assert.doesNotMatch(sent.stderr, /copied/, sent.stderr);
  const far = (path) => l.far("far", join("agent-checkouts/c", path));
  // Mounted there, so nothing was copied.
  assert.match(mountTable(), new RegExp(` on ${l.far("far", "agent-checkouts/c")} `));
  assert.deepEqual(readdirSync(far("")).sort(), ["a", "d", "old"]);

  const store = l.far("far", ".local/state/checkouts/c/git");
  const has = (blob) =>
    execFileSync(
      "git",
      [`--git-dir=${store}`, "cat-file", "--batch-all-objects", "--batch-check"],
      {
        encoding: "utf8",
      },
    ).includes(blob);
  const unread = id("HEAD:d/x");
  assert.equal(readFileSync(far("a"), "utf8"), "1\n");
  assert.ok(!has(unread), "a file nobody read was sent");
  assert.equal(readFileSync(far("d/x"), "utf8"), "unread\n");
  assert.ok(has(unread));

  // Whoever holds the socket there still gets only this checkout's files.
  const dir = l.far("far", ".checkout-link");
  const socket = join(dir, readdirSync(dir)[0]);
  const answer = await new Promise((done, failed) => {
    let heard = "";
    const s = connect(socket, () => s.write("other\n"));
    s.on("data", (d) => (heard += d));
    s.on("end", () => done(heard));
    s.on("error", failed);
  });
  assert.match(answer, /this link gives only c/);
  const ask = (object) => {
    const bare = join(l.root, `ask-${object}.git`);
    execFileSync("git", ["init", "-q", "--bare", bare]);
    return spawnSync(
      "git",
      [
        `--git-dir=${bare}`,
        "-c",
        "protocol.ext.allow=always",
        "fetch",
        "--filter=blob:none",
      ].concat(`ext::${BIN} link-pipe ${socket} c`, object),
      { encoding: "utf8", env: l.env },
    );
  };
  assert.equal(ask(unread).status, 0, ask(unread).stderr);
  const hidden = id("HEAD:k");
  for (const object of [...before, hidden]) {
    const got = ask(object);
    assert.notEqual(got.status, 0, `was given ${object}`);
    assert.match(got.stderr, /does not give that/);
  }

  // `push` has it fetch the rest, so that it needs this machine no longer.
  assert.ok(!has(id("HEAD:d/y")), "a file nobody read was sent");
  l.ok("push", "c");
  assert.ok(has(id("HEAD:d/y")), "push did not send the unread file");

  l.ok("rm", "--force", "c");
  await until("closed the link", () => !exists(socket));
  assert.equal(readFileSync(far("d/y"), "utf8"), "kept\n");
});

test("--remote-bin says which checkout to run on the other machine", (t) => {
  const l = remoteLab(t, { a: "1\n" });
  const program = l.far("far", "kept/elsewhere");
  mkdirSync(join(program, ".."), { recursive: true });
  writeFileSync(program, `#!/bin/sh\necho "$*" >>"$HOME/ran"\nexec '${BIN}' "$@"\n`, {
    mode: 0o755,
  });
  l.ok("new", "--name", "c");
  l.ok("send", "c", "far", "--remote-bin", program);
  l.ok("push", "c");
  const ran = readFileSync(l.far("far", "ran"), "utf8");
  for (const verb of [/^receive c /m, /^fill /m, /^--json diff /m]) assert.match(ran, verb);
  l.ok("rm", "--force", "c");
});

test("what the upstream has is fetched from there, and only the rest over the link", async (t) => {
  const l = remoteLab(t, { "d/pushed": "at the upstream too\n", a: "1\n" });
  const upstream = join(l.root, "upstream.git");
  execFileSync("git", ["init", "-q", "--bare", "--initial-branch=main", upstream]);
  l.git("remote", "add", "origin", upstream);
  l.git("push", "-qu", "origin", "HEAD:main");
  l.put("d/only-here", "not pushed\n");
  l.git("add", "-A");
  l.git("commit", "-qm", "local");
  l.ok("new", "--name", "c");
  l.ok("send", "c", "far");
  const store = l.far("far", ".local/state/checkouts/c/git");
  const has = (path) =>
    execFileSync(
      "git",
      [`--git-dir=${store}`, "cat-file", "--batch-all-objects", "--batch-check"],
      { encoding: "utf8" },
    ).includes(l.git("rev-parse", `HEAD:${path}`));
  // Nothing has been read there.
  await until("fetched what the upstream has", () => has("d/pushed"));
  assert.ok(!has("d/only-here"), "what only this machine has was sent unasked");
  const read = (path) => readFileSync(l.far("far", join("agent-checkouts/c", path)), "utf8");
  assert.equal(read("d/only-here"), "not pushed\n");
  l.ok("rm", "--force", "c");
});

test("the link that send keeps ends when its state folder goes", async (t) => {
  const l = remoteLab(t, { a: "1\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  l.ok("send", "c", "far");
  const state = l.env.CHECKOUTS_STATE;
  const running = () => runningFor(state);
  const linked = () => running().some((line) => line.includes(" link-serve "));
  for (let i = 0; i < 100 && !linked(); i++) await new Promise((done) => setTimeout(done, 100));
  assert.ok(linked(), "no link was kept");
  // Its door, which the other machine's Git is carried to, takes clients that leave.
  const door = join(state, "c", "far.sock");
  for (let i = 0; i < 100 && !existsSync(door); i++)
    await new Promise((done) => setTimeout(done, 100));
  await slam({ path: door });
  await new Promise((done) => setTimeout(done, 1000));
  assert.ok(linked(), "the link ended");
  rmSync(state, { recursive: true, force: true });
  for (let i = 0; i < 300 && running().length; i++)
    await new Promise((done) => setTimeout(done, 100));
  assert.deepEqual(running(), []);
});

test("a search of a checkout that reads from here fetches only the files that match", (t) => {
  const l = remoteLab(t, { a: "1\n", "d/x": "needle here\n", "d/y": "hay\n", "d/z": "straw\n" });
  l.ok("new", "--name", "c");
  const sent = l.run("send", "c", "far");
  assert.equal(sent.status, 0, sent.stderr);
  const store = l.far("far", ".local/state/checkouts/c/git");
  const has = (path) =>
    execFileSync(
      "git",
      [`--git-dir=${store}`, "cat-file", "--batch-all-objects", "--batch-check"],
      { encoding: "utf8" },
    ).includes(l.git("rev-parse", `HEAD:${path}`));
  const there = { ...l.env, HOME: l.far("far", "") };
  delete there.CHECKOUTS_DIR;
  delete there.CHECKOUTS_STATE;
  const grep = (...args) => spawnSync(BIN, ["grep", ...args], { env: there, encoding: "utf8" });
  const found = grep("needle", "c");
  assert.equal(found.stdout, "d/x:1:needle here\n", found.stderr);
  assert.ok(has("d/x"));
  assert.ok(!has("d/y") && !has("d/z"), "a file with nothing in it was fetched");
  // What was changed there is searched there.
  writeFileSync(join(l.far("far", "agent-checkouts/c"), "d/y"), "a needle too\n");
  assert.equal(grep("-i", "NEEDLE", "c").stdout, "d/x:1:needle here\nd/y:1:a needle too\n");
  assert.ok(!has("d/z"));
});
