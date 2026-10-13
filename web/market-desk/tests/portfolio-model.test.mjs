import assert from "node:assert/strict";
import { test } from "node:test";
import { evaluatePortfolio } from "../portfolio-model.mjs";

const holding = (overrides = {}) => ({ token: `0x${"a".repeat(40)}`, symbol: "AAA", name: "Example A", sector: "Technology", currentWeight: 0, targetWeight: 0, shockPct: 0, ...overrides });
const model = (overrides = {}) => ({ schema: "portfolio/v1", name: "Model", capital: 10000, positions: [], limits: { positionPct: 30, sectorPct: 50 }, scenario: { marketShockPct: 0, sector: "", sectorShockPct: 0 }, ...overrides });
const near = (actual, expected, message) => assert.ok(Math.abs(actual - expected) < 1e-8, `${message}: expected ${expected}, got ${actual}`);

test("empty portfolio remains entirely in cash through rebalance and shocks", () => {
  const result = evaluatePortfolio(model({ scenario: { marketShockPct: -50, sector: "Technology", sectorShockPct: -20 } }));
  assert.equal(result.valid, true);
  assert.equal(result.currentCashPct, 100);
  assert.equal(result.targetCashPct, 100);
  assert.deepEqual(result.rebalance, { buysUsd: 0, sellsUsd: 0, cashDeltaUsd: 0, turnoverPct: 0 });
  assert.deepEqual(result.scenario, { returnPct: 0, pnlUsd: 0, endingValue: 10000 });
  assert.equal(result.concentration.hhi, 0);
  assert.equal(result.concentration.effectivePositions, 0);
});

test("target scenarios and current-to-target rebalance agree with a hand-calculated example", () => {
  const input = model({ positions: [holding({ currentWeight: 20, targetWeight: 40, shockPct: -10 }),
    holding({ token: `0x${"b".repeat(40)}`, symbol: "BBB", sector: "Healthcare", currentWeight: 40, targetWeight: 20, shockPct: 5 })],
    scenario: { marketShockPct: -10, sector: "Technology", sectorShockPct: -20 } });
  const snapshot = structuredClone(input);
  const result = evaluatePortfolio(input);
  assert.equal(result.valid, true);
  assert.deepEqual(input, snapshot, "evaluation does not mutate the editable model");
  assert.equal(result.currentCashPct, 40);
  assert.equal(result.targetCashPct, 40);
  assert.equal(result.positions[0].currentUsd, 2000);
  assert.equal(result.positions[0].targetUsd, 4000);
  assert.equal(result.positions[0].deltaPct, 20);
  assert.equal(result.positions[0].scenarioShockPct, -40);
  assert.equal(result.positions[0].scenarioContributionPct, -16);
  assert.equal(result.positions[0].scenarioPnlUsd, -1600);
  assert.equal(result.positions[1].scenarioContributionPct, -1);
  assert.deepEqual(result.rebalance, { buysUsd: 2000, sellsUsd: 2000, cashDeltaUsd: 0, turnoverPct: 20 });
  near(result.scenario.returnPct, -17, "scenario return includes both holdings");
  near(result.scenario.pnlUsd, -1700, "scenario loss scales to capital");
  near(result.scenario.endingValue, 8300, "cash stays unchanged");
});

test("turnover includes funding buys from cash and returning sells to cash", () => {
  const buy = evaluatePortfolio(model({ positions: [holding({ targetWeight: 60 })] }));
  assert.equal(buy.rebalance.turnoverPct, 60, "buying from cash is not half-counted");
  assert.equal(buy.rebalance.cashDeltaUsd, -6000);
  const sell = evaluatePortfolio(model({ positions: [holding({ currentWeight: 60 })] }));
  assert.equal(sell.rebalance.turnoverPct, 60, "selling into cash is not half-counted");
  assert.equal(sell.rebalance.cashDeltaUsd, 6000);
});

test("concentration reports total-capital exposure and cash-excluded diversification", () => {
  const result = evaluatePortfolio(model({ positions: [holding({ targetWeight: 40 }),
    holding({ token: `0x${"b".repeat(40)}`, symbol: "BBB", targetWeight: 20 }),
    holding({ token: `0x${"c".repeat(40)}`, symbol: "CCC", sector: "", targetWeight: 10 })] }));
  assert.equal(result.concentration.largestPct, 40);
  assert.equal(result.concentration.top5Pct, 70);
  near(result.concentration.hhi, 10000 * 21 / 49, "HHI excludes 30% cash");
  near(result.concentration.effectivePositions, 49 / 21, "effective stock count");
  assert.deepEqual(result.concentration.sectors, [{ sector: "Technology", weightPct: 60 }, { sector: "Unclassified", weightPct: 10 }]);
  assert.deepEqual(result.concentration.breaches, [
    { kind: "position", label: "AAA", weightPct: 40, limitPct: 30 },
    { kind: "sector", label: "Technology", weightPct: 60, limitPct: 50 },
  ]);
});

