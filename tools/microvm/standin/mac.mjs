// The official e2b package against a server with real machines (mac.sh): what
// the stand-in cannot show of the guest, the folders and the saved machine.
import assert from "node:assert/strict";
import { Sandbox } from "e2b";
import { done, step } from "./steps.mjs";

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
done();
