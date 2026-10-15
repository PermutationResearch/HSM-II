import { CliUsageError } from "./cli-errors.js";
import { renderQuiet, renderTable, rowArray } from "./cli-render.js";

export type OutputFormat = "json" | "table" | "ids";

export const OUTPUT_FORMATS: readonly OutputFormat[] = ["json", "table", "ids"];

export type GlobalOptions = {
  /** Effective format: explicit flag, else COS_FORMAT, else table on a TTY and JSON elsewhere. */
  format: OutputFormat;
  /** True when the caller chose the format (flag or env), so no TTY heuristic applies. */
  explicitFormat: boolean;
  /** `--fields a,b` projects payloads; `--fields` alone lists the available fields. */
  fields?: string[] | "list";
  /** Never prompt. Implied when stdin or stderr is not a terminal. */
  noInput: boolean;
  noColor: boolean;
  /** Follow offset pagination to the end for list commands. */
  all: boolean;
};

export type Terminal = { stdoutIsTTY: boolean; stdinIsTTY: boolean; stderrIsTTY: boolean };

export type GlobalFlagContract = { flag: string; value?: string; env?: string; meaning: string };

export const GLOBAL_FLAGS: readonly GlobalFlagContract[] = [
  { flag: "--json", env: "COS_FORMAT=json", meaning: "Print the canonical JSON payload (default when stdout is not a terminal)." },
  { flag: "--format", value: "json|table|ids", env: "COS_FORMAT", meaning: "Choose the output format. table is the default on a terminal." },
  { flag: "--table", meaning: "Alias of --format table. Non-list payloads still print as JSON." },
  { flag: "--quiet", meaning: "Alias of --format ids: primary ids only, one per line." },
  { flag: "--fields", value: "a,b.c", meaning: "Project list rows or the payload onto these fields (dotted paths). Bare --fields lists the available fields." },
  { flag: "--all", meaning: "Follow offset pagination to the last page for list commands." },
  { flag: "--company", value: "ID_OR_SLUG", env: "COS_COMPANY", meaning: "Act on this company (alias --company-id). Defaults to the session's company." },
  { flag: "--no-input", env: "COS_NO_INPUT=1", meaning: "Never prompt; fail with the missing flag instead. Implied off a terminal." },
  { flag: "--no-color", env: "NO_COLOR", meaning: "Disable color. Also off when TERM=dumb or stdout is not a terminal." },
  { flag: "--help", meaning: "Help for the command. With --json, its machine-readable schema." },
];

function truthy(value: string | undefined): boolean {
  return value !== undefined && value !== "" && value !== "0" && value.toLowerCase() !== "false";
}

function parseFormat(raw: string, source: string): OutputFormat {
  const value = raw.trim().toLowerCase();
  if (value === "quiet") return "ids";
  if ((OUTPUT_FORMATS as readonly string[]).includes(value)) return value as OutputFormat;
  throw new CliUsageError(`${source} must be ${OUTPUT_FORMATS.join(", ")}`);
}

/**
 * Remove the global flags from argv (only before a `--` boundary) and resolve
 * them against the environment and the terminal. Command parsers never see
 * these flags, so every command accepts them the same way.
 */
export function extractGlobalOptions(
  argv: readonly string[],
  env: Record<string, string | undefined> = process.env,
  terminal: Terminal = { stdoutIsTTY: false, stdinIsTTY: false, stderrIsTTY: false },
): { argv: string[]; options: GlobalOptions } {
  const rest: string[] = [];
  const chosen: OutputFormat[] = [];
  let fields: string[] | "list" | undefined;
  let noInput = false;
  let noColor = false;
  let all = false;
  let boundary = false;
  for (let index = 0; index < argv.length; index += 1) {
    const token = argv[index];
    if (boundary || token === "--") {
      boundary = true;
      rest.push(token);
      continue;
    }
    if (token === "--json") chosen.push("json");
    else if (token === "--table") chosen.push("table");
    else if (token === "--quiet") chosen.push("ids");
    else if (token === "--no-input") noInput = true;
    else if (token === "--no-color") noColor = true;
    else if (token === "--all") all = true;
    else if (token === "--format" || token.startsWith("--format=")) {
      const value = token === "--format" ? argv[++index] : token.slice("--format=".length);
      if (value === undefined || value.startsWith("--")) throw new CliUsageError("option --format requires a value");
      chosen.push(parseFormat(value, "--format"));
    } else if (token === "--fields" || token.startsWith("--fields=")) {
      const inline = token.startsWith("--fields=") ? token.slice("--fields=".length) : undefined;
      const next = inline ?? argv[index + 1];
      if (inline === undefined && (next === undefined || next.startsWith("-"))) {
        fields = "list";
      } else {
        if (inline === undefined) index += 1;
        const names = next.split(",").map((name) => name.trim()).filter(Boolean);
        if (names.length === 0) throw new CliUsageError("--fields needs at least one field name");
        fields = names;
      }
    } else rest.push(token);
  }
  const distinct = [...new Set(chosen)];
  if (distinct.length > 1) {
    throw new CliUsageError(
      distinct.includes("table") && distinct.includes("ids")
        ? "--table and --quiet are mutually exclusive"
        : "choose one output format: --json, --table, --quiet, or --format",
    );
  }
  const envFormat = env.COS_FORMAT?.trim() ? parseFormat(env.COS_FORMAT, "COS_FORMAT") : undefined;
  const explicit = distinct[0] ?? envFormat;
  const format: OutputFormat = explicit ?? (terminal.stdoutIsTTY ? "table" : "json");
  const interactive = terminal.stdinIsTTY && terminal.stderrIsTTY;
  return {
    argv: rest,
    options: {
      format,
      explicitFormat: explicit !== undefined,
      ...(fields !== undefined ? { fields } : {}),
      noInput: noInput || truthy(env.COS_NO_INPUT) || !interactive,
      noColor: noColor || env.NO_COLOR !== undefined && env.NO_COLOR !== "" || env.TERM === "dumb" || !terminal.stdoutIsTTY,
      all,
    },
  };
}

