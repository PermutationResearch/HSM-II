// Published templates and volumes against real object-store servers, versitygw for
// S3 and fake-gcs-server for Google's: `standin/try.sh stores.mjs`. It downloads
// their own releases, checked against their checksums, to the test machine.
import assert from "node:assert/strict";
import { execSync, spawn } from "node:child_process";
import { mkdirSync, openSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import { Sandbox, Volume } from "e2b";
import { googleXml } from "./gcsxml.mjs";
import { done, pause, step, url } from "./steps.mjs";

const home = process.env.MICROVM_HOME;
const releases = [
  [
    "https://github.com/versity/versitygw/releases/download/v1.12.0",
    "versitygw_v1.12.0_Linux_x86_64.tar.gz",
    "mv versitygw_*/versitygw .",
  ],
  [
    "https://github.com/fsouza/fake-gcs-server/releases/download/v1.56.1",
    "fake-gcs-server_1.56.1_Linux_amd64.tar.gz",
    "true",
  ],
];
const running = [];

const answers = async (at) => {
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
  assert.fail(`${at} does not answer`);
};
const serves = (program, words, env = {}) => {
  const log = openSync(`${program}.log`, "w");
  running.push(
    spawn(program, words, { env: { ...process.env, ...env }, stdio: ["ignore", log, log] }),
  );
};

await step(
  "the two store servers run",
  async () => {
    mkdirSync("/tmp/stores/s3/bucket", { recursive: true });
    mkdirSync("/tmp/stores/meta", { recursive: true });
    for (const [at, tarball, then] of releases) {
      const sums = `${tarball}.sums`;
      execSync(
        `cd /tmp/stores && curl -sfL -o ${tarball} ${at}/${tarball} && curl -sfL -o ${sums} ${at}/checksums.txt && grep ' ${tarball}$' ${sums} | sha256sum -c - && tar xzf ${tarball} && ${then}`,
      );
    }
    // The test machine's /tmp keeps no extended attributes.
    serves("/tmp/stores/versitygw", [
      ...["--access", "made-up-id", "--secret", "made-up-secret", "--region", "us-east-1"],
      ...["posix", "--sidecar", "/tmp/stores/meta", "/tmp/stores/s3"],
    ]);
    serves("/tmp/stores/fake-gcs-server", [
      ...["-scheme", "http", "-host", "127.0.0.1", "-port", "4443", "-backend", "memory"],
      // Google's XML API, which is what is spoken here, is answered for this name.
      // This server reads, lists and deletes by it, and has no upload: gcsxml.mjs
      // stands in front of it for that.
      ...["-public-host", "127.0.0.1:4443"],
    ]);
    await answers("http://127.0.0.1:7070");
    await answers("http://127.0.0.1:4443/storage/v1/b");
    const made = await fetch("http://127.0.0.1:4443/storage/v1/b", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ name: "bucket" }),
    });
    assert.ok(made.ok, `${made.status}`);
  },
  180_000,
);

// The token that a machine of Google's would be given.
const metadata = createServer((q, a) =>
  a.end(JSON.stringify({ access_token: "made-up", expires_in: 3600, token_type: "Bearer" })),
);
await new Promise((go) => metadata.listen(7171, "127.0.0.1", go));
const xml = googleXml({ token: "made-up", behind: 4443 });
await new Promise((go) => xml.listen(4444, "127.0.0.1", go));

const stores = {
  s3: {
    MICROVM_S3_ENDPOINT: "http://127.0.0.1:7070",
    AWS_ACCESS_KEY_ID: "made-up-id",
    AWS_SECRET_ACCESS_KEY: "made-up-secret",
    AWS_REGION: "us-east-1",
  },
  gs: { MICROVM_S3_ENDPOINT: "http://127.0.0.1:4444", GCE_METADATA_HOST: "127.0.0.1:7171" },
};

const words = (env) =>
  Object.entries(env)
    .map(([name, value]) => `${name}=${value}`)
    .join(" ");
// Not waited for synchronously: the program asks this one for its token.
const run = (env, command) =>
  new Promise((go, no) => {
    const child = spawn(
      "sudo",
      [
        "env",
        `MICROVM_HOME=${home}`,
        ...words(env).split(" "),
        process.env.MICROVM_BIN,
        ...command,
      ],
      { stdio: ["ignore", "pipe", "pipe"] },
    );
    let out = "";
    child.stdout.on("data", (d) => (out += d));
    child.stderr.on("data", (d) => (out += d));
    child.on("close", (code) => (code ? no(new Error(out.slice(-600))) : go(out)));
  });
const restart = async (env) => {
  execSync("sudo pkill -f '[m]icrovm serve'; true");
  await pause(500);
  execSync(
    `sudo env MICROVM_HOME=${home} MV_GUEST=${process.env.MV_GUEST} MICROVM_KERNEL=/bin/true MV_CPUS=/tmp/cpus MV_INIT=/tmp/fake-init ${words(env)} ${process.env.MICROVM_BIN} serve --port ${new URL(url).port} >>/tmp/serve.log 2>&1 &`,
  );
  await answers(`${url}/health`);
};

