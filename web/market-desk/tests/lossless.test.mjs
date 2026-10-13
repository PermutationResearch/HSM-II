import assert from "node:assert/strict";
import { toBigInt, toDecimalText, scaleUnits, compareDecimalText } from "../lossless.mjs";

// The case measured on this codebase: Number rounds ...678 to ...680.
const whole = 123456789012345678n;
const units = whole * 10n ** 18n;
const scaled = scaleUnits(units, 18);
assert.equal(scaled.text, "123456789012345678", "exact text must round-trip the whole-token amount");
assert.equal(scaled.raw, units.toString());
assert.equal(scaled.exact, false, "a value beyond 2^53 must be flagged as not exactly representable by Number");
assert.notEqual(String(scaled.approx), scaled.text, "approx is lossy here, which is the point of carrying text");

// uint256 maximum with 18 decimals stays exact (acceptance test: numeric precision).
const max = 2n ** 256n - 1n;
assert.equal(toDecimalText(max, 18), "115792089237316195423570985008687907853269984665640564039457.584007913129639935");
assert.equal(toDecimalText(max, 0), max.toString());

// Fractions: trailing zeros trimmed, leading zeros kept, zero is "0".
assert.equal(toDecimalText(1500000n, 6), "1.5");
assert.equal(toDecimalText(1n, 6), "0.000001");
assert.equal(toDecimalText(0n, 18), "0");
assert.equal(toDecimalText("0x0", 18), "0");
assert.equal(toDecimalText("0x", 18), "0", "an empty hex payload is zero, not an error");

// Inputs: hex, decimal string, bigint, safe Number; reject negatives and floats.
assert.equal(toBigInt("0xff"), 255n);
assert.equal(toBigInt("255"), 255n);
assert.equal(toBigInt(255), 255n);
assert.throws(() => toBigInt(-1), /non-negative/);
assert.throws(() => toBigInt(1.5), /safe integer/);
assert.throws(() => toBigInt(2 ** 53), /safe integer/, "an unsafe Number must not be silently accepted");
assert.throws(() => toDecimalText(1n, 78), /0\.\.77/);

// Exact comparison that never touches Number.
assert.equal(compareDecimalText("123456789012345678", "123456789012345679"), -1);
assert.equal(compareDecimalText("1.5", "1.50"), 0);
assert.equal(compareDecimalText("0.000000000000000002", "0.000000000000000001"), 1);

console.log("lossless: uint256 max exact, 2^53+ flagged, hex/decimal/bigint inputs, exact comparison passed");
