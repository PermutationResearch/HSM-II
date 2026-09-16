import { test } from "node:test";
import assert from "node:assert/strict";
import { keccak256Hex } from "../scripts/lib/keccak.mjs";

test("keccak256 known vectors (Ethereum keccak, not SHA3)", () => {
  assert.equal(keccak256Hex(""), "0xc5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470");
  assert.equal(keccak256Hex("abc"), "0x4e03657aea45a94fc7d47ba826c8d667c0d1e6e33a64a036ec44f58fa12d6c45");
  assert.equal(keccak256Hex("The quick brown fox jumps over the lazy dog"), "0x4d741b6f1eb29cb2a9b9911c82f56fa8d73b04959d3d9d222895df6c0b28aa15");
  // multi-block input (> 136-byte rate)
  assert.equal(keccak256Hex("a".repeat(200)).length, 66);
  assert.notEqual(keccak256Hex("a".repeat(200)), keccak256Hex("a".repeat(201)));
});

test("hex input is hashed as bytes, not as text", () => {
  assert.equal(keccak256Hex("0x"), keccak256Hex(""));
  assert.notEqual(keccak256Hex("0x61"), keccak256Hex("0x61" + "00"));
  assert.equal(keccak256Hex("0x616263"), keccak256Hex("abc"));
});
