import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import { gzipSync } from "node:zlib";
import path from "node:path";
import test from "node:test";

const nextChunksRoot = path.resolve(".next/static/chunks");
const reviewChunkDirectory = path.join(nextChunksRoot, "app/workspace/review");
const RENDERER_GZIP_BUDGET_BYTES = 160 * 1024;

async function javascriptFiles(directory) {
  return (await readdir(directory)).filter((file) => file.endsWith(".js"));
}

test("diff renderer is review-route-only and remains within its gzip budget", async () => {
  const topLevelFiles = await javascriptFiles(nextChunksRoot);
  const rendererCandidates = [];

  for (const file of topLevelFiles) {
    const source = await readFile(path.join(nextChunksRoot, file));
    if (source.includes("VirtualizedFileDiff") && source.includes("PatchDiff")) {
      rendererCandidates.push({ file, source });
    }
  }

  assert.equal(rendererCandidates.length, 1, "expected exactly one emitted @pierre/diffs renderer chunk");

  const renderer = rendererCandidates[0];
  const rendererChunkId = renderer.file.split("-")[0];
  const rendererGzipBytes = gzipSync(renderer.source).byteLength;
  assert.ok(
    rendererGzipBytes <= RENDERER_GZIP_BUDGET_BYTES,
    `renderer gzip size ${rendererGzipBytes} exceeded ${RENDERER_GZIP_BUDGET_BYTES}`,
  );

  const reviewChunks = await javascriptFiles(reviewChunkDirectory);
  assert.equal(reviewChunks.length, 1, "expected one review page chunk");
  const reviewSource = await readFile(path.join(reviewChunkDirectory, reviewChunks[0]), "utf8");
  assert.match(reviewSource, new RegExp(`(?:,|\\[)${rendererChunkId}(?:,|\\])`));

  const appRoot = path.join(nextChunksRoot, "app");
  const routeDirectories = await readdir(appRoot, { recursive: true });
  const otherRouteReferences = [];
  for (const entry of routeDirectories) {
    if (!entry.endsWith(".js") || entry.includes("workspace/review/")) continue;
    const source = await readFile(path.join(appRoot, entry), "utf8");
    if (new RegExp(`(?:,|\\[)${rendererChunkId}(?:,|\\])`).test(source)) {
      otherRouteReferences.push(entry);
    }
  }
  assert.deepEqual(otherRouteReferences, []);
});
