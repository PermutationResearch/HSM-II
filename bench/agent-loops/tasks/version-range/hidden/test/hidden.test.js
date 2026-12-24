import assert from "node:assert/strict";
import test from "node:test";
import { best, compare, satisfies } from "../src/index.js";

test("caret on 0.x stays in the minor", () => {
  assert.ok(satisfies("0.2.9", "^0.2.3"));
  assert.ok(!satisfies("0.3.0", "^0.2.3"));
});

test("caret on 0.0.x is that patch only", () => {
  assert.ok(satisfies("0.0.3", "^0.0.3"));
  assert.ok(!satisfies("0.0.4", "^0.0.3"));
});

test("pre-release identifiers follow semver precedence", () => {
  const ordered = [
    "1.0.0-alpha",
    "1.0.0-alpha.1",
    "1.0.0-alpha.beta",
    "1.0.0-beta",
    "1.0.0-beta.2",
    "1.0.0-beta.11",
    "1.0.0-rc.1",
    "1.0.0",
  ];
  for (let i = 1; i < ordered.length; i++) {
    assert.equal(compare(ordered[i - 1], ordered[i]), -1, `${ordered[i - 1]} < ${ordered[i]}`);
    assert.equal(compare(ordered[i], ordered[i - 1]), 1);
  }
});

test("stable ranges never match pre-releases", () => {
  assert.ok(!satisfies("1.3.0-beta.1", "^1.2.0"));
  assert.ok(!satisfies("1.2.4-beta.1", "~1.2.3"));
  assert.equal(best(["1.2.0", "1.3.0-beta.1"], "^1.0.0"), "1.2.0");
});

test("pre-release ranges match only their own version line", () => {
  assert.ok(satisfies("1.0.0-beta.11", "^1.0.0-beta.2"));
  assert.ok(satisfies("1.0.0", "^1.0.0-beta.2"));
  assert.ok(!satisfies("1.1.0-beta.1", "^1.0.0-beta.2"));
  assert.equal(best(["1.0.0-beta.2", "1.0.0-beta.11"], "^1.0.0-beta.1"), "1.0.0-beta.11");
});

test("build metadata is ignored", () => {
  assert.equal(compare("1.0.0+a", "1.0.0+b"), 0);
  assert.ok(satisfies("1.0.0+a", "1.0.0"));
});
