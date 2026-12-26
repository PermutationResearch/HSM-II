// Credential files: which names count, and that none leaves this machine.
//   blood build -o checkout && node --test secrets.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { lab, remoteLab } from "./lab.mjs";

// The names of `secret` in ovnfs's configuration.md.
const SECRET = [
  ".env",
  ".env.local",
  "sub/.env.production",
  ".netrc",
  ".npmrc",
  ".pypirc",
  ".git-credentials",
  "credentials",
  "credentials.json",
  "credentials.toml",
  "id_rsa",
  "id_dsa",
  "id_ecdsa",
  "id_ed25519",
  "tls/server.pem",
  "tls/server.key",
  "a.p12",
  "a.pfx",
  ".ssh/config",
  ".gnupg/pubring.kbx",
  ".aws/config",
  ".kube/config",
  ".docker/config.json",
];
const PLAIN = [
  ".env.example",
  ".env.sample",
  ".env.template",
  ".env.dist",
  "src/credentials/use.py",
  "keys.md",
];
const TRACKED = [".env.ci", ".docker/Dockerfile"];

/** A folder with every name untracked, and two secrets that Git tracks. */
function folder(t, make = lab) {
  const l = make(t, Object.fromEntries(TRACKED.map((p) => [p, `tracked word\n`])));
  for (const path of [...SECRET, ...PLAIN]) l.put(path, "word\n");
  return l;
}
const there = (base, paths) => paths.filter((p) => existsSync(join(base, p)));

test("new: no untracked secret is in a checkout, and a tracked one is local", (t) => {
  const l = folder(t);
  l.ok("new", ".", "--name", "c", "--copy");
  assert.deepEqual(there(l.work, SECRET), []);
  assert.deepEqual(there(l.work, PLAIN), PLAIN);
  assert.deepEqual(there(l.work, TRACKED), TRACKED);
  l.edit(".env.ci", "changed in the checkout\n");
  l.edit("keys.md", "changed too\n");
  const diff = l.ok("diff", "c", "--patch");
  assert.match(diff, /changed too/);
  assert.doesNotMatch(diff, /changed in the checkout/);
  l.ok("apply", "c");
  assert.equal(l.has("keys.md"), "changed too\n");
  assert.equal(l.has(".env.ci"), "tracked word\n");
  assert.match(l.ok("explain", ".", ".env.ci"), /local.*Git tracks/s);
  assert.match(l.ok("explain", ".", ".npmrc"), /never copied/);
});

test("new: a mounted checkout has no untracked secret either", (t) => {
  const l = folder(t);
  const made = l.run("new", ".", "--name", "c", "--lazy");
  if (made.status !== 0) return t.skip("nothing can be mounted here");
  assert.deepEqual(there(l.work, SECRET), []);
  assert.deepEqual(there(l.work, PLAIN), PLAIN);
  assert.deepEqual(there(l.work, TRACKED), TRACKED);
});

test("grep prints no secret of a folder", (t) => {
  const l = folder(t);
  for (const extra of [[], ["--multiline"]]) {
    const rows = l.ok("grep", "word", ".", "--hidden", ...extra).split("\n");
    assert.deepEqual([...new Set(rows.map((r) => r.split(":")[0]))].sort(), [...PLAIN].sort());
  }
});

test("plan, send and push leave every secret here", (t) => {
  const l = folder(t, remoteLab);
  const plan = JSON.parse(l.ok("--json", "plan", ".", "--on", "peer"));
  const sent = [...plan.origin.paths, ...plan.here.paths];
  assert.deepEqual(
    sent.filter((p) => SECRET.includes(p) || TRACKED.includes(p)),
    [],
  );
  l.ok("new", ".", "--name", "c", "--copy");
  l.ok("send", "c", "far:there", "--copy");
  const far = (p) => l.far("far", join("there", p));
  assert.deepEqual(
    [...SECRET, ...TRACKED].filter((p) => existsSync(far(p))),
    [],
  );
  assert.ok(existsSync(far(".env.dist")));
  l.edit(".env.ci", "new word\n");
  l.edit(".npmrc", "made in the checkout\n");
  l.edit("keys.md", "pushed\n");
  l.ok("push", "c");
  assert.equal(readFileSync(far("keys.md"), "utf8"), "pushed\n");
  assert.deepEqual(
    [".env.ci", ".npmrc"].filter((p) => existsSync(far(p))),
    [],
  );
});

test("a mount by the ticket for another machine shows no secret", (t) => {
  const l = folder(t);
  const made = l.run("new", ".", "--name", "c", "--lazy");
  if (made.status !== 0) return t.skip("nothing can be mounted here");
  l.ok("serve", "restart", "--listen", "127.0.0.1:0", "--allow", "127.0.0.1");
  const [, port] = JSON.parse(l.ok("--json", "serve", "status")).listen.split(":");
  const [, ticket] = l.ok("ticket", "c").match(/:\/c\/(\S+) FOLDER/);
  const at = join(l.root, "far");
  mkdirSync(at);
  const options = `vers=3,tcp,port=${port},mountport=${port},soft`;
  const from = `127.0.0.1:/c/${ticket}`;
  if (process.platform === "linux") {
    const sudo = process.getuid() === 0 ? [] : ["sudo", "-n"];
    const flags = `${options},addr=127.0.0.1,mountproto=tcp,nolock,actimeo=0`;
    const [cmd, ...args] = [...sudo, "/bin/mount", "-t", "nfs", "-o", flags, from, at];
    execFileSync(cmd, args, { timeout: 30_000 });
    l.cleanup.push(() => {
      const [cmd, ...args] = [...sudo, "/bin/umount", "-f", "-l", at];
      execFileSync(cmd, args, { timeout: 30_000 });
    });
  } else {
    const flags = `${options},noresvport,locallocks,retrycnt=0`;
    execFileSync("/sbin/mount_nfs", ["-o", flags, from, at], { timeout: 30_000 });
    l.cleanup.push(() => spawnSync("umount", ["-f", at]));
  }
  assert.ok(existsSync(join(l.work, ".env.ci")), "this machine's mount has it");
  assert.deepEqual(there(at, TRACKED), []);
  assert.deepEqual(there(at, PLAIN), PLAIN);
  assert.throws(() => writeFileSync(join(at, ".netrc"), "x"));
});
