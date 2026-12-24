// E2B's code-interpreter package against template/interpreter.py, run by hand
// in a sandbox of the stand-in (a real one has it from its template).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { Sandbox } from "@e2b/code-interpreter";
import { done, pause, step } from "./steps.mjs";

const box = await Sandbox.create("base", { timeoutMs: 300_000 });
await box.files.write("/tmp/interpreter.py", readFileSync("interpreter.py", "utf8"));
await box.commands.run("/tmp/py/bin/python /tmp/interpreter.py", { background: true });
await pause(1500);

await step("code, its value and what it prints, kept from cell to cell", async () => {
  const first = await box.runCode(
    "x = 40\nprint('out')\nimport sys\nprint('err', file=sys.stderr)",
  );
  assert.equal(first.logs.stdout.join(""), "out\n");
  assert.equal(first.logs.stderr.join(""), "err\n");
  const second = await box.runCode("x + 2");
  assert.equal(second.text, "42");
  assert.equal(second.executionCount, 2);
});
await step("an error, and environment variables", async () => {
  const bad = await box.runCode("1 / 0");
  assert.equal(bad.error.name, "ZeroDivisionError");
  assert.match(bad.error.traceback, /1 \/ 0/);
  const got = await box.runCode("import os\nos.environ.get('A')", { envs: { A: "yes" } });
  assert.equal(got.text, "'yes'");
});
await step("a chart, and something shown as HTML", async () => {
  const chart = await box.runCode("import matplotlib.pyplot as plt\n_ = plt.plot([1, 2, 3])");
  assert.ok(chart.results[0].png.length > 100);
  const html = await box.runCode(
    "from IPython.display import HTML, display\ndisplay(HTML('<b>hi</b>'))",
  );
  assert.equal(html.results[0].html, "<b>hi</b>");
});
await step("contexts apart, restarted and removed", async () => {
  const other = await box.createCodeContext({ cwd: "/tmp" });
  assert.equal((await box.runCode("import os; os.getcwd()", { context: other })).text, "'/tmp'");
  assert.equal((await box.runCode("x", { context: other })).error.name, "NameError");
  assert.ok((await box.listCodeContexts()).some((c) => c.id === other.id));
  await box.runCode("y = 1", { context: other });
  await box.restartCodeContext(other);
  assert.equal((await box.runCode("y", { context: other })).error.name, "NameError");
  await box.removeCodeContext(other);
  assert.ok(!(await box.listCodeContexts()).some((c) => c.id === other.id));
});
await step("a cell that takes too long is interrupted", async () => {
  await assert.rejects(box.runCode("import time; time.sleep(60)", { timeoutMs: 1500 }));
  assert.equal((await box.runCode("x")).text, "40");
});
await box.kill();
done();
