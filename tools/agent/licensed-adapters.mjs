// Explicit, local-only smoke test for licensed Python adapters.
// Only the C program compiled below is opened. The normal agent sandbox applies.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { isAbsolute, join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";

const adapters = [
  ["ida", process.env.AGENT_TEST_IDA_PYTHON],
  ["binja", process.env.AGENT_TEST_BINJA_PYTHON],
].filter(([, python]) => python);
if (!adapters.length)
  throw new Error(
    "Set AGENT_TEST_IDA_PYTHON or AGENT_TEST_BINJA_PYTHON to the licensed interpreter",
  );

for (const [backend, python] of adapters) {
  test(
    `${backend} lists the two functions in a local fixture without changing its bytes`,
    { timeout: 120000 },
    async (t) => {
      assert.ok(isAbsolute(python), "Use an absolute interpreter path");
      const s = server(t, [], {
        settings: { disassembler: { backend }, [backend]: { python } },
      });
      writeFileSync(
        join(s.src, "example.c"),
        "int twice(int n) { return 2*n; }\nint main(void) { return twice(2); }\n",
      );
      execFileSync("cc", ["-O0", "-g", "example.c", "-o", "example"], { cwd: s.src });
      const binary = join(s.src, "example");
      const before = readFileSync(binary);
      const result = await s.call("dsm", { path: "example", action: "functions" });
      assert.equal(result.bad, false, result.text);
      assert.match(result.text, /\b_?twice\b/);
      assert.match(result.text, /\b_?main\b/);
      assert.deepEqual(readFileSync(binary), before);
    },
  );
}
