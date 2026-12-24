// Images from a registry that this file plays itself, and builds from them.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  linkSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { gzipSync } from "node:zlib";

const here = dirname(fileURLToPath(import.meta.url)),
  BIN = join(here, "microvm");
const mke2fs = [
  "/opt/homebrew/opt/e2fsprogs/sbin/mke2fs",
  "/usr/local/opt/e2fsprogs/sbin/mke2fs",
].some(existsSync);
const base = mkdtempSync(join(process.env.MICROVM_TEST_DIR ?? "/tmp", "mi-"));
const probe = join(base, "probe");
execFileSync(join(here, "build-native.sh"), [join(here, "native/probe.c"), probe]);
process.on("exit", () => rmSync(base, { recursive: true, force: true }));

const sha = (b) => "sha256:" + createHash("sha256").update(b).digest("hex");

function layer(name, fill) {
  const dir = join(base, name);
  mkdirSync(dir);
  fill(dir);
  const env = { ...process.env, COPYFILE_DISABLE: "1" };
  return execFileSync(
    "tar",
    ["--format", "pax", "--uid", "0", "--gid", "0", "-cf", "-", "-C", dir, "."],
    { env, maxBuffer: 1e8 },
  );
}

async function registry(t, change = {}) {
  const long = "a-very-long-name-".repeat(9);
  const one = layer("one" + Math.random(), (d) => {
    copyFileSync(probe, join(d, "probe"));
    mkdirSync(join(d, "etc"));
    writeFileSync(join(d, "etc/passwd"), "root:x:0:0::/root:/x\nweb:x:1234:1235::/home/web:/x\n");
    mkdirSync(join(d, "old"));
    writeFileSync(join(d, "old/gone"), "x");
    writeFileSync(join(d, "old/stays"), "stays\n");
    mkdirSync(join(d, "hidden"));
    writeFileSync(join(d, "hidden/below"), "x");
    mkdirSync(join(d, long));
    writeFileSync(join(d, long, long), "long\n");
    linkSync(join(d, "old/stays"), join(d, "hard"));
    symlinkSync("old/stays", join(d, "soft"));
  });
  const two = layer("two" + Math.random(), (d) => {
    mkdirSync(join(d, "old"));
    writeFileSync(join(d, "old/.wh.gone"), "");
    mkdirSync(join(d, "hidden"));
    writeFileSync(join(d, "hidden/.wh..wh..opq"), "");
    writeFileSync(join(d, "hidden/new"), "new\n");
  });
  const blobs = new Map();
  const add = (b) => (blobs.set(sha(b), b), { digest: sha(b), size: b.length });
  const config = add(
    Buffer.from(
      JSON.stringify({
        config: {
          Env: ["FROM_IMAGE=yes"],
          User: "web",
          Entrypoint: ["/probe"],
          Cmd: ["env", "FROM_IMAGE"],
          WorkingDir: "/old",
        },
      }),
    ),
  );
  const manifest = Buffer.from(JSON.stringify({ config, layers: [add(gzipSync(one)), add(two)] }));
  const index = Buffer.from(
    JSON.stringify({
      manifests: [
        { digest: "sha256:" + "0".repeat(64), platform: { os: "linux", architecture: "amd64" } },
        { digest: sha(manifest), platform: { os: "linux", architecture: change.arch ?? "arm64" } },
      ],
    }),
  );
  if (change.wrong) blobs.set([...blobs.keys()][1], Buffer.from("something else"));
  let asked = 0;
  const server = createServer((q, a) => {
    asked++;
    const { pathname, searchParams } = new URL(q.url, "http://x");
    if (pathname === "/token") {
      assert.match(searchParams.get("scope"), /^repository:team\/\w+:pull$/);
      return a.end(JSON.stringify({ token: "let-me-in" }));
    }
    if (q.headers.authorization !== "Bearer let-me-in") {
      a.setHeader(
        "WWW-Authenticate",
        `Bearer realm="http://localhost:${server.address().port}/token",service="me"`,
      );
      return a.writeHead(401).end();
    }
    if (pathname === "/v2/team/tool/manifests/1") return a.end(index);
    if (pathname === `/v2/team/tool/manifests/${sha(manifest)}`) return a.end(manifest);
    const blob = blobs.get(pathname.replace("/v2/team/tool/blobs/", ""));
    return blob ? a.end(blob) : a.writeHead(404).end();
  });
  await new Promise((done) => server.listen(0, "localhost", done));
  const top = mkdtempSync(join(base, "b-"));
  const env = { ...process.env, MICROVM_HOME: join(top, "h") };
  mkdirSync(join(top, "w"));
  const vm = (...args) =>
    new Promise((done) => {
      const c = spawn(BIN, args, { env });
      let out = "",
        err = "";
      c.stdout.on("data", (d) => (out += d));
      c.stderr.on("data", (d) => (err += d));
      c.on("close", (code) => done({ code, out, err }));
    });
  t.after(() => {
    server.close();
    server.closeAllConnections();
  });
  return {
    top,
    long,
    vm,
    name: `localhost:${server.address().port}/team/tool:1`,
    asked: () => asked,
    left: () =>
      readdirSync(join(top, "h"))
        .filter((n) => n.startsWith("work-"))
        .concat(readdirSync(join(top, "h/machines"))),
    async ok(...args) {
      const r = await vm(...args);
      assert.equal(r.code, 0, `${args.join(" ")}: ${r.err}`);
      return r.out;
    },
  };
}

