// One known template in a real machine (mac.sh): what `templates.sh` tries in a
// container, here booted.
import assert from "node:assert/strict";
import { Sandbox } from "e2b";
import { done, pause, step } from "./steps.mjs";

const name = process.argv[2];
let box;
await step(
  `a sandbox of ${name}`,
  async () => {
    box = await Sandbox.create(name, { timeoutMs: 900_000 });
  },
  900_000,
);
if (!box) process.exit(1);
const run = async (words) => (await box.commands.run(words, { timeoutMs: 120_000 })).stdout;
const until = async (words, seconds = 90) => {
  for (let i = 0; i < seconds; i++) {
    if (
      await run(words).then(
        () => true,
        () => false,
      )
    )
      return;
    await pause(1000);
  }
  assert.fail(`never: ${words}`);
};
const booted = () => run("cat /proc/1/comm").then((said) => assert.equal(said.trim(), "systemd"));

const checks = {
  async "code-interpreter-v1"() {
    await until("curl -sf http://127.0.0.1:49999/health", 120);
    for (const [language, code, wanted] of [
      ["python", "6 * 7", "42"],
      ["javascript", "console.log(6 * 7)", "42"],
      ["r", "cat(6 * 7)", "42"],
      ["bash", "echo $((6 * 7))", "42"],
      ["java", "System.out.println(6 * 7);", "42"],
    ]) {
      const body = Buffer.from(JSON.stringify({ language, code })).toString("base64");
      const said = await run(
        `echo ${body} | base64 -d | curl -s -m 100 -H 'Content-Type: application/json' -d @- http://127.0.0.1:49999/execute`,
      );
      assert.ok(said.includes(wanted), `${language}: ${said}`);
    }
  },
  async desktop() {
    const shown = { background: true, envs: { DISPLAY: ":0" } };
    await box.commands.run("Xvfb :0 -ac -screen 0 1024x768x24 -nolisten tcp", shown);
    await until("DISPLAY=:0 xdpyinfo", 30);
    await box.commands.run("startxfce4", shown);
    await until("DISPLAY=:0 xdotool search --class xfce4-panel");
    await box.commands.run("google-chrome-stable --no-first-run", shown);
    await until("DISPLAY=:0 xdotool search --onlyvisible --class chrome");
  },
  async "mcp-gateway"() {
    await booted();
    await until("sudo docker info");
    assert.ok((await run("sudo docker run --rm hello-world")).includes("Hello from Docker"));
  },
  async "ubuntu-systemd"() {
    await booted();
    await until("grep -qx ok /run/vmon-probe");
    await until('test "$(cat /tmp/vmon-heartbeat)" -ge 2');
    // Freeze by control group beside the init (the guest's own groups).
    await box.commands.run("sleep 600", { background: true });
    const post = (path) =>
      fetch(`${process.env.E2B_API_URL}/sandboxes/${box.sandboxId}/envd${path}`, {
        method: "POST",
        headers: { "X-Access-Token": box.envdAccessToken },
      });
    for (const mode of ["legacy", "hierarchy"]) {
      const answer = await post(`/freeze?mode=${mode}&maxWaitMs=2000`);
      const report = await answer.json();
      assert.equal(answer.status, 200);
      assert.equal((await post("/unfreeze")).status, 204);
      assert.ok(report.frozen >= 2 && report.notFrozen === 0, JSON.stringify(report));
    }
  },
  "debian-uefi": booted,
};
await step(
  `what ${name} holds`,
  async () => {
    assert.ok(checks[name], `no check for ${name}`);
    await checks[name]();
  },
  600_000,
);
await box.kill();
done();
