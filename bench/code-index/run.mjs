#!/usr/bin/env node
// Measures how often each search mode finds the right file.
//   node bench/code-index/run.mjs --bin PATH [--root crates] [--out results.json]
// Embed first: code-index --root crates sync --embed
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, realpathSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "../..");
const { values } = parseArgs({
  options: {
    bin: { type: "string", default: "code-index" },
    root: { type: "string", default: "crates" },
    out: { type: "string" },
  },
});
const root = realpathSync(join(repo, values.root));
const source = readFileSync(join(here, "queries.json"), "utf8");
const queries = JSON.parse(source);
const call = (...args) =>
  execFileSync(values.bin, ["--root", root, ...args], { encoding: "utf8", maxBuffer: 1 << 26 });

const status = JSON.parse(call("status"));
if (status.chunks !== status.chunks_with_vectors) {
  console.error(
    `only ${status.chunks_with_vectors} of ${status.chunks} chunks have vectors; run sync --embed first`,
  );
  process.exit(1);
}
search("warm up the model", "vector");

function search(query, mode) {
  const start = performance.now();
  const reply = JSON.parse(call("search", query, "--mode", mode, "--limit", "50", "--json"));
  if (reply.note) throw new Error(`${mode}: ${reply.note}`);
  const files = [...new Set(reply.hits.map((hit) => join(values.root, hit.path)))];
  return { files, ms: performance.now() - start };
}

const modes = {};
for (const mode of ["keyword", "vector", "hybrid"]) {
  const ranks = [];
  const times = [];
  for (const { q, files } of queries) {
    const found = search(q, mode);
    const at = found.files.findIndex((file) => files.includes(file));
    ranks.push(at < 0 ? null : at + 1);
    times.push(found.ms);
  }
  const recall = (k) => ranks.filter((rank) => rank !== null && rank <= k).length;
  times.sort((a, b) => a - b);
  modes[mode] = {
    recall_at_1: recall(1),
    recall_at_5: recall(5),
    recall_at_10: recall(10),
    mrr: Number(
      (ranks.reduce((sum, rank) => sum + (rank ? 1 / rank : 0), 0) / ranks.length).toFixed(3),
    ),
    median_ms: Math.round(times[Math.floor(times.length / 2)]),
    max_ms: Math.round(times.at(-1)),
    ranks,
  };
}
const result = {
  queries: queries.length,
  queries_sha256: createHash("sha256").update(source).digest("hex"),
  root: values.root,
  root_hash: status.root_hash,
  chunks: status.chunks,
  modes,
};
if (values.out) writeFileSync(values.out, `${JSON.stringify(result, null, 1)}\n`);
console.table(
  Object.fromEntries(Object.entries(modes).map(([mode, { ranks, ...rest }]) => [mode, rest])),
);
