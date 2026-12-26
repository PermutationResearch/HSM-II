#!/usr/bin/env node
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";

const mode = process.env.HOST_CASE;
const write = (bytes) => process.stdout.write(bytes);
let pending = Buffer.alloc(0);
let next = 0;

async function reply(value) {
  const body = Buffer.from(JSON.stringify(value));
  const size = Buffer.alloc(4);
  size.writeUInt32LE(body.length);
  write(size.subarray(0, 2));
  await delay(4);
  write(Buffer.concat([size.subarray(2), body.subarray(0, 1)]));
  await delay(4);
  write(body.subarray(1));
}

for await (const input of process.stdin) {
  pending = Buffer.concat([pending, input]);
  while (pending.length >= 4) {
    const length = pending.readUInt32LE();
    assert.ok(length && length <= 256 * 1024 * 1024);
    if (pending.length < length + 4) break;
    const request = JSON.parse(pending.subarray(4, length + 4).toString("utf8"));
    pending = pending.subarray(length + 4);
    if (next++ === 0) {
      assert.deepEqual(request, { hello: {} });
      if (mode === "timeout") await delay(5000);
      if (mode === "short") {
        write(Buffer.from([8, 0, 0, 0, 123]));
        process.exit(0);
      }
      if (mode === "oversized") {
        write(Buffer.from([1, 0, 0, 16]));
        continue;
      }
      if (mode === "bad-json") {
        write(Buffer.from([1, 0, 0, 0, 123]));
        continue;
      }
      await reply({
        welcome: { ops: mode === "no-browser" ? ["dom"] : ["browser", "dom"], revision: 2 },
      });
      continue;
    }
    const { id, browser } = request;
    assert.equal(id, next - 1);
    if (mode === "refuse") {
      await reply({ id, browser: { error: { kind: "not_found", message: "no block" } } });
    } else {
      await reply({ id: mode === "wrong-id" ? id + 1 : id, browser: { ok: browser } });
    }
  }
}
assert.equal(pending.length, 0);
if (mode === "crash") process.exitCode = 7;
