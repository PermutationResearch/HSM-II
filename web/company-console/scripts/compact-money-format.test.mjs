import assert from "node:assert/strict";
import test from "node:test";

import { formatCompactUsd } from "../app/lib/utils.ts";

test("formatCompactUsd matches the Marina leaderboard compact money format", () => {
  assert.equal(formatCompactUsd(4_540_000), "$4.54M");
  assert.equal(formatCompactUsd(890_320), "$890.32K");
  assert.equal(formatCompactUsd(23_110), "$23.11K");
  assert.equal(formatCompactUsd(1_000_000), "$1M", "whole units drop the trailing .00");
  assert.equal(formatCompactUsd(2_500_000_000), "$2.5B");
});

test("formatCompactUsd keeps cents below one thousand and precision below one dollar", () => {
  assert.equal(formatCompactUsd(12.5), "$12.50");
  assert.equal(formatCompactUsd(999.99), "$999.99");
  assert.equal(formatCompactUsd(0.0123), "$0.0123", "agent spend is often sub-dollar");
  assert.equal(formatCompactUsd(0.5), "$0.50");
  assert.equal(formatCompactUsd(0), "$0.00");
  assert.equal(formatCompactUsd(0.00001), "<$0.0001");
});

test("formatCompactUsd promotes values that round up to the next unit", () => {
  assert.equal(formatCompactUsd(999_999), "$1M", "999.999K must not render as $1000K");
  assert.equal(formatCompactUsd(999.996), "$1K", "$999.996 must not render as $1,000.00");
});

test("formatCompactUsd signs negatives and renders unknown values as an em dash", () => {
  assert.equal(formatCompactUsd(-4_540_000), "-$4.54M");
  assert.equal(formatCompactUsd(-12.5), "-$12.50");
  assert.equal(formatCompactUsd(Number.NaN), "—");
  assert.equal(formatCompactUsd(Number.POSITIVE_INFINITY), "—");
});
