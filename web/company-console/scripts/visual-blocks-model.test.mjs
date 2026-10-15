import assert from "node:assert/strict";
import test from "node:test";

import {
  detectVisualFence,
  detectVisualFenceInPre,
  fenceLanguageFromClassName,
} from "../app/components/console/visual/visual-fence.ts";
import { VISUAL_SPEC_LIMITS, parseVisualSpec } from "../app/components/console/visual/visual-spec.ts";
import {
  barPath,
  definedRuns,
  formatDelta,
  formatNumber,
  labelIndices,
  zeroBasedDomain,
} from "../app/components/console/visual/visual-chart-math.ts";
import {
  VISUAL_HTML_CSP,
  VISUAL_HTML_MAX_CHARS,
  buildVisualHtmlDocument,
  themeTokenCss,
} from "../app/components/console/visual/visual-html-document.ts";

const LIGHT = { scheme: "light", tokens: { background: "#ffffff", foreground: "#1b1a17" } };

// --- detector ---------------------------------------------------------------

function pre(className, text) {
  return {
    type: "element",
    tagName: "pre",
    children: [
      {
        type: "element",
        tagName: "code",
        properties: { className },
        children: [{ type: "text", value: text }],
      },
    ],
  };
}

test("the detector routes viz to the spec renderer and viz-html to the frame", () => {
  assert.deepEqual(detectVisualFenceInPre(pre(["language-viz"], "{}")), { kind: "spec", source: "{}" });
  assert.deepEqual(detectVisualFenceInPre(pre(["language-viz-html"], "<p>x</p>")), {
    kind: "html",
    source: "<p>x</p>",
  });
});

test("every other fence stays an ordinary code block", () => {
  for (const className of [["language-json"], ["language-html"], ["language-vizzy"], undefined, []]) {
    assert.equal(detectVisualFenceInPre(pre(className, "{}")), null, `className ${JSON.stringify(className)}`);
  }
  assert.equal(detectVisualFence("javascript", "1"), null);
});

test("fence language parsing accepts hast class lists and plain strings, case-insensitively", () => {
  assert.equal(fenceLanguageFromClassName(["hljs", "language-VIZ"]), "viz");
  assert.equal(fenceLanguageFromClassName("language-viz-html extra"), "viz-html");
  assert.equal(fenceLanguageFromClassName(["language-"]), null);
  assert.equal(fenceLanguageFromClassName(42), null);
});

test("a pre that is not a single code child is not a fence", () => {
  const twoChildren = pre(["language-viz"], "{}");
  twoChildren.children.push({ type: "element", tagName: "code", properties: {}, children: [] });
  assert.equal(detectVisualFenceInPre(twoChildren), null);
  assert.equal(detectVisualFenceInPre(undefined), null);
});

// --- spec catalog -------------------------------------------------------------

const VALID = {
  title: "Pipeline",
  blocks: [
    { type: "metrics", items: [{ label: "Open deals", value: 14, delta: 3, deltaLabel: "vs last week" }] },
    { type: "bar", categories: ["Q1", "Q2"], series: [{ name: "Revenue", values: [10, 12] }] },
    { type: "line", x: ["Mon", "Tue", "Wed"], series: [{ name: "Runs", values: [1, null, 3] }] },
    { type: "table", columns: ["Name", "Score"], rows: [["a", 1], ["b", null]] },
    { type: "timeline", items: [{ date: "2026-10-01", label: "Kickoff", status: "done" }] },
  ],
};

test("a spec using every block type validates and keeps its data", () => {
  const result = parseVisualSpec(JSON.stringify(VALID));
  assert.equal(result.ok, true, JSON.stringify(result));
  assert.equal(result.spec.blocks.length, 5);
  assert.equal(result.spec.blocks[1].orientation, "vertical", "bar orientation defaults to vertical");
  assert.equal(result.spec.blocks[0].items[0].goodDirection, "up", "metric goodDirection defaults to up");
  assert.deepEqual(result.spec.blocks[2].series[0].values, [1, null, 3]);
});

test("a bare block is accepted as a one-block spec", () => {
  const result = parseVisualSpec(JSON.stringify(VALID.blocks[1]));
  assert.equal(result.ok, true, JSON.stringify(result));
  assert.equal(result.spec.blocks[0].type, "bar");
});

test("errors name the JSON path and what was expected", () => {
  const result = parseVisualSpec(
    JSON.stringify({
      blocks: [
        { type: "bar", categories: ["a", "b", "c"], series: [{ name: "s", values: [1, 2] }] },
        { type: "pie", values: [1] },
        { type: "line", x: ["a", "b"], series: [{ name: "s", values: [1, "2"] }] },
      ],
    }),
  );
  assert.equal(result.ok, false);
  assert.ok(
    result.errors.includes("spec.blocks[0].series[0].values: expected 3 values (one per category), got 2"),
    result.errors.join("\n"),
  );
  assert.ok(result.errors.some((error) => error.startsWith("spec.blocks[1].type: expected one of")), result.errors.join("\n"));
  assert.ok(result.errors.includes("spec.blocks[2].series[0].values[1]: expected a finite number"), result.errors.join("\n"));
});

