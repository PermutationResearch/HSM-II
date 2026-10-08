// The ```viz catalog: the only shapes an agent's JSON spec may take.
//
// The spec is untrusted model output. It is parsed, checked against this
// catalog, and bounded before any component sees it; nothing in it is ever
// evaluated or used as markup. Labels reach the DOM as React text children.
//
// The checker is hand-written (the console has no schema library) and
// returns every problem with a JSON path, so an agent that gets it wrong can
// see exactly what to fix.
//
// This file stays `.ts` with no JSX so `node --test` can load it through
// `--experimental-strip-types`.

import {
  isJsonNumber,
  isJsonObject,
  isJsonString,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";

export const VISUAL_SPEC_LIMITS = {
  sourceBytes: 200_000,
  blocks: 12,
  metrics: 6,
  series: 8,
  categories: 40,
  points: 500,
  columns: 12,
  rows: 200,
  timelineItems: 40,
  textLength: 240,
} as const;

export type VisualCell = string | number | null;

export type VisualMetric = {
  label: string;
  value: string | number;
  unit?: string;
  /** Signed change against a named period, e.g. +4.2. */
  delta?: number;
  deltaLabel?: string;
  /** Which direction of `delta` is good news. Defaults to "up". */
  goodDirection?: "up" | "down";
};

export type VisualSeries = { name: string; values: (number | null)[] };

export type VisualTimelineStatus = "done" | "active" | "pending" | "blocked";

export type VisualTimelineItem = { date: string; label: string; detail?: string; status?: VisualTimelineStatus };

export type VisualBlock =
  | { type: "metrics"; title?: string; items: VisualMetric[] }
  | {
      type: "bar";
      title?: string;
      unit?: string;
      orientation: "vertical" | "horizontal";
      categories: string[];
      series: VisualSeries[];
    }
  | { type: "line"; title?: string; unit?: string; x: (string | number)[]; series: VisualSeries[] }
  | { type: "table"; title?: string; columns: string[]; rows: VisualCell[][] }
  | { type: "timeline"; title?: string; items: VisualTimelineItem[] };

export type VisualSpec = { title?: string; caption?: string; blocks: VisualBlock[] };

export type VisualSpecResult = { ok: true; spec: VisualSpec } | { ok: false; errors: string[] };

const BLOCK_TYPES = ["metrics", "bar", "line", "table", "timeline"] as const;
const TIMELINE_STATUSES: readonly VisualTimelineStatus[] = ["done", "active", "pending", "blocked"];

type Field = JsonValue | undefined;

/** Own keys only: a JSON object still inherits `constructor` and friends. */
function field(record: JsonObject, key: string): Field {
  return Object.hasOwn(record, key) ? record[key] : undefined;
}

function isPresent<T>(value: T | undefined): value is T {
  return value !== undefined;
}

class Checker {
  readonly errors: string[] = [];

  fail(path: string, message: string): undefined {
    this.errors.push(`${path}: ${message}`);
    return undefined;
  }

  text(value: Field, path: string, { optional = false } = {}): string | undefined {
    if (value === undefined && optional) return undefined;
    if (value === undefined || !isJsonString(value) || value.trim() === "") {
      return this.fail(path, "expected a non-empty string");
    }
    if (value.length > VISUAL_SPEC_LIMITS.textLength) {
      return this.fail(path, `at most ${VISUAL_SPEC_LIMITS.textLength} characters`);
    }
    return value;
  }

  finite(value: Field, path: string, { optional = false } = {}): number | undefined {
    if (value === undefined && optional) return undefined;
    if (value === undefined || !isJsonNumber(value) || !Number.isFinite(value)) {
      return this.fail(path, "expected a finite number");
    }
    return value;
  }

  /** A number or a non-empty string, as metric values and line x values allow. */
  label(value: Field, path: string): string | number | undefined {
    if (value !== undefined && isJsonNumber(value)) return this.finite(value, path);
    return this.text(value, path);
  }

  list(value: Field, path: string, min: number, max: number): JsonValue[] | undefined {
    if (!Array.isArray(value)) return this.fail(path, "expected an array");
    if (value.length < min || value.length > max) {
      return this.fail(path, `expected ${min}–${max} entries, got ${value.length}`);
    }
    return value;
  }

  oneOf<T extends string>(value: Field, path: string, allowed: readonly T[], fallback?: T): T | undefined {
    if (value === undefined && fallback !== undefined) return fallback;
    const match = allowed.find((entry) => entry === value);
    if (match === undefined) return this.fail(path, `expected one of ${allowed.map((a) => `"${a}"`).join(", ")}`);
    return match;
  }

  record(value: Field, path: string): JsonObject | undefined {
    if (value === undefined || !isJsonObject(value)) return this.fail(path, "expected an object");
    return value;
  }

  /** Every entry must pass `check`; returns the checked list only when all did. */
  each<T>(entries: readonly JsonValue[], path: string, check: (entry: JsonValue, at: string) => T | undefined): T[] | undefined {
    const checked = entries.map((entry, index) => check(entry, `${path}[${index}]`)).filter(isPresent);
    return checked.length === entries.length ? checked : undefined;
  }

  series(value: Field, path: string, length: number, lengthName: string): VisualSeries[] | undefined {
    const entries = this.list(value, path, 1, VISUAL_SPEC_LIMITS.series);
    if (!entries) return undefined;
    return this.each(entries, path, (entry, at) => {
      const record = this.record(entry, at);
      if (!record) return undefined;
      const name = this.text(field(record, "name"), `${at}.name`);
      const values = field(record, "values");
      if (!Array.isArray(values)) return this.fail(`${at}.values`, "expected an array");
      if (values.length !== length) {
        return this.fail(`${at}.values`, `expected ${length} values (one per ${lengthName}), got ${values.length}`);
      }
      const numbers = this.each(values, `${at}.values`, (item, itemAt): number | null | undefined =>
        item === null ? null : this.finite(item, itemAt),
      );
      return name !== undefined && numbers ? { name, values: numbers } : undefined;
    });
  }
}

function checkMetrics(c: Checker, block: JsonObject, path: string, title?: string): VisualBlock | undefined {
  const entries = c.list(field(block, "items"), `${path}.items`, 1, VISUAL_SPEC_LIMITS.metrics);
  if (!entries) return undefined;
  const items = c.each(entries, `${path}.items`, (entry, at): VisualMetric | undefined => {
    const record = c.record(entry, at);
    if (!record) return undefined;
    const label = c.text(field(record, "label"), `${at}.label`);
    const value = c.label(field(record, "value"), `${at}.value`);
    const unit = c.text(field(record, "unit"), `${at}.unit`, { optional: true });
    const delta = c.finite(field(record, "delta"), `${at}.delta`, { optional: true });
    const deltaLabel = c.text(field(record, "deltaLabel"), `${at}.deltaLabel`, { optional: true });
    const goodDirection = c.oneOf(field(record, "goodDirection"), `${at}.goodDirection`, ["up", "down"], "up");
    if (label === undefined || value === undefined || goodDirection === undefined) return undefined;
    return { label, value, unit, delta, deltaLabel, goodDirection };
  });
  return items ? { type: "metrics", title, items } : undefined;
}

function checkBar(c: Checker, block: JsonObject, path: string, title?: string): VisualBlock | undefined {
  const orientation = c.oneOf(field(block, "orientation"), `${path}.orientation`, ["vertical", "horizontal"], "vertical");
  const unit = c.text(field(block, "unit"), `${path}.unit`, { optional: true });
  const rawCategories = c.list(field(block, "categories"), `${path}.categories`, 1, VISUAL_SPEC_LIMITS.categories);
  if (!rawCategories || orientation === undefined) return undefined;
  const categories = c.each(rawCategories, `${path}.categories`, (entry, at) => c.text(entry, at));
  const series = c.series(field(block, "series"), `${path}.series`, rawCategories.length, "category");
  return categories && series ? { type: "bar", title, unit, orientation, categories, series } : undefined;
}

function checkLine(c: Checker, block: JsonObject, path: string, title?: string): VisualBlock | undefined {
  const unit = c.text(field(block, "unit"), `${path}.unit`, { optional: true });
  const rawX = c.list(field(block, "x"), `${path}.x`, 2, VISUAL_SPEC_LIMITS.points);
  if (!rawX) return undefined;
  const x = c.each(rawX, `${path}.x`, (entry, at) => c.label(entry, at));
  const series = c.series(field(block, "series"), `${path}.series`, rawX.length, "x value");
  return x && series ? { type: "line", title, unit, x, series } : undefined;
}

function checkTable(c: Checker, block: JsonObject, path: string, title?: string): VisualBlock | undefined {
  const rawColumns = c.list(field(block, "columns"), `${path}.columns`, 1, VISUAL_SPEC_LIMITS.columns);
  const rawRows = c.list(field(block, "rows"), `${path}.rows`, 0, VISUAL_SPEC_LIMITS.rows);
  if (!rawColumns || !rawRows) return undefined;
  const columns = c.each(rawColumns, `${path}.columns`, (entry, at) => c.text(entry, at));
  const rows = c.each(rawRows, `${path}.rows`, (row, at) => {
    const cells = c.list(row, at, rawColumns.length, rawColumns.length);
    if (!cells) return undefined;
    return c.each(cells, at, (cell, cellAt): VisualCell | undefined =>
      cell === null || isJsonString(cell) ? cell : c.finite(cell, cellAt),
    );
  });
  return columns && rows ? { type: "table", title, columns, rows } : undefined;
}

function checkTimeline(c: Checker, block: JsonObject, path: string, title?: string): VisualBlock | undefined {
  const entries = c.list(field(block, "items"), `${path}.items`, 1, VISUAL_SPEC_LIMITS.timelineItems);
  if (!entries) return undefined;
  const items = c.each(entries, `${path}.items`, (entry, at): VisualTimelineItem | undefined => {
    const record = c.record(entry, at);
    if (!record) return undefined;
    const date = c.text(field(record, "date"), `${at}.date`);
    const label = c.text(field(record, "label"), `${at}.label`);
    const detail = c.text(field(record, "detail"), `${at}.detail`, { optional: true });
    const rawStatus = field(record, "status");
    const status = rawStatus === undefined ? undefined : c.oneOf(rawStatus, `${at}.status`, TIMELINE_STATUSES);
    if (date === undefined || label === undefined || (rawStatus !== undefined && status === undefined)) return undefined;
    return { date, label, detail, status };
  });
  return items ? { type: "timeline", title, items } : undefined;
}

function checkBlock(c: Checker, value: JsonValue, path: string): VisualBlock | undefined {
  const block = c.record(value, path);
  if (!block) return undefined;
  const type = c.oneOf(field(block, "type"), `${path}.type`, BLOCK_TYPES);
  const title = c.text(field(block, "title"), `${path}.title`, { optional: true });
  switch (type) {
    case "metrics":
      return checkMetrics(c, block, path, title);
    case "bar":
      return checkBar(c, block, path, title);
    case "line":
      return checkLine(c, block, path, title);
    case "table":
      return checkTable(c, block, path, title);
    case "timeline":
      return checkTimeline(c, block, path, title);
    default:
      return undefined;
  }
}

function decodeJson(source: string): { ok: true; value: JsonValue } | { ok: false; error: string } {
  try {
    // JSON.parse yields only JSON values (1e999 decodes to Infinity, which the
    // finite-number check rejects).
    const value: JsonValue = JSON.parse(source);
    return { ok: true, value };
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : "parse error" };
  }
}

