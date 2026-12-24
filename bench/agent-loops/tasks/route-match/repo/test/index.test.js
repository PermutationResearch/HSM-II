import assert from "node:assert/strict";
import test from "node:test";
import { router } from "../src/index.js";

const match = router({ "/": "home", "/users/:id": "user", "/users/:id/posts": "posts" });

test("plain and named segments", () => {
  assert.deepEqual(match("/"), { handler: "home", params: {} });
  assert.deepEqual(match("/users/7"), { handler: "user", params: { id: "7" } });
  assert.deepEqual(match("/users/7/posts?page=2"), { handler: "posts", params: { id: "7" } });
});

test("nothing fits", () => assert.equal(match("/teams"), null));