function pathValue(record: Record<string, unknown>, path: string): unknown {
  let current: unknown = record;
  for (const segment of path.split(".")) {
    if (current === null || typeof current !== "object" || Array.isArray(current)) return undefined;
    current = (current as Record<string, unknown>)[segment];
  }
  return current;
}

function project(record: Record<string, unknown>, fields: readonly string[]): Record<string, unknown> {
  const projected: Record<string, unknown> = {};
  for (const field of fields) projected[field] = pathValue(record, field) ?? null;
  return projected;
}

/**
 * `--fields`: list payloads become an array of projected rows (the envelope's
 * paging is dropped on purpose; ask for `--all` to get every row), other
 * objects become one projected object.
 */
export function projectFields(value: unknown, fields: readonly string[]): unknown {
  const rows = rowArray(value);
  if (rows) return rows.map((row) => project(row, fields));
  if (value !== null && typeof value === "object" && !Array.isArray(value)) {
    return project(value as Record<string, unknown>, fields);
  }
  return value;
}

/** The field names a `--fields` projection can name, from the first rows or the object. */
export function availableFields(value: unknown): string[] {
  const rows = rowArray(value);
  const records = rows ?? (value !== null && typeof value === "object" && !Array.isArray(value) ? [value as Record<string, unknown>] : []);
  const names = new Set<string>();
  for (const record of records.slice(0, 50)) for (const key of Object.keys(record)) names.add(key);
  return [...names].sort();
}

function emptyList(value: unknown): boolean {
  if (Array.isArray(value)) return value.length === 0;
  if (value === null || typeof value !== "object") return false;
  const arrays = Object.values(value as Record<string, unknown>).filter(Array.isArray);
  return arrays.length === 1 && arrays[0].length === 0;
}

/** Render a successful payload in the chosen format. Strings (help, scripts) print raw. */
export function renderValue(value: unknown, options: Pick<GlobalOptions, "format" | "fields">): string {
  if (typeof value === "string") return value;
  if (options.fields === "list") return availableFields(value).join("\n");
  const shaped = options.fields ? projectFields(value, options.fields) : value;
  if (options.format === "ids") return renderQuiet(shaped);
  if (options.format === "table") {
    const table = renderTable(shaped);
    if (table !== null) return table;
    if (emptyList(shaped)) return "No results.";
  }
  return JSON.stringify(shaped, null, 2);
}

/** Where a list payload says the next page starts, if anywhere. */
export function nextOffset(value: unknown): number | undefined {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return undefined;
  const record = value as Record<string, unknown>;
  const page = record.page !== null && typeof record.page === "object" ? record.page as Record<string, unknown> : undefined;
  const candidate = record.next_offset ?? page?.next_offset;
  return typeof candidate === "number" && Number.isSafeInteger(candidate) && candidate >= 0 ? candidate : undefined;
}

const MAX_PAGES = 100;

/**
 * Follow `next_offset` paging and merge every page's rows into the first
 * page's envelope. The merged payload records how many pages were read and
 * whether the page bound cut it short; it never claims completeness it lacks.
 */
export async function collectAllPages(
  fetchPage: (offset: number | undefined) => Promise<unknown>,
  maxPages = MAX_PAGES,
): Promise<unknown> {
  const first = await fetchPage(undefined);
  const firstRows = rowArray(first);
  if (!firstRows || first === null || typeof first !== "object" || Array.isArray(first)) return first;
  const rowsKey = Object.keys(first).find((key) => {
    const candidate = (first as Record<string, unknown>)[key];
    return Array.isArray(candidate) && rowArray(candidate) !== undefined;
  });
  // Rows nested below the top level have no agreed paging shape; leave them be.
  if (!rowsKey) return first;
  const rows = [...firstRows];
  let pages = 1;
  let offset = nextOffset(first);
  let previous = -1;
  while (offset !== undefined && offset > previous && pages < maxPages) {
    previous = offset;
    const page = await fetchPage(offset);
    rows.push(...(rowArray(page) ?? []));
    pages += 1;
    offset = nextOffset(page);
  }
  const truncated = offset !== undefined && offset > previous;
  const { page: _page, next_offset: _next, ...envelope } = first as Record<string, unknown>;
  return { ...envelope, [rowsKey]: rows, page: { all: true, pages, rows: rows.length, truncated } };
}
