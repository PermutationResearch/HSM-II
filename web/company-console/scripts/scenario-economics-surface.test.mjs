import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

const REPORT = "app/components/workspace/WorkflowEconomicsReport.tsx";
const MODEL = "app/components/workspace/scenario-economics-model.ts";
const PAGE = "app/workspace/scenarios/page.tsx";

/**
 * Rendering contract for the Scenario Lab workflow-economics surface
 * (bead hsm-scenario-lab-workflow-economics-6jr.9). The numeric behavior is
 * proven in scenario-economics-model.test.mjs; these cases pin the structural
 * guarantees the acceptance criteria place on the rendered page.
 */

test("the report renders every required economics section", () => {
  const source = read(REPORT);
  for (const section of [
    "Base economics",
    "Break-even and payback",
    "Sensitivity bands",
    "Failure thresholds",
    "Evidence and freshness",
    "Source lineage and integrity",
    "Compare with an earlier run",
  ]) {
    assert.ok(source.includes(section), `missing section: ${section}`);
  }
});

test("charts are decorative and never carry a value on their own", () => {
  const source = read(REPORT);
  // Every bar is aria-hidden and accompanied by the exact text value.
  assert.match(source, /aria-hidden="true"\s*\n\s*className="block h-2 w-24/);
  assert.match(source, /<ValueCell value=\{row\.value\} unit=\{row\.unit\} \/>/);
  // The fallback text distinguishes an unknown value from a bar that simply
  // has no scale; neither implies a measured zero.
  assert.match(source, /no bar — the value is unknown/);
  assert.match(source, /no bar — no positive same-unit scale/);
  // The bar width only ever comes from the exact-decimal helper, scaled
  // against same-unit rows only — never across ratios, seconds, and money.
  assert.match(source, /barPercent\(row\.value, valuesByUnit\.get\(unitGroupKey\(row\.unit\)\) \?\? \[\]\)/);
  assert.equal(/style=\{\{ width: `\$\{(?!percent)/.test(source), false);
  // No frontend-computed percentage is rendered as visible text; the only
  // remaining use of the percent is inside the aria-hidden bar's width style.
  assert.equal(/(?<!\$)\{percent\}%/.test(source), false);
});

test("tables are screen-reader navigable with captions and scoped headers", () => {
  const source = read(REPORT);
  const tables = source.match(/<table/g) ?? [];
  const captions = source.match(/<caption/g) ?? [];
  const columnHeaders = source.match(/scope="col"/g) ?? [];
  const rowHeaders = source.match(/scope="row"/g) ?? [];

  assert.ok(tables.length >= 5, `expected at least 5 tables, found ${tables.length}`);
  // Every table explains what it shows.
  assert.equal(captions.length, tables.length);
  assert.ok(columnHeaders.length >= tables.length);
  // Every table body row is anchored by a row header, not a bare cell.
  assert.ok(rowHeaders.length >= tables.length);
});

test("the section and its controls are labelled for assistive technology", () => {
  const source = read(REPORT);
  assert.match(source, /const headingId = useId\(\);/);
  assert.match(source, /<section aria-labelledby=\{headingId\}/);
  // The comparison control is a real labelled form control, keyboard-usable by default.
  assert.match(source, /<label htmlFor=\{`\$\{headingId\}-baseline`\}/);
  assert.match(source, /<select\s*\n\s*id=\{`\$\{headingId\}-baseline`\}/);
  // Every decorative icon is hidden from the accessibility tree.
  const icons = source.match(/<(AlertTriangle|Info|TriangleAlert|GitCompare|ListTree|Icon)\b[^>]*>/g) ?? [];
  for (const icon of icons) {
    assert.match(icon, /aria-hidden="true"/, `icon must be aria-hidden: ${icon}`);
  }
});

test("evidence state is conveyed by text and glyph, not color alone", () => {
  const source = read(REPORT);
  assert.match(source, /EVIDENCE_STATE_GLYPHS/);
  // The written label is always rendered next to the glyph.
  assert.match(source, /\{EVIDENCE_STATE_GLYPHS\[state\]\}<\/span>\s*\n\s*<span>\{label\}<\/span>/);
  const model = read(MODEL);
  for (const state of ["observed", "operator_supplied", "estimated", "derived", "unknown"]) {
    assert.ok(model.includes(`${state}:`), `missing evidence state label: ${state}`);
  }
});

test("stale, partial, and cancelled states are stated explicitly", () => {
  const source = read(REPORT);
  assert.match(source, /This report is not a complete picture\./);
  assert.match(source, /never coerced to\s+zero/);
  assert.match(source, /Oldest cited source at calculation time/);
  assert.match(source, /report\.sensitivityPartial && report\.sensitivityTermination/);
  assert.match(source, /Assumption-backed inputs/);
  assert.match(source, /refused this calculation/);
});

test("the report is hydration-safe: no clock reads during render", () => {
  const report = read(REPORT);
  const model = read(MODEL);
  // Neither the model nor the report may read the wall clock while rendering.
  assert.equal(/Date\.now\(\)/.test(report), false);
  assert.equal(/new Date\(\)/.test(report), false);
  assert.equal(/Date\.now\(\)/.test(model), false);
  assert.equal(/new Date\(\)/.test(model), false);
  // Date.parse over persisted timestamps is deterministic and allowed.
  assert.match(model, /Date\.parse\(asOf\)/);
  // The page supplies wall-clock time only after mount.
  const page = read(PAGE);
  assert.match(page, /useEffect\(\(\) => \{\s*\n\s*setNowIso\(new Date\(\)\.toISOString\(\)\);/);
  assert.match(page, /nowIso=\{nowIso\}/);
});

test("comparison is gated on rule compatibility in the model, not the view", () => {
  const model = read(MODEL);
  for (const field of [
    "Formula version",
    "Contract version",
    "Reporting currency",
    "Currency scale",
    "Workflow version",
  ]) {
    assert.ok(model.includes(field), `missing blocking field: ${field}`);
  }
  // Blocking incompatibilities return before any row is built.
  assert.match(model, /if \(blockers\.length\) return \{ comparable: false, blockers \};/);
  const report = read(REPORT);
  // The view renders rows only on the comparable branch.
  assert.match(report, /comparison\.comparable \? \(/);
  assert.match(report, /These runs cannot be compared\./);
});

test("company id is in the scenario API paths and the query keys", () => {
  const page = read(PAGE);
  assert.match(page, /queryKey: \["hsm", "company-scenarios", apiBase, companyId\]/);
  assert.match(
    page,
    /queryKey: \["hsm", "company-scenario-detail", apiBase, companyId, selectedId\]/,
  );
  const paths = page.match(/\/api\/company\/companies\/[^`"]*/g) ?? [];
  assert.ok(paths.length >= 3);
  for (const path of paths) {
    assert.match(path, /\/api\/company\/companies\/\$\{companyId\}/);
  }
});

test("the economics surface consumes no demo or Paperclip authority path", () => {
  for (const path of [REPORT, MODEL, PAGE]) {
    const source = read(path);
    assert.equal(/paperclip/i.test(source), false, `${path} must not reach a Paperclip path`);
    assert.equal(/from "@\/app\/lib\/.*demo/i.test(source), false, `${path} must not import demo data`);
    assert.equal(/mockScenario|sampleEconomics|FAKE_/.test(source), false, `${path} must not use fixtures`);
  }
});

test("the report defers to the generic proof view for non-economics runs", () => {
  const page = read(PAGE);
  // Guarded render: no economics report unless the model recognised the method.
  assert.match(page, /\{economicsReport \? \(/);
  // The read is company-scoped: no company, no economics report — and a proof
  // naming another company is refused by the model.
  assert.match(
    page,
    /companyId \? readEconomicsReport\(proof, \{ companyId \}\) : null/,
  );
  const model = read(MODEL);
  assert.match(model, /if \(str\(analysis\.method\) !== "workflow_economics"\) return null;/);
});

test("the report states its advisory-only authority", () => {
  const source = read(REPORT);
  assert.match(source, /cannot approve or\s*\n?\s*dispatch work/);
  assert.match(source, /Advisory analytics only/);
});
