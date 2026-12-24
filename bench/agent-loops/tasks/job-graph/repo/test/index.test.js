import assert from "node:assert/strict";
import test from "node:test";
import { run } from "../src/index.js";

test("runs in dependency order", async () => {
  const order = [];
  const job = (name, needs) => ({
    needs,
    work: async () => {
      order.push(name);
      return name;
    },
  });
  const results = await run({ b: job("b", ["a"]), a: job("a", []) });
  assert.deepEqual(order, ["a", "b"]);
  assert.deepEqual(results.b, { status: "done", value: "b" });
});

test("no jobs", async () => {
  assert.deepEqual(await run({}), {});
});
