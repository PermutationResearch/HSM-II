import assert from "node:assert/strict";
import test from "node:test";

import {
  AREA_COLORS,
  areaPalette,
  buildCodeTree,
  LOOSE_FILE_COLOR,
  OTHER_AREA_COLOR,
  churnColor,
  churnRatio,
  CHURN_STOPS,
  hottestFiles,
  isKnownScope,
  parentScope,
  parseCodeMapDocument,
  scopeSegments,
  scopeTotals,
  zoomTargetFor,
} from "../app/lib/code-map-model.ts";

const FILES = [
  { path: "apps/server/src/auth/Session.ts", lines: 1000, test: false, edits: 3 },
  { path: "apps/server/src/auth/Session.test.ts", lines: 700, test: true, edits: 1 },
  { path: "apps/server/src/http.ts", lines: 500, test: false, edits: 17 },
  { path: "apps/web/Chat.tsx", lines: 300, test: false, edits: 0 },
  { path: "README.ts", lines: 10, test: false, edits: 2 },
];

test("parseCodeMapDocument accepts the CLI document and rejects other shapes", () => {
  const document = parseCodeMapDocument({
    schema: "hsm.company_os.code_map.v1",
    root: "/repo",
    head: "abc",
    generatedAt: "2026-10-06T00:00:00.000Z",
    days: 60,
    totals: {},
    files: FILES,
  });
  assert.equal(document?.files.length, 5);
  assert.deepEqual(document?.totals, { files: 5, lines: 2510, testLines: 700, edits: 23 });
  assert.equal(parseCodeMapDocument({ schema: "other", files: [] }), null);
  assert.equal(
    parseCodeMapDocument({ schema: "hsm.company_os.code_map.v1", days: 60, generatedAt: "x", files: [{ path: 1 }] }),
    null,
    "a malformed file entry must reject the document",
  );
});

test("buildCodeTree rolls lines and edits up the directories in scope", () => {
  const tree = buildCodeTree(FILES, "apps/server", { includeTests: true });
  assert.equal(tree.path, "apps/server");
  assert.equal(tree.lines, 2200);
  assert.equal(tree.edits, 21);
  const src = tree.children[0];
  assert.equal(src?.path, "apps/server/src");
  assert.deepEqual(
    src?.children.map((child) => [child.path, child.lines, child.file === null]),
    [
      ["apps/server/src/auth", 1700, true],
      ["apps/server/src/http.ts", 500, false],
    ],
    "children are sorted largest first and only leaves carry a file",
  );
});

test("buildCodeTree drops tests when they are turned off", () => {
  const tree = buildCodeTree(FILES, "", { includeTests: false });
  assert.equal(tree.lines, 1810);
  assert.equal(tree.edits, 22);
});

test("scopeTotals counts only files under the scope directory, not prefix siblings", () => {
  const files = [...FILES, { path: "apps/serverless/x.ts", lines: 5, test: false, edits: 9 }];
  assert.deepEqual(scopeTotals(files, "apps/server"), { files: 3, lines: 2200, testLines: 700, edits: 21 });
});

test("scope navigation: segments, parent, zoom target, known scopes", () => {
  assert.deepEqual(scopeSegments("apps/server/src"), [
    { label: "apps", path: "apps" },
    { label: "server", path: "apps/server" },
    { label: "src", path: "apps/server/src" },
  ]);
  assert.deepEqual(scopeSegments(""), []);
  assert.equal(parentScope("apps/server"), "apps");
  assert.equal(parentScope("apps"), "");
  assert.equal(zoomTargetFor("", "apps/server/src/http.ts"), "apps");
  assert.equal(zoomTargetFor("apps", "apps/server/src/http.ts"), "apps/server");
  assert.equal(zoomTargetFor("apps/server/src", "apps/server/src/http.ts"), null);
  assert.equal(zoomTargetFor("apps/web", "apps/server/src/http.ts"), null);
  assert.equal(isKnownScope(FILES, "apps/server"), true);
  assert.equal(isKnownScope(FILES, "apps/gone"), false);
});

