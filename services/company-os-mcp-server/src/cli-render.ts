const MAX_CELL = 48;
const ID_KEYS = ["id", "run_id", "receipt_id", "approval_id", "task_id", "fork_id", "company_id"];
const PREFERRED_COLUMNS = [
  "id", "title", "name", "slug", "status", "state", "decision", "owner_persona",
  "agent", "kind", "seq", "utility", "created_at", "updated_at", "recorded_at",
];

export type OutputMode = "json" | "table" | "quiet";

export function extractOutputMode(argv: string[]): { argv: string[]; mode: OutputMode } {
  const table = argv.includes("--table");
  const quiet = argv.includes("--quiet");
  if (table && quiet) {
    throw new Error("--table and --quiet are mutually exclusive");
  }
  return {
    argv: argv.filter((token) => token !== "--table" && token !== "--quiet"),
    mode: table ? "table" : quiet ? "quiet" : "json",
  };
}

function objectValue(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function rowArray(value: unknown): Array<Record<string, unknown>> | undefined {
  if (Array.isArray(value)) {
    const rows = value.map(objectValue);
    if (rows.length > 0 && rows.every((row) => row !== undefined)) {
      return rows as Array<Record<string, unknown>>;
    }
    return undefined;
  }
  const record = objectValue(value);
  if (!record) return undefined;
  for (const candidate of Object.values(record)) {
    const rows = rowArray(candidate);
    if (rows) return rows;
  }
  return undefined;
}

function cellText(value: unknown): string {
  if (value === null || value === undefined) return "";
  const text = typeof value === "string" ? value : typeof value === "object" ? JSON.stringify(value) : String(value);
  return text.length > MAX_CELL ? `${text.slice(0, MAX_CELL - 1)}…` : text;
}

export function renderTable(value: unknown): string | null {
  const rows = rowArray(value);
  if (!rows) return null;
  let columns = PREFERRED_COLUMNS.filter((column) => rows.some((row) => row[column] !== undefined));
  if (columns.length === 0) {
    columns = Object.keys(rows[0])
      .filter((key) => typeof rows[0][key] !== "object" || rows[0][key] === null)
      .slice(0, 5);
  }
  if (columns.length === 0) return null;
  const grid = [columns, ...rows.map((row) => columns.map((column) => cellText(row[column])))];
  const widths = columns.map((_, index) => Math.max(...grid.map((line) => line[index].length)));
  return grid
    .map((line) => line.map((cell, index) => cell.padEnd(widths[index])).join("  ").trimEnd())
    .join("\n");
}

function primaryId(row: Record<string, unknown>): string | undefined {
  for (const key of ID_KEYS) {
    const candidate = row[key];
    if (typeof candidate === "string" && candidate.trim()) return candidate;
  }
  return undefined;
}

export function renderQuiet(value: unknown): string {
  const rows = rowArray(value);
  if (rows) {
    return rows.map(primaryId).filter((id): id is string => id !== undefined).join("\n");
  }
  const record = objectValue(value);
  if (record) return primaryId(record) ?? "";
  return "";
}
