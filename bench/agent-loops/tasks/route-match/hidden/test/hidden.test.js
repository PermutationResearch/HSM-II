import assert from "node:assert/strict";
import test from "node:test";
import { router } from "../src/index.js";

test("plain text wins in any order", () => {
  for (const routes of [
    { "/users/:id": "user", "/users/new": "new" },
    { "/users/new": "new", "/users/:id": "user" },
  ]) {
    assert.deepEqual(router(routes)("/users/new"), { handler: "new", params: {} });
    assert.equal(router(routes)("/users/7").handler, "user");
  }
});

test("the first segment that differs decides", () => {
  const routes = [
    ["/:a/x/y", "late"],
    ["/p/:b/:c", "early"],
  ];
  for (const order of [routes, [...routes].reverse()]) {
    assert.equal(router(Object.fromEntries(order))("/p/x/y").handler, "early");
  }
});

test("parameters are decoded, once", () => {
  const match = router({ "/users/:id": "user" });
  assert.equal(match("/users/Ana%20Lima").params.id, "Ana Lima");
  assert.equal(match("/users/a%2Fb").params.id, "a/b");
  assert.equal(match("/users/100%2525").params.id, "100%25");
});

test("what cannot be decoded matches nothing", () => {
  assert.equal(router({ "/users/:id": "user" })("/users/%E0%A4%A"), null);
});

test("one slash at the end is ignored", () => {
  const match = router({ "/": "home", "/users": "list", "/users/:id": "user" });
  assert.equal(match("/users/").handler, "list");
  assert.equal(match("/users/7/").params.id, "7");
  assert.equal(match("/").handler, "home");
  assert.equal(match("/users//"), null);
});

test("fragments are ignored", () => {
  const match = router({ "/users/:id": "user" });
  assert.equal(match("/users/7#top").params.id, "7");
  assert.equal(match("/users/7#a?b").params.id, "7");
});
