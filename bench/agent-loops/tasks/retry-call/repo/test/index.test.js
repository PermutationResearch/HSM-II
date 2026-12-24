import assert from "node:assert/strict";
import test from "node:test";
import { retry } from "../src/index.js";

const sleep = async () => {};

test("gives the value", async () => assert.equal(await retry(async () => 5, { sleep }), 5));

test("tries again after a failure", async () => {
  const value = await retry(
    async (n) => {
      if (n < 2) throw new Error("no");
      return n;
    },
    { sleep },
  );
  assert.equal(value, 2);
});
