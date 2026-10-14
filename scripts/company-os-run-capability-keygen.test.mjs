import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, statSync, symlinkSync, lstatSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import test from "node:test";

const command = new URL("./company-os-run-capability-keygen.mjs", import.meta.url).pathname;
function materials() {
  const pair = generateKeyPairSync("ed25519");
  return {
    private: `base64:${Buffer.from(pair.privateKey.export({ format: "jwk" }).d, "base64url").toString("base64")}\n`,
    public: `base64:${Buffer.from(pair.publicKey.export({ format: "jwk" }).x, "base64url").toString("base64")}\n`,
  };
}
function fixture(t, pair = materials()) {
  const dir = mkdtempSync(join(tmpdir(), "capability-key-pair-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const privatePath = join(dir, "authority.key");
  const publicPath = join(dir, "authority.pub");
  writeFileSync(privatePath, pair.private, { mode: 0o600 });
  writeFileSync(publicPath, pair.public, { mode: 0o600 });
  return { pair, privatePath, publicPath, dir };
}
function run(paths, override = {}, args = []) {
  const environment = { ...process.env };
  delete environment.HSM_RUN_CAPABILITY_SIGNING_KEY;
  delete environment.HSM_RUN_CAPABILITY_VERIFYING_KEY;
  return spawnSync(process.execPath, [command, paths.privatePath, paths.publicPath, ...args], {
    encoding: "utf8", timeout: 10_000,
    env: { ...environment, HOME: paths.dir, ...override },
  });
}

test("persisted authority accepts a coherent pair without replacing either file", (t) => {
  const paths = fixture(t);
  assert.equal(run(paths).status, 0);
  assert.equal(readFileSync(paths.privatePath, "utf8"), paths.pair.private);
  assert.equal(readFileSync(paths.publicPath, "utf8"), paths.pair.public);
});

test("mismatched persisted public key fails before grant dispatch without rotating keys", (t) => {
  const paths = fixture(t, { private: materials().private, public: materials().public });
  const result = run(paths);
  assert.notEqual(result.status, 0, "startup must reject a mismatched key pair");
  assert.match(result.stderr, /does not match/);
  assert.equal(readFileSync(paths.privatePath, "utf8"), paths.pair.private);
  assert.equal(readFileSync(paths.publicPath, "utf8"), paths.pair.public);
  assert.equal(result.stderr.includes(paths.pair.private.trim()), false, "private material must not appear in diagnostics");
});

test("malformed persisted material is rejected with a secret-free diagnostic", (t) => {
  const paths = fixture(t, { private: "base64:not-a-key\n", public: materials().public });
  const result = run(paths);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /invalid.*key material/);
  assert.equal(result.stderr.includes("not-a-key"), false);
});

test("an injected signing override must match the effective public verification key", (t) => {
  const paths = fixture(t);
  const result = run(paths, { HSM_RUN_CAPABILITY_SIGNING_KEY: materials().private.trim() });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /does not match/);
});

test("coherent injected authority can be selected without replacing persisted authority", (t) => {
  const paths = fixture(t);
  const injected = materials();
  const result = run(paths, {
    HSM_RUN_CAPABILITY_SIGNING_KEY: injected.private.trim(),
    HSM_RUN_CAPABILITY_VERIFYING_KEY: injected.public.trim(),
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(readFileSync(paths.privatePath, "utf8"), paths.pair.private);
});

test("read-only authority check cannot create missing key files", (t) => {
  const paths = fixture(t);
  rmSync(paths.privatePath);
  rmSync(paths.publicPath);
  const result = run(paths, {}, ["--check-only"]);
  assert.notEqual(result.status, 0);
  assert.equal(existsSync(paths.privatePath), false);
  assert.equal(existsSync(paths.publicPath), false);
});

test("read-only authority check refuses insecure modes without changing permissions", (t) => {
  const paths = fixture(t);
  chmodSync(paths.privatePath, 0o644);
  const result = run(paths, {}, ["--check-only"]);
  assert.notEqual(result.status, 0);
  assert.equal(statSync(paths.privatePath).mode & 0o777, 0o644);
});

test("an unknown check flag cannot silently generate authority", (t) => {
  const paths = fixture(t);
  rmSync(paths.privatePath);
  rmSync(paths.publicPath);
  const result = run(paths, {}, ["--check-onyl"]);
  assert.notEqual(result.status, 0);
  assert.equal(existsSync(paths.privatePath), false);
  assert.equal(existsSync(paths.publicPath), false);
});


test("dangling authority symlinks are refused without replacing either link", (t) => {
  const paths = fixture(t);
  rmSync(paths.privatePath);
  rmSync(paths.publicPath);
  symlinkSync(join(paths.dir, "missing-private"), paths.privatePath);
  symlinkSync(join(paths.dir, "missing-public"), paths.publicPath);
  const result = run(paths);
  assert.notEqual(result.status, 0);
  assert.equal(lstatSync(paths.privatePath).isSymbolicLink(), true);
  assert.equal(lstatSync(paths.publicPath).isSymbolicLink(), true);
});
