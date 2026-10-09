import test from "node:test";
import assert from "node:assert/strict";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Renderer } from "@openuidev/react-lang";
import { library } from "../library.mjs";
import { validateVisual } from "../validate.mjs";

const source = 'root = Stack([PricingCalculator("Team estimate", 8, 1, 100, 29, "USD", "Illustrative monthly price")])';
test("pricing calculator accepts bounded inputs and renders an accessible initial estimate", () => {
  validateVisual(source);
  const html = renderToStaticMarkup(React.createElement(Renderer, { response: source, library, publishObservability: false }));
  assert.match(html, /type="range"/);
  assert.match(html, /Seats/);
  assert.match(html, /232/);
  assert.match(html, /Illustrative monthly price/);
});
test("pricing calculator rejects invalid ranges, initial values, prices and currencies", () => {
  for (const args of ['8, 10, 1, 29, "USD"', '101, 1, 100, 29, "USD"', '8.5, 1, 100, 29, "USD"', '8, 1, 100, -29, "USD"', '8, 1, 100, 29, "INVALID"']) {
    assert.throws(() => validateVisual(`root = Stack([PricingCalculator("Estimate", ${args}, "Illustrative")])`));
  }
});