const envOf = (scheme) => ({
  ...stores[scheme],
  MICROVM_STORE: `${scheme}://bucket/fleet`,
  MICROVM_VOLUME_STORE: `${scheme}://bucket/vols`,
  // versitygw takes no part under 5 MiB, so that 12 MiB goes in three.
  MICROVM_S3_PART_BYTES: "5242880",
});

{
  const scheme = "s3";
  const env = envOf(scheme);
  const image = `${home}/images/shared-${scheme}`;
  await step(
    `${scheme}: a template is published, and brought back as it was`,
    async () => {
      execSync(
        `sudo mkdir -p ${image} && sudo cp ${home}/images/base/about.json ${image}/ && sudo dd if=/dev/urandom of=${image}/disk bs=1M count=12 status=none`,
      );
      const sum = () => execSync(`sudo sha256sum ${image}/disk`, { encoding: "utf8" });
      const before = sum();
      await run(env, ["publish", `shared-${scheme}`]);
      await run(env, ["images", "--remove", `shared-${scheme}`]);
      await run(env, ["fetch", `shared-${scheme}`]);
      assert.equal(sum(), before);
      await assert.rejects(run(env, ["fetch", "never-published"]), /no template/);
    },
    120_000,
  );
  await step(
    `${scheme}: a volume is kept in the store, through the API and in a sandbox`,
    async () => {
      await restart(env);
      const volume = await Volume.create(`data-${scheme}`);
      await volume.writeFile("/made.txt", "here");
      assert.equal(await volume.readFile("/made.txt"), "here");
      const box = await Sandbox.create("base", {
        timeoutMs: 120_000,
        volumeMounts: { "/data": volume },
      });
      const sh = async (command) =>
        (
          await box.commands.run(command).catch((e) => {
            throw new Error(`${command}: ${e.stderr}`);
          })
        ).stdout;
      assert.equal(await sh("cat /data/made.txt"), "here");
      await sh(
        "mkdir /data/in && dd if=/dev/urandom of=/var/tmp/big bs=1M count=12 status=none && cp /var/tmp/big /data/in/big",
      );
      assert.equal(await sh("cmp /var/tmp/big /data/in/big && ls /data/in"), "big\n");
      // What the store has of it, read by the other way in.
      assert.equal((await volume.getInfo("/in/big")).size, 12 << 20);
      await sh("mv /data/in/big /data/moved && rm /data/made.txt");
      const names = (await volume.list("/")).map((e) => e.name).sort();
      assert.deepEqual(names, ["in", "moved"]);
      await box.kill();
      await Volume.destroy(volume.volumeId);
    },
    120_000,
  );
}

await step(
  "gs: a template is published in parts by the XML API, and brought back as it was",
  async () => {
    const env = envOf("gs");
    const image = `${home}/images/shared-gs`;
    execSync(
      `sudo mkdir -p ${image} && sudo cp ${home}/images/base/about.json ${image}/ && sudo dd if=/dev/urandom of=${image}/disk bs=1M count=12 status=none`,
    );
    const sum = () => execSync(`sudo sha256sum ${image}/disk`, { encoding: "utf8" });
    const before = sum();
    xml.seen.length = 0;
    await run(env, ["publish", "shared-gs"]);
    // Initiate, three parts, complete.
    assert.ok(xml.seen.filter((r) => r.startsWith("PUT part")).length >= 3, xml.seen.join());
    assert.ok(xml.seen.includes("POST complete"), xml.seen.join());
    await run(env, ["images", "--remove", "shared-gs"]);
    await run(env, ["fetch", "shared-gs"]);
    assert.equal(sum(), before);
    await assert.rejects(run(env, ["fetch", "never-published"]), /no template/);
  },
  120_000,
);
await step(
  "gs: a volume in the store is written, mounted, moved and emptied",
  async () => {
    await restart(envOf("gs"));
    const volume = await Volume.create("data-gs");
    await volume.writeFile("/in/made.txt", "here");
    assert.equal(await volume.readFile("/in/made.txt"), "here");
    const box = await Sandbox.create("base", {
      timeoutMs: 120_000,
      volumeMounts: { "/data": volume },
    });
    const sh = async (command) =>
      (
        await box.commands.run(command).catch((e) => {
          throw new Error(`${command}: ${e.stderr}`);
        })
      ).stdout;
    assert.equal(await sh("cat /data/in/made.txt"), "here");
    await sh(
      "dd if=/dev/urandom of=/var/tmp/big bs=1M count=12 status=none && cp /var/tmp/big /data/in/big",
    );
    // A move in the store is a copy, which the store makes itself.
    xml.seen.length = 0;
    await sh("mv /data/in/big /data/moved");
    assert.ok(xml.seen.includes("PUT copy"), xml.seen.join());
    assert.equal(await sh("cmp /var/tmp/big /data/moved && ls /data/in"), "made.txt\n");
    await box.kill();
    await volume.remove("/in/made.txt");
    await assert.rejects(volume.readFile("/in/made.txt"));
    await Volume.destroy(volume.volumeId);
  },
  120_000,
);
await step("gs: without its token nothing is written", async () => {
  const put = await fetch("http://127.0.0.1:4444/bucket/none", { method: "PUT", body: "x" });
  assert.equal(put.status, 401);
});

metadata.close();
xml.close();
for (const child of running) child.kill();
done();
