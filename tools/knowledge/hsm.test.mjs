import assert from "node:assert/strict";
import {
  mkdirSync,
  mkdtempSync,
  realpathSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { hsmPages } from "./hsm.mjs";

function fixture(t) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "hsm-knowledge-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const dir = join(root, "docs-site", "public");
  mkdirSync(join(dir, "llm"), { recursive: true });
  const put = (file, data) => writeFileSync(join(dir, file), data);
  const map = (entries) => put("route-to-llm.json", JSON.stringify(entries));
  map({
    "/": "/llm/home.md",
    "/guide": "/llm/index.md",
    "/guide/": "/llm/index.md",
    "/guide/reference/test": "/llm/OPERATOR_GUIDE.md",
    "/guide/private": "/llm/unavailable.md",
  });
  put("llm/home.md", "Welcome");
  put("llm/index.md", "# Guide\n");
  return { dir, root, put, map };
}

test("HSM selection preserves Markdown bytes in request order without crawling other exports", (t) => {
  const { dir, put } = fixture(t);
  const markdown = "\uFEFF# Reprise 🧪\r\n\r\n  text  \r\n";
  put("llm/OPERATOR_GUIDE.md", markdown);
  put("llm/unlisted.md", "Do not include");
  assert.deepEqual(hsmPages(dir, ["/guide/reference/test", "/", "/guide"]), [
    { route: "/guide/reference/test", title: "Reprise 🧪", markdown },
    { route: "/", title: "HSM-II", markdown: "Welcome" },
    { route: "/guide", title: "Guide", markdown: "# Guide\n" },
  ]);
});

test("HSM routes must be explicit, canonical, unique and mapped", (t) => {
  const { dir } = fixture(t);
  for (const routes of [
    null,
    [],
    ["/", "/"],
    ["/guide/"],
    ["/guide/../home"],
    ["/guide/%2f"],
    ["/guide/index.html"],
    ["https://example.invalid"],
    ["/guide/unlisted"],
    ["/guide", "/not-known"],
    [null],
    Array(129).fill("/"),
  ]) {
    assert.throws(() => hsmPages(dir, routes));
  }
  assert.throws(() => hsmPages("docs-site/public", ["/"]), /absolute/);
  assert.throws(() => hsmPages(dir + "/../public", ["/"]), /absolute/);
});

test("HSM mapping accepts only direct Markdown exports under llm", (t) => {
  const { dir, put, map } = fixture(t);
  for (const target of [
    "../private.md",
    "/llm/../../private.md",
    "/llm/private.txt",
    "/llm/.hidden.md",
    "/llm/nested/private.md",
    "/llm/home.md?download",
    "/llm/home.md#fragment",
    "/llm/%2e.md",
    ["home.md"],
  ]) {
    map({ "/guide": target });
    assert.throws(() => hsmPages(dir, ["/guide"]), /unsafe/);
  }
  put("route-to-llm.json", "invalid-private-fixture");
  assert.throws(() => hsmPages(dir, ["/guide"]), /^Error: Invalid HSM documentation route map$/);
});

test("HSM rejects links in directory, manifest and content paths", (t) => {
  const { root, dir } = fixture(t);
  for (const path of ["llm/home.md", "llm", "route-to-llm.json", ".", ".."]) {
    const source = join(dir, path);
    const saved = join(root, "saved");
    renameSync(source, saved);
    symlinkSync(saved, source);
    assert.throws(() => hsmPages(dir, ["/"]), /symlinks/);
    rmSync(source);
    renameSync(saved, source);
  }
});

test("HSM bounds per-file and cumulative bytes and rejects malformed UTF-8", (t) => {
  const { dir, put, map } = fixture(t);
  put("llm/home.md", Buffer.from([0xff]));
  assert.throws(() => hsmPages(dir, ["/"]), /utf-8/);
  const page = "ü".repeat(512 * 1024);
  put("llm/home.md", page + "!");
  assert.throws(() => hsmPages(dir, ["/"]), /1 MiB/);
  put("llm/home.md", page);
  const routes = Array.from({ length: 9 }, (_, i) => "/guide/page-" + i);
  map(Object.fromEntries(routes.map((r) => [r, "/llm/home.md"])));
  assert.throws(() => hsmPages(dir, routes), /8 MiB/);
  put("route-to-llm.json", page + "!");
  assert.throws(() => hsmPages(dir, ["/"]), /1 MiB/);
});
