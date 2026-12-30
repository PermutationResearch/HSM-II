// E2B's command line against the server over the stand-in (try.sh).
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { Sandbox } from "e2b";
import { done, step } from "./steps.mjs";

const e2b = (...words) => execFileSync("e2b", words, { encoding: "utf8", timeout: 25_000 });

const box = await Sandbox.create("base", { timeoutMs: 300_000 });
await step("e2b sandbox list and info", () => {
  assert.match(e2b("sandbox", "list"), new RegExp(box.sandboxId));
  assert.match(e2b("sandbox", "info", box.sandboxId), /base/);
});
await step("e2b sandbox exec", () => {
  assert.equal(e2b("sandbox", "exec", box.sandboxId, "echo", "from-cli"), "from-cli\n");
});
await step("e2b sandbox metrics and logs", () => {
  e2b("sandbox", "metrics", box.sandboxId);
  assert.match(e2b("sandbox", "logs", box.sandboxId), /the machine started/);
});
await step("e2b sandbox snapshot, fork, pause, resume and kill", async () => {
  e2b("sandbox", "snapshot", "create", box.sandboxId);
  assert.match(e2b("sandbox", "snapshot", "list"), /./);
  const forked = e2b("sandbox", "fork", box.sandboxId).trim().split("\n").at(-1);
  assert.notEqual(forked, box.sandboxId);
  e2b("sandbox", "pause", box.sandboxId);
  e2b("sandbox", "resume", box.sandboxId);
  e2b("sandbox", "kill", box.sandboxId, forked);
  assert.equal(await box.isRunning(), false);
});
await step("e2b template list", () => {
  e2b("template", "list");
});
done();
