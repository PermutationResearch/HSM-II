// The Beads Viewer graph export caps nodes and edges at MAX_GRAPH_EXPORT_ITEMS.
// A cap is fine; a silent cap is not -- a capped graph that renders as a
// complete graph tells the reader a dependency does not exist when it was only
// dropped. These tests hold two things:
//   1. the disclosure summary itself (pure, exercised at and past the cap), and
//   2. that every export format the route advertises carries the disclosure.
// Run with:
//   node --disable-warning=ExperimentalWarning --experimental-strip-types --test scripts/beads-graph-truncation-contract.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const here = dirname(fileURLToPath(import.meta.url));
const routePath = join(here, "..", "app", "api", "beads-viewer", "route.ts");
const routeSource = readFileSync(routePath, "utf8");

const { GRAPH_EXPORT_ITEM_LIMIT, summarizeGraphTruncation, graphTruncationNotice } = await import(
  "../app/lib/beads-graph-truncation.ts"
);

const counts = (over = {}) => ({
  nodesShown: 0,
  edgesShown: 0,
  omittedNodes: 0,
  omittedEdges: 0,
  totalsExact: true,
  ...over,
});

test("a projection under the cap reports exact totals and no notice", () => {
  const truncation = summarizeGraphTruncation(counts({ nodesShown: 58, edgesShown: 71 }));
  assert.equal(truncation.truncated, false, "nothing was dropped");
  assert.equal(truncation.nodes_total, 58, "total equals shown when nothing dropped");
  assert.equal(truncation.edges_total, 71);
  assert.equal(truncation.totals_exact, true);
  assert.equal(graphTruncationNotice(truncation), null, "no banner when the cap never fired");
});

test("a capped projection names the denominator", () => {
  const truncation = summarizeGraphTruncation(
    counts({ nodesShown: 500, edgesShown: 500, omittedNodes: 412, omittedEdges: 543 }),
  );
  assert.equal(truncation.truncated, true);
  assert.equal(truncation.nodes_total, 912, "shown + omitted is the real node count");
  assert.equal(truncation.edges_total, 1043);
  assert.equal(
    graphTruncationNotice(truncation),
    "Showing 500 of 912 nodes and 500 of 1,043 edges - export capped at 500 items per list.",
    "the notice states both denominators",
  );
});

test("a lower-bound total says so instead of overstating precision", () => {
  const truncation = summarizeGraphTruncation(
    counts({ nodesShown: 500, edgesShown: 12, omittedNodes: 30, totalsExact: false }),
  );
  assert.equal(truncation.totals_exact, false);
  const notice = graphTruncationNotice(truncation);
  assert.match(notice, /at least 530 nodes/, "an inexact total is hedged, not asserted");
  assert.match(notice, /lower bound/, "the notice explains why the total is hedged");
  assert.doesNotMatch(notice, /edges/, "edges were not capped, so the notice does not claim they were");
});

test("totals are exact whenever nothing was dropped, whatever traversal reported", () => {
  const truncation = summarizeGraphTruncation(counts({ nodesShown: 3, edgesShown: 2, totalsExact: false }));
  assert.equal(truncation.totals_exact, true, "a complete projection can always report exact totals");
});

test("the cap the route applies is the cap the notice reports", () => {
  assert.equal(GRAPH_EXPORT_ITEM_LIMIT, 500);
  assert.match(
    routeSource,
    /const MAX_GRAPH_EXPORT_ITEMS = GRAPH_EXPORT_ITEM_LIMIT;/,
    "route must not fork its own cap value away from the disclosed one",
  );
});

// --- every advertised format discloses -----------------------------------

// svg is produced by `bv` itself (bvGraphExport), not from this projection, so
// it has no truncation state to report. Every other format flows through one of
// these and must carry the disclosure.
const RENDERER_BY_FORMAT = {
  json: "buildGraphStats",
  stats: "buildGraphStats",
  dot: "renderGraphDot",
  csv: "renderGraphCsv",
  mermaid: "renderGraphMermaid",
  neo4j: "renderNeo4jGraphJson",
  html: "renderD3StandaloneGraphHtml",
  "d3-html": "renderD3StandaloneGraphHtml",
};
const FORMATS_WITHOUT_PROJECTION = ["svg"];

function functionBody(source, name) {
  const start = source.indexOf(`function ${name}(`);
  assert.notEqual(start, -1, `${name} not found in route source`);
  // Skip the parameter list first: a `= {}` default would otherwise read as the body.
  let parens = 0;
  let afterParams = -1;
  for (let i = source.indexOf("(", start); i < source.length; i += 1) {
    if (source[i] === "(") parens += 1;
    else if (source[i] === ")") {
      parens -= 1;
      if (parens === 0) {
        afterParams = i;
        break;
      }
    }
  }
  assert.notEqual(afterParams, -1, `unbalanced parameter list reading ${name}`);
  const open = source.indexOf("{", afterParams);
  let depth = 0;
  for (let i = open; i < source.length; i += 1) {
    if (source[i] === "{") depth += 1;
    else if (source[i] === "}") {
      depth -= 1;
      if (depth === 0) return source.slice(open, i + 1);
    }
  }
  throw new Error(`unbalanced braces reading ${name}`);
}

test("the advertised format list matches the formats this test covers", () => {
  const declared = routeSource.match(/export_formats: \[([^\]]+)\]/);
  assert.ok(declared, "buildGraphStats must advertise export_formats");
  const formats = declared[1].match(/"([^"]+)"/g).map((quoted) => quoted.slice(1, -1));
  const covered = [...Object.keys(RENDERER_BY_FORMAT), ...FORMATS_WITHOUT_PROJECTION];
  assert.deepEqual(
    [...formats].sort(),
    [...covered].sort(),
    "a new export format must be routed to a disclosing renderer here before it ships",
  );
});

for (const [format, renderer] of Object.entries(RENDERER_BY_FORMAT)) {
  test(`format=${format} discloses the cap via ${renderer}`, () => {
    assert.match(
      functionBody(routeSource, renderer),
      /truncation/i,
      `${renderer} must carry the truncation disclosure`,
    );
  });
}

test("the projection type forces every construction site to report truncation", () => {
  assert.match(
    routeSource,
    /type GraphProjection = \{[^}]*truncation: GraphTruncation;/s,
    "truncation must be a required field, so a new projection path cannot omit it",
  );
});

test("the cap counts what it drops instead of discarding it silently", () => {
  const addNode = functionBody(routeSource, "addNode");
  assert.match(addNode, /omittedNodeIds\.add\(id\)/, "a refused node id is recorded");
  assert.match(addNode, /if \(!acc\.nodes\.has\(id\)\)/, "an already-shown id is not counted as dropped");
  assert.match(functionBody(routeSource, "addEdge"), /omittedEdges \+= 1/, "a refused edge is counted");
});