export function parseVisualSpec(source: string): VisualSpecResult {
  if (source.length > VISUAL_SPEC_LIMITS.sourceBytes) {
    return { ok: false, errors: [`spec: larger than ${VISUAL_SPEC_LIMITS.sourceBytes} characters`] };
  }
  const decoded = decodeJson(source);
  if (!decoded.ok) return { ok: false, errors: [`spec: not valid JSON (${decoded.error})`] };
  const c = new Checker();
  const root = c.record(decoded.value, "spec");
  if (!root) return { ok: false, errors: c.errors };
  // A bare block is accepted as a one-block spec; models often skip the wrapper.
  const bareBlock = field(root, "type") !== undefined && field(root, "blocks") === undefined;
  const document: JsonObject = bareBlock ? { blocks: [root] } : root;
  const version = field(document, "version");
  if (version !== undefined && version !== 1) c.fail("spec.version", "only version 1 exists");
  const title = c.text(field(document, "title"), "spec.title", { optional: true });
  const caption = c.text(field(document, "caption"), "spec.caption", { optional: true });
  const rawBlocks = c.list(field(document, "blocks"), "spec.blocks", 1, VISUAL_SPEC_LIMITS.blocks) ?? [];
  const blocks = c.each(rawBlocks, "spec.blocks", (block, at) => checkBlock(c, block, at));
  if (c.errors.length > 0 || !blocks) return { ok: false, errors: c.errors };
  return { ok: true, spec: { title, caption, blocks } };
}
