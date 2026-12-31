// Builds web.m with a small program around it and lets it load pages from here: node --test
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";

test("the browser view", { skip: process.platform !== "darwin" }, async (t) => {
  const dir = mkdtempSync(path.join(tmpdir(), "web"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const bin = path.join(dir, "web_test");
  const at = import.meta.dirname;
  execFileSync("clang", [
    "-std=c17",
    "-fobjc-arc",
    "-Wall",
    "-Wextra",
    "-Werror",
    "-framework",
    "AppKit",
    "-framework",
    "WebKit",
    "-framework",
    "AVFoundation",
    "-framework",
    "CoreMedia",
    "-framework",
    "CoreVideo",
    "-framework",
    "CoreGraphics",
    "-framework",
    "CoreText",
    "-framework",
    "QuartzCore",
    "-framework",
    "Carbon",
    "-o",
    bin,
    path.join(at, "web.m"),
    path.join(at, "drop.m"),
    path.join(at, "web_test.m"),
  ]);
  const server = createServer((q, r) => {
    if (q.url === "/file.bin") r.setHeader("content-type", "application/octet-stream").end("x");
    else
      r.setHeader("content-type", "text/html").end(
        q.url === "/second"
          ? "<title>Second</title>"
          : "<title>First</title><a href=/second target=_blank>on</a>",
      );
  });
  await new Promise((done) => server.listen(0, "localhost", done));
  t.after(() => server.closeAllConnections() ?? server.close());
  const child = spawn(bin, [String(server.address().port)], { stdio: ["ignore", "pipe", "pipe"] });
  let out = "";
  for (const s of [child.stdout, child.stderr]) s.on("data", (d) => (out += d));
  const code = await new Promise((done) => child.on("close", done));
  assert.equal(code, 0, out);
});
