// Bucket mounts against a real S3 server, versitygw over a folder of this test
// machine: `standin/try.sh s3real.mjs`. It downloads versitygw's own release
// (about 20 MB, checked against the release's checksums) to the test machine.
import assert from "node:assert/strict";
import { execSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, openSync, readdirSync, readFileSync, statSync } from "node:fs";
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

server?.kill();
done();
