// `checkout update`, against a release folder made here. Build first:
//   blood build -o checkout && node --test update.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { createHash } from "node:crypto";
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { BIN, lab } from "./lab.mjs";

/** A copy of the program to update, and what a release for it holds. */
function releaseIn(l) {
  const release = join(l.root, "release");
  const bin = join(l.root, "bin");
  mkdirSync(release);
  mkdirSync(bin);
  const mine = join(bin, "checkout");
  copyFileSync(BIN, mine);
  chmodSync(mine, 0o755);
  const uname = (flag) => execFileSync("uname", [flag], { encoding: "utf8" }).trim();
  const name = `checkout-${uname("-s").toLowerCase()}-${uname("-m")}`;
  const publish = (version, sum) => {
    const program = `#!/bin/sh\necho "checkout ${version}, a stand-in"\n`;
    writeFileSync(join(release, name), program);
    writeFileSync(
      join(release, `${name}.sha256`),
      `${sum ?? createHash("sha256").update(program).digest("hex")}  ${name}\n`,
    );
  };
  const sign = (key) => {
    rmSync(join(release, `${name}.sig`), { force: true });
    execFileSync(
      "ssh-keygen",
      ["-q", "-Y", "sign", "-f", key, "-n", "checkout", join(release, name)],
      {
        stdio: "ignore",
      },
    );
  };
  const run = (args, env = {}) =>
    spawnSync(mine, args, {
      cwd: l.src,
      encoding: "utf8",
      env: { ...l.env, CHECKOUTS_RELEASE: release, ...env },
    });
  const untouched = () => assert.ok(readFileSync(mine).equals(readFileSync(BIN)), "it was changed");
  const [theirs, other] = ["theirs", "other"].map((n) => {
    const file = join(l.root, n);
    execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", file]);
    return file;
  });
  const key = readFileSync(`${theirs}.pub`, "utf8").split(" ").slice(0, 2).join(" ");
  return { release, bin, mine, publish, sign, run, untouched, theirs, other, key };
}

test("update takes a newer build that matches its sum and signature, and no other", (t) => {
  const l = lab(t, { a: "a\n" });
  const { release, bin, mine, publish, sign, run, untouched, theirs, other, key } = releaseIn(l);

  assert.equal(run(["update"], { CHECKOUTS_RELEASE: "" }).status !== 0, true);
  publish("9.0.0", "0".repeat(64));
  let r = run(["update"]);
  assert.equal(r.status, 1, r.stderr);
  assert.match(r.stderr, /does not match its sha256/);
  untouched();
  publish("0.0.9");
  assert.match(run(["update"]).stdout, /is the newest/);
  untouched();
  publish("9.0.0");
  assert.match(run(["update", "--check"]).stdout, /9\.0\.0 can be had/);
  untouched();
  assert.match(run(["update"], { CHECKOUTS_RELEASE: "http://127.0.0.1:1/x" }).stderr, /not https/);

  const signed = { CHECKOUTS_RELEASE_KEY: key };
  assert.notEqual(run(["update"], signed).status, 0, "an unsigned build was taken");
  sign(other);
  r = run(["update"], signed);
  assert.match(r.stderr, /not signed with the release key/);
  untouched();
  sign(theirs);
  r = run(["update"], signed);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /updated from 0\.1\.0 to 9\.0\.0/);
  assert.match(execFileSync(mine, ["version"], { encoding: "utf8" }), /9\.0\.0/);
  assert.deepEqual(readdirSync(bin), ["checkout"], "something was left beside it");
});

test("update from a server over http takes only what is signed and matches", async (t) => {
  const l = lab(t, { a: "a\n" });
  const r = releaseIn(l);
  const server = spawn(
    "python3",
    ["-I", "-u", "-m", "http.server", "0", "--bind", "127.0.0.1", "--directory", r.release],
    { stdio: ["ignore", "pipe", "ignore"] },
  );
  t.after(() => server.kill());
  const port = (await once(server.stdout, "data"))[0].toString().match(/port (\d+)/)[1];
  const env = { CHECKOUTS_RELEASE: `http://127.0.0.1:${port}`, NO_PROXY: "127.0.0.1" };
  const signed = { ...env, CHECKOUTS_RELEASE_KEY: r.key };

  assert.match(r.run(["update"], env).stderr, /not https/);
  r.publish("9.0.0", "0".repeat(64));
  r.sign(r.theirs);
  assert.match(r.run(["update"], signed).stderr, /does not match its sha256/);
  r.publish("9.0.0");
  r.sign(r.other);
  assert.match(r.run(["update"], signed).stderr, /not signed with the release key/);
  r.untouched();
  r.sign(r.theirs);
  const done = r.run(["update"], signed);
  assert.equal(done.status, 0, done.stderr);
  assert.match(done.stdout, /updated from 0\.1\.0 to 9\.0\.0/);
});
