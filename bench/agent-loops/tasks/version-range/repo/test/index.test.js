import assert from "node:assert/strict";
import test from "node:test";
import { best, compare, satisfies } from "../src/index.js";

test("orders releases", () => {
  assert.equal(compare("1.2.3", "1.10.0"), -1);
  assert.equal(compare("2.0.0", "2.0.0"), 0);
  assert.equal(compare("1.0.0", "1.0.0-rc.1"), 1);
});

test("caret and tilde", () => {
  assert.ok(satisfies("1.9.0", "^1.2.3"));
  assert.ok(!satisfies("2.0.0", "^1.2.3"));
  assert.ok(satisfies("1.2.9", "~1.2.3"));
  assert.ok(!satisfies("1.3.0", "~1.2.3"));
});

test("best match", () => {
  assert.equal(best(["1.0.0", "1.4.0", "2.0.0"], "^1.0.0"), "1.4.0");
  assert.equal(best(["2.0.0"], "^1.0.0"), null);
});