const names = (list) => list.split("\n").filter((n) => n && n !== "." && n !== "..");
const skip = !mke2fs && "needs mke2fs (brew install e2fsprogs)";

test("an image is pulled once, layer over layer, and runs as it says", { skip }, async (t) => {
  const r = await registry(t);
  const run = (...w) => r.ok("run", "--dir", join(r.top, "w"), "--image", r.name, ...w);
  assert.equal(await run(), "yes\n/old\n");
  const before = r.asked();
  assert.equal(await run("--", "/probe", "read", "/old/stays"), "stays\n");
  assert.equal(r.asked(), before);
  assert.equal(await run("--", "/probe", "read", "/hard"), "stays\n");
  assert.equal(await run("--", "/probe", "read", "/soft"), "stays\n");
  assert.equal(await run("--", "/probe", "read", `/${r.long}/${r.long}`), "long\n");
  assert.deepEqual(names(await run("--", "/probe", "list", "/old")), ["stays"]);
  assert.deepEqual(names(await run("--", "/probe", "list", "/hidden")), ["new"]);
  assert.equal(await run("--", "/probe", "env", "HOME"), "/home/web\n/old\n");
  assert.equal(await run("--user", "root", "--", "/probe", "number"), "0\n");
  const none = await r.vm(
    "run",
    "--dir",
    join(r.top, "w"),
    "--image",
    r.name,
    "--user",
    "nobody",
    "--",
    "/probe",
  );
  assert.match(none.err, /cannot find the user nobody/);
  assert.deepEqual(r.left(), []);
  assert.equal(JSON.parse(await r.ok("images", "--json"))[0].of, r.name);
});

test("what is not what its hash says, or not for this machine, is refused", { skip }, async (t) => {
  const wrong = await registry(t, { wrong: true });
  const one = await wrong.vm("pull", wrong.name);
  assert.equal(one.code, 125);
  assert.match(one.err, /is something else/);
  assert.deepEqual(wrong.left(), []);
  assert.equal(await wrong.ok("images"), "");
  const other = await registry(t, { arch: "s390x" });
  assert.match((await other.vm("pull", other.name)).err, /no version for 64-bit ARM/);
  assert.match(
    (await other.vm("pull", other.name.replace("tool", "none"))).err,
    /has no team\/none/,
  );
});

