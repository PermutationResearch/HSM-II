// omp's `play`: a recording shown again at a chosen speed, with long quiet
// stretches cut short, in either form `sessions record` leaves.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

/** One record of the BSD `script`: length, time, and which way it went. */
function record(data, seconds, way, big) {
  const head = Buffer.alloc(24);
  const put = (v, at) =>
    big ? head.writeBigUInt64BE(BigInt(v), at) : head.writeBigUInt64LE(BigInt(v), at);
  put(data.length, 0);
  put(seconds, 8);
  if (big) head.writeUInt32BE(way.charCodeAt(0), 20);
  else head.writeUInt32LE(way.charCodeAt(0), 20);
  return Buffer.concat([head, Buffer.from(data)]);
}

test("play goes faster with -s and cuts quiet stretches with -i", async (t) => {
  const l = await lab(t, []);
  const play = (...words) => {
    const began = Date.now();
    const r = spawnSync(BIN, ["play", ...words], { cwd: l.src, env: l.env, encoding: "utf8" });
    return { ...r, took: Date.now() - began };
  };
  const timed = join(l.src, "timed");
  writeFileSync(timed, "Script started on a day\nfirst\nsecond\n");
  writeFileSync(`${timed}.times`, "0.000001 6\n60.000000 7\n");
  const cut = play(timed, "--idle-limit", "0.2");
  assert.equal(cut.status, 0, cut.stderr);
  assert.equal(cut.stdout, "first\nsecond\n");
  assert.ok(cut.took < 10_000, `${cut.took} ms`);
  const fast = play(timed, "-s", "600");
  assert.equal(fast.stdout, "first\nsecond\n", fast.stderr);
  assert.ok(fast.took < 10_000, `${fast.took} ms`);
  for (const big of [false, true]) {
    const file = join(l.src, `stamped-${big}`);
    const parts = [
      record("", 100, "s", big),
      record("one ", 100, "o", big),
      record("typed", 130, "i", big),
      record("two", 160, "o", big),
    ];
    writeFileSync(file, Buffer.concat(parts));
    const r = play(file, "--speed=100", "-i", "30");
    assert.equal(r.status, 0, r.stderr);
    assert.equal(r.stdout, "one two");
    assert.ok(r.took >= 250 && r.took < 10_000, `${r.took} ms`);
  }
  assert.match(play("-s", "0", timed).stderr, /above nought/u);
  assert.match(play(join(l.src, "greet.txt")).stderr, /not a recording/u);
  assert.match(play().stderr, /nothing is recorded yet/u);
});
