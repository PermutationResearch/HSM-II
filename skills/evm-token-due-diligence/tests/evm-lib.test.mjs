import { test } from "node:test";
import assert from "node:assert/strict";
import { SELECTORS, selector, decodeAbiString, decodeUint, wordToAddress, v4PoolId, redactUrl, normalizeAddress, EIP1967, PROXY_SLOTS, eip1167Implementation, hasDelegatecall } from "../scripts/lib/evm.mjs";

test("ERC-20 selectors match the canonical 4-byte ids", () => {
  assert.equal(SELECTORS.name, "0x06fdde03");
  assert.equal(SELECTORS.symbol, "0x95d89b41");
  assert.equal(SELECTORS.decimals, "0x313ce567");
  assert.equal(SELECTORS.totalSupply, "0x18160ddd");
  assert.equal(SELECTORS.owner, "0x8da5cb5b");
  assert.equal(selector("transfer(address,uint256)"), "0xa9059cbb");
});

test("EIP-1967 slots are the published constants", () => {
  assert.equal(EIP1967.implementation, "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc");
  assert.equal(EIP1967.admin, "0xb53127684a568b3173ae13b9f8a6016e243e63b6e8ee1178d6a717850b5d6103");
});

test("pre-1967 proxy slots are the published constants", () => {
  assert.equal(PROXY_SLOTS.eip1822, "0xc5f16f0fcc639fa48a6947836d9850f504798523bf8c9a3a87d5876cf622bcf7");
  assert.equal(PROXY_SLOTS.zeppelinos, "0x7050c9e0f4ca769c69bd3a8ef740bc37934f8e2c036e5a723fd8ee048ed3f8c3");
});

test("EIP-1167 clone detection reads the embedded implementation and nothing else", () => {
  const impl = "0xbebebebebebebebebebebebebebebebebebebebe";
  assert.equal(eip1167Implementation("0x363d3d373d3d3d363d73" + impl.slice(2) + "5af43d82803e903d91602b57fd5bf3"), impl);
  assert.equal(eip1167Implementation("0x363D3D373D3D3D363D73" + impl.slice(2).toUpperCase() + "5AF43D82803E903D91602B57FD5BF3"), impl);
  assert.equal(eip1167Implementation("0x363d3d373d3d3d363d73" + impl.slice(2) + "5af43d82803e903d91602b57fd5bf300"), null, "trailing bytes are not a clone");
  assert.equal(eip1167Implementation("0x"), null);
  assert.equal(eip1167Implementation(null), null);
});

test("DELEGATECALL scan walks opcodes and skips PUSH immediates", () => {
  assert.equal(hasDelegatecall("0x5af4"), true);
  assert.equal(hasDelegatecall("0x60f4"), false, "PUSH1 0xf4 is data");
  assert.equal(hasDelegatecall("0x7f" + "f4".repeat(32) + "00"), false, "PUSH32 of 0xf4 bytes is data");
  assert.equal(hasDelegatecall("0x7f" + "00".repeat(32) + "f4"), true, "opcode after a PUSH32 is scanned");
  assert.equal(hasDelegatecall("0x"), false);
  assert.equal(hasDelegatecall(null), false);
});

test("ABI string decode: dynamic string, bytes32 fallback, garbage -> null", () => {
  const dyn = "0x" + "20".padStart(64, "0") + "3".padStart(64, "0") + "535950".padEnd(64, "0");
  assert.equal(decodeAbiString(dyn), "SYP");
  const b32 = "0x" + "4d4b52".padEnd(64, "0");
  assert.equal(decodeAbiString(b32), "MKR");
  assert.equal(decodeAbiString("0x"), null);
  assert.equal(decodeAbiString("0x" + "20".padStart(64, "0") + "ff".padStart(64, "0")), null, "length past the payload is not text");
  assert.equal(decodeAbiString(undefined), null);
});

test("uint and address words", () => {
  assert.equal(decodeUint("0x" + "12".padStart(64, "0")), 18n);
  assert.equal(decodeUint("0x12"), null);
  assert.equal(wordToAddress("0x" + "1000000000000000000000000000000000000001".padStart(64, "0")), "0x1000000000000000000000000000000000000001");
  assert.equal(wordToAddress("0x" + "0".repeat(64)), null, "zero word means no implementation");
  assert.equal(normalizeAddress("0xABCDEF0000000000000000000000000000000001"), "0xabcdef0000000000000000000000000000000001");
  assert.equal(normalizeAddress("0xabc"), null);
});

test("Uniswap v4 PoolId is keccak256(abi.encode(PoolKey)) and refuses unordered keys", () => {
  const key = { currency0: "0x0000000000000000000000000000000000000000", currency1: "0x1000000000000000000000000000000000000001", fee: 3000, tickSpacing: 60, hooks: "0x0000000000000000000000000000000000000000" };
  const a = v4PoolId(key);
  assert.match(a.poolId, /^0x[0-9a-f]{64}$/);
  assert.equal(a.encoded.length, 2 + 64 * 5, "five 32-byte words");
  assert.equal(a.encoded.slice(2 + 64 * 2, 2 + 64 * 3), "bb8".padStart(64, "0"), "fee word");
  assert.equal(a.encoded.slice(2 + 64 * 3, 2 + 64 * 4), "3c".padStart(64, "0"), "tickSpacing word");
  assert.equal(v4PoolId(key).poolId, a.poolId, "deterministic");
  assert.notEqual(v4PoolId({ ...key, fee: 500 }).poolId, a.poolId, "fee is part of identity");
  assert.notEqual(v4PoolId({ ...key, hooks: "0x2000000000000000000000000000000000000002" }).poolId, a.poolId, "hook is part of identity");
  assert.throws(() => v4PoolId({ ...key, currency0: key.currency1, currency1: key.currency0 }), /currency0 < currency1/);
  assert.throws(() => v4PoolId({ ...key, tickSpacing: 0 }), /tickSpacing/);
});

test("RPC URLs are redacted before they reach an artifact", () => {
  assert.equal(redactUrl("https://user:pass@rpc.example.invalid/v1"), "https://REDACTED@rpc.example.invalid/v1");
  assert.equal(redactUrl("https://rpc.example.invalid/v3/abcdefghijklmnopqrstuvwxyz123456"), "https://rpc.example.invalid/v3/REDACTED");
  assert.equal(redactUrl("https://rpc.example.invalid/?apiKey=secret&x=1"), "https://rpc.example.invalid/?apiKey=REDACTED&x=1");
  assert.equal(redactUrl("not a url"), "REDACTED-INVALID-URL");
});