test("a recipe is built, and only what changed is done again", { skip }, async (t) => {
  const r = await registry(t);
  const ctx = join(r.top, "ctx");
  mkdirSync(join(ctx, "files/skip"), { recursive: true });
  writeFileSync(join(ctx, "files/a"), "a\n");
  writeFileSync(join(ctx, "files/skip/b"), "b\n");
  writeFileSync(join(ctx, ".dockerignore"), "**/skip\n");
  symlinkSync("/etc", join(ctx, "out"));
  const recipe = (tail = "") =>
    writeFileSync(
      join(ctx, "Dockerfile"),
      `ARG BASE\nFROM $BASE AS maker\nUSER root\nWORKDIR /made\nRUN ["/probe", "write", "/made/it"]\n` +
        `FROM $BASE\nENV SAID="hello there"\nCOPY files /files\nCOPY --from=maker --chown=web /made/it files/a /got/\n`.replace(
          " files/a",
          "",
        ) +
        `USER web\nWORKDIR /files\nENTRYPOINT ["/probe"]\nCMD ["env", "SAID"]\n${tail}`,
    );
  recipe();
  const build = (...more) => r.vm("build", ctx, "--as", "mine", "--arg", `BASE=${r.name}`, ...more);
  const run = (...w) => r.ok("run", "--dir", join(r.top, "w"), "--image", "mine", ...w);
  const first = await build();
  assert.equal(first.code, 0, first.err);
  assert.equal(await run(), "hello there\n/files\n");
  assert.deepEqual(names(await run("--", "/probe", "list", "/files")), ["a"]);
  assert.equal(await run("--", "/probe", "read", "/got/it"), "from the guest\n");
  const kept = async (...more) => ((await build(...more)).err.match(/\(kept\)/g) ?? []).length;
  assert.equal(await kept(), 5);
  assert.equal(await kept("--fresh"), 0);
  writeFileSync(join(ctx, "files/skip/b"), "changed\n");
  assert.equal(await kept(), 5);
  writeFileSync(join(ctx, "files/a"), "changed\n");
  assert.equal(await kept(), 2);
  assert.equal(await run("--", "/probe", "read", "/files/a"), "changed\n");
  recipe('RUN ["/probe", "read", "/none"]\n');
  const bad = await build();
  assert.match(bad.err, /line 14 failed with 1/);
  for (const [line, why] of [
    ["COPY out /x", /leads out of/],
    ["COPY ../w /x", /there is no/],
    ["RUN --mount=type=secret,id=x true", /is not known here/],
    ["NONE x", /NONE is not known here/],
  ]) {
    recipe(line + "\n");
    assert.match((await build()).err, why);
  }
  assert.deepEqual(r.left(), []);
  assert.equal(await run(), "hello there\n/files\n");
});

test("a build can start its service, and is saved once that is ready", { skip }, async (t) => {
  const r = await registry(t);
  const ctx = join(r.top, "ctx");
  mkdirSync(ctx);
  // The probe is no shell, but takes the place of one: `/bin/sh -c WORD`.
  writeFileSync(
    join(ctx, "Dockerfile"),
    `FROM ${r.name}\nUSER root\nCOPY --from=${r.name} /probe /bin/sh\nWORKDIR /\n`,
  );
  const build = (start) => r.vm("build", ctx, "--as", "up", "--start", start, "--ready", "ready");
  const bad = await build("both");
  assert.equal(bad.code, 125);
  assert.match(bad.err, /both ended with 3 before it was ready/);
  assert.match(bad.out, /out\nerr/);
  const good = await build("become-ready");
  assert.equal(good.code, 0, good.err);
  await r.ok("start", "one", "--from", "up", "--dir", join(r.top, "w"));
  assert.match(await r.ok("ps", "one"), /1 {2}runs/);
  assert.equal(await r.ok("exec", "one", "--", "/probe", "read", "/tmp/ready"), "from the guest\n");
  await r.ok("stop", "one");
  assert.deepEqual(r.left(), []);
});
