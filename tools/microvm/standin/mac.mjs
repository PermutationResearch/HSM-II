// The official e2b package against a server with real machines (mac.sh): what
// the stand-in cannot show of the guest, the folders and the saved machine.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { Sandbox } from "e2b";
import { api, done, pause, step, user } from "./steps.mjs";

let box;
await step(
  "a sandbox of the base template",
  async () => {
    box = await Sandbox.create("base", { timeoutMs: 600_000 });
  },
  900_000,
);
if (!box) process.exit(1);
await step("a command, its variables and its own number", async () => {
  const said = await box.commands.run("echo $((6 * 7)) $A", { envs: { A: "yes" } });
  assert.equal(said.stdout, "42 yes\n");
  const running = await box.commands.run("echo $$; sleep 30", { background: true });
  const pid = running.pid;
  assert.ok((await box.commands.list()).some((p) => p.pid === pid));
  assert.equal(await box.commands.kill(pid), true);
});
await step("files are written, listed with their owner and read back", async () => {
  await box.files.write("/tmp/dir/a", "content");
  assert.equal(await box.files.read("/tmp/dir/a"), "content");
  const [entry] = await box.files.list("/tmp/dir");
  assert.equal(entry.name, "a");
  assert.equal(entry.owner, "user");
});
await step("freeze holds programs, and thaw lets them go on", async () => {
  await box.commands.run("while :; do echo >>/tmp/ticks; sleep 0.1; done", { background: true });
  const own = (path) =>
    fetch(`${process.env.E2B_API_URL}/sandboxes/${box.sandboxId}/envd${path}`, {
      method: "POST",
      headers: { "X-Access-Token": box.envdAccessToken },
    });
  const report = await (await own("/freeze?maxWaitMs=2000")).json();
  assert.deepEqual([report.requested, report.frozen, report.notFrozen], [2, 2, 0]);
  assert.equal((await own("/unfreeze")).status, 204);
  const ticks = async () => Number((await box.commands.run("wc -l </tmp/ticks")).stdout);
  const before = await ticks();
  await new Promise((go) => setTimeout(go, 500));
  assert.ok((await ticks()) > before);
});
await step(
  "a paused sandbox comes back with what it had",
  async () => {
    await box.pause();
    const again = await Sandbox.connect(box.sandboxId);
    assert.equal((await again.commands.run("cat /tmp/dir/a")).stdout, "content");
  },
  120_000,
);
await step("kill", async () => {
  await box.kill();
  assert.equal(await Sandbox.kill(box.sandboxId), false);
});

mkdirSync("files", { recursive: true });
writeFileSync("files/hello", "sent\n");
const sent = execFileSync("/usr/bin/tar", ["-czf", "-", "-C", "files", "hello"], {
  env: { ...process.env, COPYFILE_DISABLE: "1" },
});

// A template built through the API from a real base, only where downloads are
// allowed: debian:bookworm-slim from Docker Hub and vibemon's apt packages.
if (process.env.MV_DOWNLOAD === "1")
  await step(
    "a template is built from a real base, tagged, used and deleted",
    async () => {
      const { json: made } = await api("POST", "/v3/templates", user, { name: "mine:v1" });
      const at = `/templates/mine/builds/${made.buildID}`;
      const hash = createHash("sha256").update(sent).digest("hex");
      const upload = await api("GET", `/templates/mine/files/${hash}`);
      await fetch(upload.json.url, { method: "PUT", body: sent });
      const started = await api("POST", `/v2${at}`, user, {
        fromImage: "debian:bookworm-slim",
        steps: [
          { type: "COPY", args: ["hello", "/hello"], filesHash: hash },
          { type: "ENV", args: ["COLOUR", "deep $blue"] },
        ],
      });
      assert.equal(started.status, 202, started.text);
      let status;
      do {
        await pause(1000);
        status = (await api("GET", `${at}/status`)).json;
      } while (status.status === "building" || status.status === "waiting");
      assert.equal(status.status, "ready", JSON.stringify(status.reason));
      const from = await Sandbox.create("mine:v1", { timeoutMs: 120_000 });
      // vibemon fills $NAME in from what was set before, and nothing sets blue.
      const said = await from.commands.run('cat /hello; echo "$COLOUR"');
      assert.equal(said.stdout, "sent\ndeep \n");
      await from.kill();
      const shown = (await api("GET", `/templates/${made.templateID}`)).json;
      assert.deepEqual([shown.buildCount, shown.spawnCount], [1, 1]);
      await api("POST", "/templates/tags", user, { target: "mine", tags: ["old"] });
      const tags = (await api("GET", "/templates/mine/tags")).json.map((t) => t.tag).sort();
      assert.deepEqual(tags, ["default", "old", "v1"]);
      assert.equal(
        (await api("DELETE", "/templates/tags", user, { name: "mine", tags: ["old"] })).status,
        204,
      );
      assert.equal((await api("DELETE", "/templates/mine")).status, 204);
      assert.equal((await api("GET", "/templates/mine")).status, 404);
    },
    900_000,
  );
done();
