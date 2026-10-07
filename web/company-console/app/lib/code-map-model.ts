// Pure model for the code map surface: the document `company-os map --json`
// prints, the directory tree the treemap lays out, scope navigation, and the
// churn color scale. No React and no layout here, so it runs under node --test.

import { isBooleanValue, isNumberValue, isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";

export type CodeMapFile = { path: string; lines: number; test: boolean; edits: number };

export type CodeMapTotals = { files: number; lines: number; testLines: number; edits: number };

export type CodeMapDocument = {
  schema: "hsm.company_os.code_map.v1";
  root: string;
  head: string | null;
  generatedAt: string;
  days: number;
  totals: CodeMapTotals;
  files: CodeMapFile[];
};

export type CodeMapNode = {
  name: string;
  /** Repository-relative path; "" for the repository root. */
  path: string;
  lines: number;
  edits: number;
  children: CodeMapNode[];
  /** Set on leaves only. */
  file: CodeMapFile | null;
};

export type ScopeSegment = { label: string; path: string };

function parseFile(value: JsonValue): CodeMapFile | null {
  if (!isRecordValue(value)) return null;
  const { path, lines, test, edits } = value;
  if (!isStringValue(path) || !isNumberValue(lines) || !isBooleanValue(test) || !isNumberValue(edits)) return null;
  return { path, lines, test, edits };
}

/** Validates a response body; returns null when it is not a code map. */
export function parseCodeMapDocument(value: JsonValue): CodeMapDocument | null {
  if (!isRecordValue(value) || value.schema !== "hsm.company_os.code_map.v1") return null;
  const { root, head, generatedAt, days, files: rawFiles } = value;
  if (!isNumberValue(days) || !isStringValue(generatedAt) || !Array.isArray(rawFiles)) return null;
  const files: CodeMapFile[] = [];
  for (const raw of rawFiles) {
    const file = parseFile(raw);
    if (!file) return null;
    files.push(file);
  }
  return {
    schema: "hsm.company_os.code_map.v1",
    root: isStringValue(root) ? root : "",
    head: isStringValue(head) ? head : null,
    generatedAt,
    days,
    totals: scopeTotals(files, ""),
    files,
  };
}

function inScope(path: string, scopePath: string): boolean {
  return scopePath === "" || path.startsWith(`${scopePath}/`);
}

export function scopeTotals(files: readonly CodeMapFile[], scopePath: string): CodeMapTotals {
  const totals: CodeMapTotals = { files: 0, lines: 0, testLines: 0, edits: 0 };
  for (const file of files) {
    if (!inScope(file.path, scopePath)) continue;
    totals.files += 1;
    totals.lines += file.lines;
    totals.edits += file.edits;
    if (file.test) totals.testLines += file.lines;
  }
  return totals;
}

/**
 * Builds the directory tree under `scopePath`. Directories roll up lines and
 * edits; children are sorted largest first so the treemap is stable.
 */
export function buildCodeTree(
  files: readonly CodeMapFile[],
  scopePath: string,
  options: { includeTests: boolean },
): CodeMapNode {
  const root: CodeMapNode = {
    name: scopePath.split("/").pop() || "root",
    path: scopePath,
    lines: 0,
    edits: 0,
    children: [],
    file: null,
  };
  const directories = new Map<string, CodeMapNode>([[scopePath, root]]);
  const prefixLength = scopePath === "" ? 0 : scopePath.length + 1;

  for (const file of files) {
    if (!inScope(file.path, scopePath) || (!options.includeTests && file.test)) continue;
    const segments = file.path.slice(prefixLength).split("/");
    let parent = root;
    let path = scopePath;
    for (const segment of segments.slice(0, -1)) {
      path = path === "" ? segment : `${path}/${segment}`;
      let directory = directories.get(path);
      if (!directory) {
        directory = { name: segment, path, lines: 0, edits: 0, children: [], file: null };
        directories.set(path, directory);
        parent.children.push(directory);
      }
      parent = directory;
    }
    parent.children.push({
      name: segments[segments.length - 1] ?? file.path,
      path: file.path,
      lines: file.lines,
      edits: file.edits,
      children: [],
      file,
    });
  }

  const rollUp = (node: CodeMapNode): void => {
    if (node.file) return;
    node.lines = 0;
    node.edits = 0;
    for (const child of node.children) {
      rollUp(child);
      node.lines += child.lines;
      node.edits += child.edits;
    }
    node.children.sort((a, b) => b.lines - a.lines || a.name.localeCompare(b.name));
  };
  rollUp(root);
  return root;
}

export function scopeSegments(scopePath: string): ScopeSegment[] {
  if (scopePath === "") return [];
  const parts = scopePath.split("/");
  return parts.map((label, index) => ({ label, path: parts.slice(0, index + 1).join("/") }));
}

export function parentScope(scopePath: string): string {
  const cut = scopePath.lastIndexOf("/");
  return cut === -1 ? "" : scopePath.slice(0, cut);
}

/**
 * The directory one level below `scopePath` that contains `filePath`, which is
 * where clicking that file zooms to. Null when the file sits directly in scope.
 */
export function zoomTargetFor(scopePath: string, filePath: string): string | null {
  if (!inScope(filePath, scopePath)) return null;
  const rest = filePath.slice(scopePath === "" ? 0 : scopePath.length + 1);
  const cut = rest.indexOf("/");
  if (cut === -1) return null;
  const child = rest.slice(0, cut);
  return scopePath === "" ? child : `${scopePath}/${child}`;
}

/** Whether `scopePath` names a directory that holds at least one file. */
export function isKnownScope(files: readonly CodeMapFile[], scopePath: string): boolean {
  return scopePath === "" || files.some((file) => file.path.startsWith(`${scopePath}/`));
}

export function hottestFiles(
  files: readonly CodeMapFile[],
  scopePath: string,
  options: { includeTests: boolean; limit: number },
): CodeMapFile[] {
  return files
    .filter((file) => file.edits > 0 && inScope(file.path, scopePath) && (options.includeTests || !file.test))
    .sort((a, b) => b.edits - a.edits || b.lines - a.lines || a.path.localeCompare(b.path))
    .slice(0, options.limit);
}

export function maxEdits(files: readonly CodeMapFile[]): number {
  let max = 0;
  for (const file of files) if (file.edits > max) max = file.edits;
  return max;
}

// Navy (untouched) through teal and green to yellow, orange, and red (hottest).
export const CHURN_STOPS = ["#23364f", "#2a7f8f", "#5fae7a", "#e8c547", "#f0923a", "#e8425a"] as const;

/**
 * Position of `edits` on the churn scale, 0..1. Square-root scaled so the few
 * hottest files do not flatten every other file to the coldest color.
 */
export function churnRatio(edits: number, max: number): number {
  if (max <= 0 || edits <= 0) return 0;
  return Math.min(1, Math.sqrt(edits / max));
}

function channel(hex: string, offset: number): number {
  return Number.parseInt(hex.slice(offset, offset + 2), 16);
}

export function churnColor(ratio: number): string {
  const clamped = Math.min(1, Math.max(0, ratio));
  const scaled = clamped * (CHURN_STOPS.length - 1);
  const index = Math.min(CHURN_STOPS.length - 2, Math.floor(scaled));
  const from = CHURN_STOPS[index];
  const to = CHURN_STOPS[index + 1];
  const t = scaled - index;
  const mix = (offset: number) =>
    Math.round(channel(from, offset) + (channel(to, offset) - channel(from, offset)) * t)
      .toString(16)
      .padStart(2, "0");
  return `#${mix(1)}${mix(3)}${mix(5)}`;
}

// Categorical colors for "color by area", in a fixed order.
export const AREA_COLORS = [
  "#3b6ea8", "#2a8f84", "#7a5aa8", "#b0703a", "#4f8a3c", "#a8486a", "#5a6f8a", "#8a7a2e",
] as const;

/** Shared by every area beyond the palette, so the legend can name them as one group. */
export const OTHER_AREA_COLOR = "#6b7280";
/** Files that sit directly in the scope belong to no area. */
export const LOOSE_FILE_COLOR = "#374151";

export type AreaLegendEntry = { name: string; color: string };
export type AreaPalette = {
  /** Areas that own a distinct color, in tree order, plus "Other" when areas overflow the palette. */
  legend: AreaLegendEntry[];
  /** Color of each directory directly under the scope, by path. Overflow areas map to OTHER_AREA_COLOR. */
  colors: ReadonlyMap<string, string>;
};

/**
 * Assigns the categorical colors to the directories directly under the scope.
 * Only directories are areas. Once they outnumber the palette, the overflow
 * shares one neutral color and a single "Other" legend entry, so no two
 * differently-labelled legend entries ever share a color.
 */
export function areaPalette(children: readonly CodeMapNode[]): AreaPalette {
  const legend: AreaLegendEntry[] = [];
  const colors = new Map<string, string>();
  let overflow = false;
  for (const child of children) {
    if (child.file) continue;
    if (legend.length < AREA_COLORS.length) {
      const color = AREA_COLORS[legend.length];
      legend.push({ name: child.name, color });
      colors.set(child.path, color);
    } else {
      overflow = true;
      colors.set(child.path, OTHER_AREA_COLOR);
    }
  }
  if (overflow) legend.push({ name: "Other", color: OTHER_AREA_COLOR });
  return { legend, colors };
}

/** Whether dark text reads better than light text on `hex`. */
export function prefersDarkText(hex: string): boolean {
  const luminance = (0.299 * channel(hex, 1) + 0.587 * channel(hex, 3) + 0.114 * channel(hex, 5)) / 255;
  return luminance > 0.62;
}