test("zero weights, zero limits, exact limits, and full loss are valid", () => {
  const zero = evaluatePortfolio(model({ positions: [holding()], limits: { positionPct: 0, sectorPct: 0 } }));
  assert.equal(zero.valid, true);
  assert.deepEqual(zero.concentration.breaches, []);
  const loss = evaluatePortfolio(model({ positions: [holding({ targetWeight: 100, shockPct: -100 })], limits: { positionPct: 100, sectorPct: 100 } }));
  assert.equal(loss.valid, true);
  assert.equal(loss.scenario.endingValue, 0);
  assert.deepEqual(loss.concentration.breaches, []);
  assert.equal(evaluatePortfolio(model({ positions: [holding({ targetWeight: 50, shockPct: 100 })], scenario: { marketShockPct: 100, sector: "", sectorShockPct: 0 } })).scenario.returnPct, 100, "combined upside may exceed 100%");
});

test("invalid models return errors without calculated output", () => {
  const invalid = [null, [], {}, model({ schema: "unknown" }), model({ capital: 0 }), model({ capital: -1 }),
    ...[null, "100", NaN, Infinity].map((capital) => model({ capital })),
    model({ positions: null }), model({ positions: [null] }), model({ positions: [holding({ token: "AAPL" })] }),
    model({ positions: [holding(), holding({ token: `0x${"A".repeat(40)}` })] }),
    model({ positions: [holding({ currentWeight: 70 }), holding({ token: `0x${"b".repeat(40)}`, currentWeight: 40 })] }),
    model({ positions: [holding({ targetWeight: 70 }), holding({ token: `0x${"b".repeat(40)}`, targetWeight: 40 })] }),
    model({ limits: { positionPct: "30", sectorPct: 40 } }), model({ scenario: null }),
    model({ positions: Array.from({ length: 101 }, (_, index) => holding({ token: `0x${index.toString(16).padStart(40, "0")}` })) }),
    ...["currentWeight", "targetWeight", "shockPct"].flatMap((field) => [null, "0", NaN, Infinity, 101].map((value) => model({ positions: [holding({ [field]: value })] }))),
    model({ positions: [holding({ currentWeight: -1 })] }), model({ positions: [holding({ targetWeight: -1 })] }),
    model({ positions: [holding({ shockPct: -101 })] }),
  ];
  for (const [index, input] of invalid.entries()) {
    const result = evaluatePortfolio(input);
    assert.equal(result.valid, false, `invalid fixture ${index} must fail`);
    assert.deepEqual(Object.keys(result).sort(), ["errors", "valid"]);
    assert.ok(result.errors.length > 0);
  }
});

test("combined downside below minus 100% is rejected before displaying impossible losses", () => {
  const result = evaluatePortfolio(model({ positions: [holding({ targetWeight: 50, shockPct: -40 })],
    scenario: { marketShockPct: -40, sector: "Technology", sectorShockPct: -30 } }));
  assert.equal(result.valid, false);
  assert.match(result.errors.join(" "), /combined scenario shock/);
  assert.equal("scenario" in result, false);
});

test("rounding tolerance avoids rejecting a fully invested allocation", () => {
  const result = evaluatePortfolio(model({ positions: [holding({ targetWeight: 50 }), holding({ token: `0x${"b".repeat(40)}`, targetWeight: 50 + 1e-9 })] }));
  assert.equal(result.valid, true);
  assert.equal(result.targetCashPct, 0, "rounding noise never produces negative cash");
});

test("capital outside the supported dollar range cannot produce infinite financial results", () => {
  const result = evaluatePortfolio(model({ capital: 1e308, positions: [holding({ targetWeight: 100, shockPct: 100 })],
    scenario: { marketShockPct: 100, sector: "Technology", sectorShockPct: 100 } }));
  assert.equal(result.valid, false, "oversized capital must be rejected instead of returning infinite P&L");
  assert.match(result.errors.join(" "), /capital/i);
  assert.deepEqual(Object.keys(result).sort(), ["errors", "valid"]);
  const maximum = evaluatePortfolio(model({ capital: Number.MAX_SAFE_INTEGER, positions: [holding({ targetWeight: 100, shockPct: 100 })],
    scenario: { marketShockPct: 100, sector: "Technology", sectorShockPct: 100 } }));
  assert.equal(maximum.valid, true, "documented capital ceiling is inclusive");
  assert.ok(Number.isFinite(maximum.scenario.endingValue));
});

test("sector casing and surrounding spaces cannot split exposure or evade scenario shocks", () => {
  const result = evaluatePortfolio(model({ positions: [holding({ sector: " Technology ", targetWeight: 40 }),
    holding({ token: `0x${"b".repeat(40)}`, sector: "technology", targetWeight: 20 })],
    scenario: { marketShockPct: 0, sector: " TECHNOLOGY ", sectorShockPct: -20 } }));
  assert.equal(result.valid, true);
  assert.deepEqual(result.concentration.sectors, [{ sector: "Technology", weightPct: 60 }]);
  assert.deepEqual(result.concentration.breaches.filter((item) => item.kind === "sector"), [
    { kind: "sector", label: "Technology", weightPct: 60, limitPct: 50 },
  ]);
  assert.deepEqual(result.positions.map((position) => position.scenarioShockPct), [-20, -20]);
  assert.equal(result.scenario.returnPct, -12);
  assert.equal(result.scenario.pnlUsd, -1200);
});
