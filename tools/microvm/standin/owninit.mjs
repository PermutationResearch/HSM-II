// Freeze and thaw beside a real systemd, in the container `owninit.sh` boots:
// the machine's programs are in groups of their own beside systemd's, and
// `mv-tick.service` stands for a service of the image.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { Sandbox } from "e2b";
import { done, pause, step } from "./steps.mjs";

const groups = "/sys/fs/cgroup";
const frozen = (name) => readFileSync(`${groups}/${name}/cgroup.freeze`, "utf8").trim();
const count = (file) => Number(readFileSync(file, "utf8").split("\n").length);
const moves = async (file) => {
  const before = count(file);
  await pause(800);
  return count(file) > before;
};

let box;
let post;
await step("create", async () => {
  box = await Sandbox.create("base", { timeoutMs: 300_000 });
  post = (path) =>
    fetch(`${process.env.E2B_API_URL}/sandboxes/${box.sandboxId}/envd${path}`, {
      method: "POST",
      headers: { "X-Access-Token": box.envdAccessToken },
    });
  await box.commands.run("while :; do echo >>/tmp/user-ticks; sleep 0.1; done", {
    background: true,
  });
  await pause(1000);
});
if (!box) process.exit(1);

await step(
  "systemd is the first program, and the machine's groups are beside its own",
  async () => {
    assert.equal(readFileSync("/proc/1/comm", "utf8").trim(), "systemd");
    // It leaves them alone when it reads its units again.
    execFileSync("systemctl", ["daemon-reload"]);
    const where = await box.commands.run("cat /proc/self/cgroup");
    assert.equal(where.stdout.trim(), "0::/user");
  },
);

await step("a second freeze at once is refused", async () => {
  const holder = spawn("flock", ["/tmp/mv-frozen-cgroup.lock", "sh", "-c", "echo held; sleep 3"]);
  await new Promise((done) => holder.stdout.once("data", done));
  const busy = await post("/freeze");
  assert.deepEqual([busy.status, await busy.text()], [503, ""]);
  await new Promise((done) => holder.once("exit", done));
});

await step(
  "freeze stops what the host started and no service, and thaw lets it go on",
  async () => {
    const answer = await post("/freeze?maxWaitMs=2000");
    assert.equal(answer.status, 200);
    const report = await answer.json();
    assert.deepEqual(
      [report.mode, report.requested, report.frozen, report.notFrozen, report.failed],
      ["legacy", 2, 2, 0, 0],
    );
    assert.equal(await moves("/tmp/user-ticks"), false);
    assert.equal(await moves("/tmp/service-ticks"), true);
    assert.equal((await post("/unfreeze")).status, 204);
    assert.equal(await moves("/tmp/user-ticks"), true);
  },
);

await step("freeze by hierarchy stops the services too, but not systemd's own", async () => {
  const answer = await post("/freeze?mode=hierarchy&maxWaitMs=2000");
  assert.equal(answer.status, 200);
  const report = await answer.json();
  assert.equal(report.mode, "hierarchy");
  assert.equal(report.notFrozen, 0, JSON.stringify(report));
  assert.ok(report.allowlisted >= 1, JSON.stringify(report));
  assert.equal(frozen("system.slice/mv-tick.service"), "1");
  assert.equal(frozen("system.slice/systemd-journald.service"), "0");
  assert.equal(frozen("init.scope"), "0");
  assert.equal(await moves("/tmp/user-ticks"), false);
  assert.equal(await moves("/tmp/service-ticks"), false);
  assert.equal((await post("/unfreeze")).status, 204);
  assert.equal(await moves("/tmp/user-ticks"), true);
  assert.equal(await moves("/tmp/service-ticks"), true);
});

await box.kill();
done();