test("invalid JSON, unknown versions, and empty specs are refused", () => {
  assert.match(parseVisualSpec("{").errors[0], /^spec: not valid JSON/);
  assert.equal(parseVisualSpec("[]").ok, false);
  assert.ok(parseVisualSpec(JSON.stringify({ ...VALID, version: 2 })).errors.includes("spec.version: only version 1 exists"));
  assert.equal(parseVisualSpec(JSON.stringify({ blocks: [] })).ok, false);
});

test("limits bound what an agent can make the console draw", () => {
  const tooManySeries = {
    type: "bar",
    categories: ["a"],
    series: Array.from({ length: VISUAL_SPEC_LIMITS.series + 1 }, (_, index) => ({ name: `s${index}`, values: [1] })),
  };
  assert.equal(parseVisualSpec(JSON.stringify(tooManySeries)).ok, false);
  const longLabel = { type: "bar", categories: ["x".repeat(VISUAL_SPEC_LIMITS.textLength + 1)], series: [{ name: "s", values: [1] }] };
  assert.equal(parseVisualSpec(JSON.stringify(longLabel)).ok, false);
  assert.equal(parseVisualSpec(" ".repeat(VISUAL_SPEC_LIMITS.sourceBytes + 1)).ok, false);
});

test("non-finite numbers cannot reach a chart scale", () => {
  // JSON has no Infinity literal, but 1e999 parses to it.
  const result = parseVisualSpec('{"type":"bar","categories":["a"],"series":[{"name":"s","values":[1e999]}]}');
  assert.equal(result.ok, false);
});

// --- chart math ---------------------------------------------------------------

test("domains contain zero and land on round ticks", () => {
  assert.deepEqual(zeroBasedDomain([3, 17, 42]), { min: 0, max: 50, ticks: [0, 10, 20, 30, 40, 50] });
  const negative = zeroBasedDomain([-12, 5]);
  assert.ok(negative.min <= -12 && negative.max >= 5 && negative.ticks.includes(0), JSON.stringify(negative));
  assert.deepEqual(zeroBasedDomain([null, null]).ticks.slice(0, 1), [0], "all-null data still yields a scale");
  assert.ok(zeroBasedDomain([0.1, 0.3]).ticks.every((tick) => String(tick).length < 8), "no float drift in ticks");
});

test("numbers compact above ten thousand and units attach on the right side", () => {
  assert.equal(formatNumber(1284), "1,284");
  assert.equal(formatNumber(12_900), "12.9K");
  assert.equal(formatNumber(4_200_000, "$"), "$4.2M");
  assert.equal(formatNumber(12.5, "%"), "12.5%");
  assert.equal(formatNumber(3, "runs"), "3 runs");
  assert.equal(formatDelta(-4.2, "%"), "−4.2%");
  assert.equal(formatDelta(3), "+3");
});

test("label thinning keeps the first and last labels", () => {
  assert.deepEqual(labelIndices(3, 6), [0, 1, 2]);
  const thinned = labelIndices(100, 5);
  assert.equal(thinned.length, 5);
  assert.equal(thinned[0], 0);
  assert.equal(thinned.at(-1), 99);
});

test("null points split a line into separate runs", () => {
  assert.deepEqual(
    definedRuns([1, 2, null, 4]).map((run) => run.map((point) => point.index)),
    [[0, 1], [3]],
  );
});

test("bar paths round only the data end and draw nothing for zero", () => {
  const path = barPath("vertical", 200, 100, 10, 20);
  assert.match(path, /^M10,200 /, "starts square on the baseline");
  assert.match(path, /Q10,100 14,100/, "4px rounded corner at the data end");
  assert.equal(barPath("vertical", 200, 200, 10, 20), "");
});

// --- sandboxed document --------------------------------------------------------

test("the content policy is the first element of the real head, before agent markup", () => {
  const result = buildVisualHtmlDocument(
    '<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="default-src *"></head><body>hi</body></html>',
    LIGHT,
  );
  assert.equal(result.ok, true);
  const doc = result.document;
  assert.ok(doc.startsWith(`<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="${VISUAL_HTML_CSP}">`));
  assert.ok(doc.indexOf(VISUAL_HTML_CSP) < doc.indexOf("default-src *"), "agent policy comes after ours");
  assert.ok(doc.indexOf("</head><body>") < doc.indexOf("default-src *"), "agent head lands in body");
});

test("the policy forbids every network fetch and keeps inline code working", () => {
  for (const directive of [
    "default-src 'none'",
    "connect-src 'none'",
    "form-action 'none'",
    "base-uri 'none'",
    "script-src 'unsafe-inline'",
    "img-src data: blob:",
  ]) {
    assert.ok(VISUAL_HTML_CSP.includes(directive), directive);
  }
  assert.doesNotMatch(VISUAL_HTML_CSP, /https?:|\*/, "no remote source is allowed");
});

test("theme tokens cannot break out of the style element", () => {
  const css = themeTokenCss({
    scheme: "dark",
    tokens: { background: "#000", foreground: "red}</style><script>alert(1)</script>", "Bad Name": "#fff" },
  });
  assert.equal(css, ":root{color-scheme:dark;--viz-background:#000;}");
});

test("empty and oversized pages are refused", () => {
  assert.equal(buildVisualHtmlDocument("   ", LIGHT).ok, false);
  assert.equal(buildVisualHtmlDocument("x".repeat(VISUAL_HTML_MAX_CHARS + 1), LIGHT).ok, false);
});
