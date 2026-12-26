// Pipes, sockets and hard links made through a mount.

import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { linkSync, lstatSync, mkdirSync, readFileSync, unlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";
import { test } from "node:test";

import { lab } from "./lab.mjs";

const linux = process.platform === "linux";
const sudo = (...args) => {
  const r = spawnSync("sudo", args, { encoding: "utf8", timeout: 30000 });
  assert.equal(r.status, 0, `${args.join(" ")}: ${r.stderr}`);
};

// How each protocol gets the checkout `c` to a folder of its own.
const freePort = () =>
  new Promise((done) => {
    const s = createServer().listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => done(port));
    });
  });

const WAYS = {
  NFSv3: (l, at) => l.ok("mount", "c", at),
  "NFSv4.0": (l, at) => {
    // `ticket` speaks only of a server that other machines can reach.
    l.ok("serve", "restart", "--listen", `127.0.0.1:${l.port}`, "--allow", "127.0.0.1");
    const line = l
      .ok("ticket", "c")
      .match(/NFSv4:\s+mount (.*) FOLDER/)[1]
      .split(" ");
    mkdirSync(at);
    sudo("/bin/mount", ...line, at);
    l.cleanup.push(() => spawnSync("sudo", ["/bin/umount", "-f", "-l", at]));
  },
  FUSE: (l, at) => l.ok("mount", "--proto", "fuse", "c", at),
};

for (const [way, mount] of Object.entries(WAYS)) {
  const skip = !linux && way !== "NFSv3";
  test(`hard links, pipes and sockets can be made by ${way}`, { skip }, async (t) => {
    const l = lab(t, { a: "one\n", keep: "as it was\n" });
    l.at = join(l.root, "m");
    l.read = (p) => readFileSync(join(l.at, p), "utf8");
    l.ok("new", ".", "--name", "c", "--copy");
    l.port = await freePort();
    l.ok("serve", "start");
    mount(l, l.at);
    const at = (p) => join(l.at, p);

    // A hard link is one file under two names.
    linkSync(at("a"), at("b"));
    assert.equal(lstatSync(at("a")).ino, lstatSync(at("b")).ino);
    assert.equal(lstatSync(at("b")).nlink, 2);
    writeFileSync(at("a"), "two\n");
    assert.equal(l.read("b"), "two\n");
    assert.throws(() => linkSync(at("a"), at("keep")), /EEXIST/);
    unlinkSync(at("a"));
    assert.equal(l.read("b"), "two\n");
    assert.equal(lstatSync(at("b")).nlink, 1);

    // What goes through a pipe stays on this side of the mount.
    execFileSync("mkfifo", [at("pipe")]);
    assert.ok(lstatSync(at("pipe")).isFIFO());
    // The Mac's own NFS client makes a pipe but will not open one: "Permission
    // denied", whatever the server answers to ACCESS.
    if (linux) {
      const reader = spawn("cat", [at("pipe")]);
      let got = "";
      reader.stdout.on("data", (d) => (got += d));
      execFileSync("sh", ["-c", 'echo through > "$1"', "sh", at("pipe")], { timeout: 10000 });
      await new Promise((done) => reader.on("close", done));
      assert.equal(got, "through\n");
    }

    const socket = createServer();
    await new Promise((done, failed) => socket.once("error", failed).listen(at("s"), done));
    l.cleanup.push(() => socket.close());
    assert.ok(lstatSync(at("s")).isSocket());

    // Neither is part of the work, and nothing that reads the files waits on one.
    assert.equal(l.ok("diff", "c"), "D\ta\nA\tb");
    assert.match(l.ok("grep", "two", "c"), /b:1:two/);
    l.ok("apply", "c");
    assert.equal(l.has("b"), "two\n");
  });
}
