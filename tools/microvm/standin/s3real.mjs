// Bucket mounts against a real S3 server, versitygw over a folder of this test
// machine: `MICROVM_S3_MOUNTS_ALLOW_PRIVATE=1 standin/try.sh s3real.mjs`. It downloads versitygw's own release
// (about 20 MB, checked against the release's checksums) to the test machine.
import assert from "node:assert/strict";
import { execSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { Sandbox } from "e2b";
import { api, done, pause, step } from "./steps.mjs";

const release = "https://github.com/versity/versitygw/releases/download/v1.12.0";
const tarball = "versitygw_v1.12.0_Linux_x86_64.tar.gz";
const root = "/tmp/vgw/data";
const at = "http://127.0.0.1:7070";
const keys = { accessKeyId: "made-up-id", secretAccessKey: "made-up-secret" };
let server;

await step(
  "versitygw runs",
  async () => {
    mkdirSync(`${root}/bucket`, { recursive: true });
    mkdirSync("/tmp/vgw/meta", { recursive: true });
    const fetched = `cd /tmp/vgw && curl -sfLO ${release}/${tarball} && curl -sfLO ${release}/checksums.txt && sha256sum --ignore-missing -c checksums.txt && tar xzf ${tarball}`;
    if (!existsSync("/tmp/vgw/versitygw")) {
      execSync(`${fetched} && mv versitygw_*/versitygw .`);
    }
    const log = openSync("/tmp/vgw/log", "w");
    server = spawn(
      "/tmp/vgw/versitygw",
      [
        "--access",
        keys.accessKeyId,
        "--secret",
        keys.secretAccessKey,
        "--region",
        "us-east-1",
        "posix",
        // The test machine's /tmp keeps no extended attributes.
        "--sidecar",
        "/tmp/vgw/meta",
        root,
      ],
      { stdio: ["ignore", log, log] },
    );
    for (let i = 0; i < 50; i++) {
      if (
        await fetch(at).then(
          () => true,
          () => false,
        )
      )
        return;
      await pause(100);
    }
    assert.fail(`versitygw does not answer: ${readFileSync("/tmp/vgw/log", "utf8").slice(-600)}`);
  },
  120_000,
);

await step(
  "a mount writes in parts, renames by a copy in the store and reads back",
  async () => {
    const made = await api("POST", "/sandboxes", undefined, {
      templateID: "base",
      timeout: 120,
      vmonS3Mounts: [
        {
          path: "/mnt/real",
          uri: "s3://bucket/real",
          endpoint: at,
          region: "us-east-1",
          mode: "writeback",
          credentials: keys,
        },
      ],
    });
    assert.equal(made.status, 201, made.text);
    const box = await Sandbox.connect(made.json.sandboxID);
    // What fails is told with the machine's log, where the mount writes.
    const sh = async (words) => {
      try {
        return (await box.commands.run(words, { timeoutMs: 60_000 })).stdout;
      } catch (e) {
        const logs = await api("GET", `/sandboxes/${box.sandboxId}/logs`);
        const warned = JSON.parse(logs.text).logEntries.filter((x) => x.level !== "info");
        throw new Error(`${words}: ${e.stderr} ${JSON.stringify(warned).slice(-400)}`);
      }
    };
    // 20 MiB, which goes in three parts of 8 MiB.
    await sh(
      "dd if=/dev/urandom of=/tmp/big bs=1M count=20 2>/dev/null && cp /tmp/big '/mnt/real/a big'",
    );
    const sum = async (path) => (await sh(`sha256sum '${path}'`)).split(" ")[0];
    const want = await sum("/tmp/big");
    const stored = (name) =>
      createHash("sha256")
        .update(readFileSync(`${root}/bucket/real/${name}`))
        .digest("hex");
    assert.equal(stored("a big"), want);
    // The server copies it within the bucket: in parts too, as the test server
    // was told that 5 MiB is the most for one request.
    await sh("mv '/mnt/real/a big' /mnt/real/moved");
    assert.equal(stored("moved"), want);
    assert.ok(!existsSync(`${root}/bucket/real/a big`));
    assert.equal(await sum("/mnt/real/moved"), want);
    // Changed by another writer after it was read: the new one is read.
    await sh("printf one >/mnt/real/note");
    assert.equal(await sh("cat /mnt/real/note"), "one");
    execSync(`printf two-and-more >${root}/bucket/real/note`);
    await pause(3000);
    assert.equal(await sh("cat /mnt/real/note"), "two-and-more");
    assert.ok(statSync(`${root}/bucket/real/moved`).size === 20 * 1048576);
    // No upload is left unfinished.
    const left = readdirSync(`${root}/bucket`).filter((n) => n !== "real" && n !== ".sgwtmp");
    assert.deepEqual(left, []);
    await box.kill();
  },
  120_000,
);

await step(
  "a mode, an owner and a time are kept with the object, as s3fs keeps them",
  async () => {
    const mount = async () => {
      const made = await api("POST", "/sandboxes", undefined, {
        templateID: "base",
        timeout: 120,
        vmonS3Mounts: [
          {
            path: "/mnt/kept",
            uri: "s3://bucket/kept",
            endpoint: at,
            region: "us-east-1",
            mode: "writeback",
            credentials: keys,
          },
        ],
      });
      assert.equal(made.status, 201, made.text);
      return Sandbox.connect(made.json.sandboxID);
    };
    const first = await mount();
    const sh = async (box, words) =>
      (await box.commands.run(words, { user: "root", timeoutMs: 60_000 })).stdout;
    await sh(first, "printf x >/mnt/kept/file && mkdir /mnt/kept/dir");
    await sh(first, "chmod 600 /mnt/kept/file && chown 1234:4321 /mnt/kept/file");
    await sh(first, "touch -d @1000000000 /mnt/kept/file && chmod 700 /mnt/kept/dir");
    // A rename is a copy in the store, which keeps them.
    await sh(first, "mv /mnt/kept/file /mnt/kept/moved");
    const stat = "stat -c '%a %u %g %Y' /mnt/kept/moved && stat -c %a /mnt/kept/dir";
    assert.equal(await sh(first, stat), "600 1234 4321 1000000000\n700\n");
    await first.kill();
    // Another machine reads them from the store.
    const second = await mount();
    assert.equal(await sh(second, stat), "600 1234 4321 1000000000\n700\n");
    // Writing makes the time now and leaves the rest.
    await sh(second, "printf more >>/mnt/kept/moved");
    const [mode, uid, , when] = (await sh(second, "stat -c '%a %u %g %Y' /mnt/kept/moved")).split(
      " ",
    );
    assert.deepEqual([mode, uid], ["600", "1234"]);
    assert.ok(Number(when) > 1_700_000_000, when);
    await second.kill();
  },
  120_000,
);

const mounted = async (mode, folder) => {
  const made = await api("POST", "/sandboxes", undefined, {
    templateID: "base",
    timeout: 120,
    vmonS3Mounts: [
      {
        path: "/mnt/set",
        uri: `s3://bucket/${folder}`,
        endpoint: at,
        region: "us-east-1",
        mode,
        credentials: keys,
      },
    ],
  });
  assert.equal(made.status, 201, made.text);
  const box = await Sandbox.connect(made.json.sandboxID);
  // Both what was printed and how it ended.
  const sh = async (words) => {
    try {
      return (await box.commands.run(words, { user: "root", timeoutMs: 60_000 })).stdout;
    } catch (e) {
      if (e.stderr === undefined) throw e;
      return `failed: ${e.stderr}`;
    }
  };
  return { box, sh };
};
const listed = () =>
  execSync(`cd ${root}/bucket/tree && find . -mindepth 1 | LC_ALL=C sort`, { encoding: "utf8" });

await step(
  "a folder of a bucket is renamed key by key, and a writeback mount has no links",
  async () => {
    mkdirSync(`${root}/bucket/tree/old/deep`, { recursive: true });
    writeFileSync(`${root}/bucket/tree/old/one`, "1");
    writeFileSync(`${root}/bucket/tree/old/deep/two`, "2");
    mkdirSync(`${root}/bucket/tree/taken`);
    writeFileSync(`${root}/bucket/tree/taken/in`, "x");
    const { box, sh } = await mounted("writeback", "tree");
    // A rename itself, not mv's way round it by copying.
    const rename = (from, to) =>
      sh(`python3 -c 'import os; os.rename("/mnt/set/${from}", "/mnt/set/${to}")'`);
    await sh("chmod 640 /mnt/set/old/one");
    assert.match(await rename("old", "taken"), /Directory not empty/);
    assert.equal(await rename("old", "new"), "");
    assert.equal(listed(), "./new\n./new/deep\n./new/deep/two\n./new/one\n./taken\n./taken/in\n");
    assert.equal(await sh("cat /mnt/set/new/deep/two; stat -c %a /mnt/set/new/one"), "2640\n");
    // What is below follows it, for a program that is in there too.
    assert.equal(await sh("cd /mnt/set/new/deep && mv /mnt/set/new /mnt/set/last && cat two"), "2");
    assert.match(await sh("ln -s one /mnt/set/soft"), /Operation not permitted/);
    assert.match(await sh("ln /mnt/set/last/one /mnt/set/hard"), /Operation not permitted/);
    // "Do not replace" leaves both, and moves to a free name.
    const noReplace = (from, to) =>
      sh(
        `python3 -c 'import ctypes, os; c = ctypes.CDLL(None, use_errno=True); r = c.renameat2(-100, b"/mnt/set/${from}", -100, b"/mnt/set/${to}", 1); print(r and os.strerror(ctypes.get_errno()))'`,
      );
    assert.equal(await noReplace("last/one", "taken/in"), "File exists\n");
    assert.equal(await noReplace("last/one", "free"), "0\n");
    assert.equal(readFileSync(`${root}/bucket/tree/taken/in`, "utf8"), "x");
    assert.equal(readFileSync(`${root}/bucket/tree/free`, "utf8"), "1");
    await box.kill();
  },
  120_000,
);

await step(
  "a mount that does not write shows vibemon's modes",
  async () => {
    const { box, sh } = await mounted("ro", "tree");
    assert.equal(
      await sh("stat -c %a /mnt/set /mnt/set/taken /mnt/set/taken/in"),
      "555\n555\n444\n",
    );
    assert.match(await sh("touch /mnt/set/no"), /Read-only file system/);
    await box.kill();
  },
  120_000,
);

await step(
  "an overlay takes links, renames and removals, which stay in the machine",
  async () => {
    const before = listed();
    const { box, sh } = await mounted("overlay", "tree");
    assert.equal(await sh("stat -c '%a %u' /mnt/set /mnt/set/taken/in"), "777 0\n666 0\n");
    await sh("cd /mnt/set && ln -s taken/in soft && ln taken/in hard && printf y >>hard");
    assert.equal(await sh("cd /mnt/set && cat soft && readlink soft"), "xytaken/in\n");
    await sh("cd /mnt/set && mv taken moved && rm free && mkdir more && echo z >more/z");
    const now = "cd /mnt/set && find . -mindepth 1 | LC_ALL=C sort && cat hard";
    const want =
      "./hard\n./last\n./last/deep\n./last/deep/two\n./more\n./more/z\n./moved\n./moved/in\n./soft\nxy";
    assert.equal(await sh(now), want);
    assert.equal(listed(), before);
    // The layer is on the machine's disk, and is there after a pause.
    await box.pause();
    await box.connect();
    assert.equal(await sh(now), want);
    assert.equal(listed(), before);
    await box.kill();
  },
  120_000,
);

server?.kill();
done();
