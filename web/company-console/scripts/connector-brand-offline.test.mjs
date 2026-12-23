import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ConnectorBrandMark } from "../app/components/workspace/ConnectorBrandMark.tsx";
import { EXECUTOR_CATALOG } from "../app/lib/executor-catalog.ts";

test("every connector renders a mark without contacting a logo service", () => {
  assert.ok(EXECUTOR_CATALOG.length > 0);
  for (const entry of EXECUTOR_CATALOG) {
    const markup = renderToStaticMarkup(React.createElement(ConnectorBrandMark, entry));
    assert.doesNotMatch(markup, /<(img|image)\b|url\s*\(/i, entry.id);
    assert.match(markup, /<svg\b|>[A-Z0-9]{1,2}<\//, entry.id);
  }
});