test("hottestFiles ranks edited files in scope and honors the tests toggle", () => {
  assert.deepEqual(
    hottestFiles(FILES, "apps", { includeTests: true, limit: 3 }).map((file) => file.path),
    ["apps/server/src/http.ts", "apps/server/src/auth/Session.ts", "apps/server/src/auth/Session.test.ts"],
  );
  assert.deepEqual(
    hottestFiles(FILES, "apps", { includeTests: false, limit: 5 }).map((file) => file.path),
    ["apps/server/src/http.ts", "apps/server/src/auth/Session.ts"],
    "unedited files never rank",
  );
});

test("churn scale runs from the coldest to the hottest stop", () => {
  assert.equal(churnRatio(0, 10), 0);
  assert.equal(churnRatio(10, 10), 1);
  assert.equal(churnRatio(5, 0), 0);
  assert.ok(churnRatio(1, 100) > 0.05, "square-root scaling keeps rarely edited files off the coldest color");
  assert.equal(churnColor(0), CHURN_STOPS[0]);
  assert.equal(churnColor(1), CHURN_STOPS[CHURN_STOPS.length - 1]);
  assert.match(churnColor(0.5), /^#[0-9a-f]{6}$/);
});

function areaFiles(count) {
  const files = Array.from({ length: count }, (_, index) => ({
    path: `area${String(index).padStart(2, "0")}/file.ts`,
    lines: 1000 - index,
    test: false,
    edits: 0,
  }));
  files.push({ path: "loose.ts", lines: 5, test: false, edits: 0 });
  return files;
}

test("areaPalette gives each area its own color and lists areas only, not loose files", () => {
  const tree = buildCodeTree(areaFiles(3), "", { includeTests: true });
  const palette = areaPalette(tree.children);
  assert.deepEqual(
    palette.legend.map((entry) => entry.name),
    ["area00", "area01", "area02"],
    "the root-level file is not an area",
  );
  assert.equal(new Set(palette.legend.map((entry) => entry.color)).size, 3);
  assert.equal(palette.colors.has("loose.ts"), false);
  assert.notEqual(LOOSE_FILE_COLOR, OTHER_AREA_COLOR);
});

test("areaPalette groups areas beyond the palette as one neutral Other entry", () => {
  const count = AREA_COLORS.length + 5;
  const tree = buildCodeTree(areaFiles(count), "", { includeTests: true });
  const palette = areaPalette(tree.children);

  const named = palette.legend.slice(0, -1);
  assert.equal(named.length, AREA_COLORS.length);
  assert.deepEqual(palette.legend.at(-1), { name: "Other", color: OTHER_AREA_COLOR });
  assert.equal(
    new Set(palette.legend.map((entry) => entry.color)).size,
    palette.legend.length,
    "every legend entry has a color no other entry shares",
  );
  assert.equal(AREA_COLORS.includes(OTHER_AREA_COLOR), false, "Other must not reuse a palette color");

  const overflowAreas = tree.children.slice(AREA_COLORS.length).filter((child) => child.file === null);
  assert.equal(overflowAreas.length, 5);
  for (const area of overflowAreas) assert.equal(palette.colors.get(area.path), OTHER_AREA_COLOR, area.path);
  const first = tree.children.find((child) => child.file === null);
  assert.equal(palette.colors.get(first.path), AREA_COLORS[0]);
});

test("areaPalette has no Other entry when every area fits the palette", () => {
  const tree = buildCodeTree(areaFiles(AREA_COLORS.length), "", { includeTests: true });
  const palette = areaPalette(tree.children);
  assert.equal(palette.legend.some((entry) => entry.name === "Other"), false);
  assert.equal(palette.legend.length, AREA_COLORS.length);
});
