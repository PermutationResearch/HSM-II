import assert from "node:assert/strict";
import test from "node:test";

import { collectAllPages, extractGlobalOptions, projectFields, renderValue } from "./cli-output.js";
import { renderQuiet, renderTable } from "./cli-render.js";

const TASKS_PAYLOAD = {
  tasks: [
    { id: "task-1", title: "Ship receipts", state: "open", owner_persona: "operator", meta: { nested: true } },
    { id: "task-2", title: "A very long title that should be truncated somewhere sensible for terminals", state: "in_progress" },
  ],
  page: { next_offset: 2 },
};

const PIPE = { stdoutIsTTY: false, stdinIsTTY: false, stderrIsTTY: false };
const TTY = { stdoutIsTTY: true, stdinIsTTY: true, stderrIsTTY: true };

test("global output flags are stripped before parsing and resolve to one format", () => {
  assert.deepEqual(extractGlobalOptions(["task", "list", "--table", "--limit", "5"], {}, PIPE).argv, ["task", "list", "--limit", "5"]);
  assert.equal(extractGlobalOptions(["task", "list", "--table"], {}, PIPE).options.format, "table");
  assert.equal(extractGlobalOptions(["ps", "--quiet"], {}, PIPE).options.format, "ids");
  assert.equal(extractGlobalOptions(["ps", "--format", "ids"], {}, PIPE).options.format, "ids");
  assert.equal(extractGlobalOptions(["ps", "--format=table"], {}, PIPE).options.format, "table");
  assert.throws(() => extractGlobalOptions(["ps", "--table", "--quiet"], {}, PIPE), /mutually exclusive/);
  assert.throws(() => extractGlobalOptions(["ps", "--json", "--table"], {}, PIPE), /choose one output format/);
  assert.throws(() => extractGlobalOptions(["ps", "--format", "yaml"], {}, PIPE), /--format must be json, table, ids/);
});

test("the default format is a table on a terminal and canonical JSON everywhere else", () => {
  assert.equal(extractGlobalOptions(["ps"], {}, TTY).options.format, "table");
  assert.equal(extractGlobalOptions(["ps"], {}, PIPE).options.format, "json", "pipes and agents get JSON");
  assert.equal(extractGlobalOptions(["ps"], { COS_FORMAT: "json" }, TTY).options.format, "json", "COS_FORMAT overrides the terminal heuristic");
  assert.equal(extractGlobalOptions(["ps", "--json"], {}, TTY).options.explicitFormat, true);
  assert.equal(extractGlobalOptions(["ps"], {}, TTY).options.explicitFormat, false);
});

test("prompting is off unless both stdin and stderr are terminals and nothing disables it", () => {
  assert.equal(extractGlobalOptions(["ps"], {}, TTY).options.noInput, false);
  assert.equal(extractGlobalOptions(["ps"], {}, PIPE).options.noInput, true);
  assert.equal(extractGlobalOptions(["ps"], {}, { ...TTY, stdinIsTTY: false }).options.noInput, true);
  assert.equal(extractGlobalOptions(["ps", "--no-input"], {}, TTY).options.noInput, true);
  assert.equal(extractGlobalOptions(["ps"], { COS_NO_INPUT: "1" }, TTY).options.noInput, true);
  assert.equal(extractGlobalOptions(["ps"], { NO_COLOR: "1" }, TTY).options.noColor, true);
  assert.equal(extractGlobalOptions(["ps"], {}, TTY).options.noColor, false);
});

test("--fields takes a list, or lists the available fields when bare", () => {
  assert.deepEqual(extractGlobalOptions(["task", "list", "--fields", "id,title"], {}, PIPE).options.fields, ["id", "title"]);
  assert.deepEqual(extractGlobalOptions(["task", "list", "--fields=id"], {}, PIPE).options.fields, ["id"]);
  assert.equal(extractGlobalOptions(["task", "list", "--fields"], {}, PIPE).options.fields, "list");
  assert.equal(extractGlobalOptions(["task", "list", "--fields", "--limit", "2"], {}, PIPE).options.fields, "list");
  assert.deepEqual(projectFields(TASKS_PAYLOAD, ["id", "meta.nested", "missing"]), [
    { id: "task-1", "meta.nested": true, missing: null },
    { id: "task-2", "meta.nested": null, missing: null },
  ]);
  assert.equal(renderValue(TASKS_PAYLOAD, { format: "json", fields: "list" }), "id\nmeta\nowner_persona\nstate\ntitle");
});

test("global flags after `--` belong to the command, not the CLI", () => {
  const { argv, options } = extractGlobalOptions(["action", "invoke", "x", "--", "--json"], {}, PIPE);
  assert.deepEqual(argv, ["action", "invoke", "x", "--", "--json"]);
  assert.equal(options.explicitFormat, false);
});

test("renderTable projects the canonical list payload without reshaping unknown payloads", () => {
  const table = renderTable(TASKS_PAYLOAD);
  assert.ok(table, "canonical tasks payload must render as a table");
  const lines = table.split("\n");
  assert.match(lines[0], /id\s+title\s+state\s+owner_persona/);
  assert.match(table, /task-1\s+Ship receipts\s+open\s+operator/);
  assert.match(table, /task-2/);
  assert.ok(!table.includes("A very long title that should be truncated somewhere sensible for terminals"),
    "long cells must be truncated");
  assert.equal(renderTable({ status: "ok" }), null, "payloads without a row array fall back to JSON");
  assert.equal(renderTable("help text"), null);
  assert.equal(renderValue({ tasks: [], page: {} }, { format: "table" }), "No results.");
});

test("renderQuiet prints primary identifiers one per line", () => {
  assert.equal(renderQuiet(TASKS_PAYLOAD), "task-1\ntask-2");
  assert.equal(renderQuiet({ run_id: "run-9", status: "completed" }), "run-9");
  assert.equal(renderQuiet({ approvals: [{ id: "approval-1" }] }), "approval-1");
  assert.equal(renderQuiet({ status: "ok" }), "");
});

test("--all follows next_offset, merges rows, and says when the page bound cut it short", async () => {
  const offsets: Array<number | undefined> = [];
  const pages = new Map<number | undefined, unknown>([
    [undefined, { tasks: [{ id: "a" }], page: { next_offset: 1 } }],
    [1, { tasks: [{ id: "b" }], page: { next_offset: 2 } }],
    [2, { tasks: [{ id: "c" }], page: {} }],
  ]);
  const merged = await collectAllPages(async (offset) => {
    offsets.push(offset);
    return pages.get(offset);
  });
  assert.deepEqual(offsets, [undefined, 1, 2]);
  assert.deepEqual(merged, { tasks: [{ id: "a" }, { id: "b" }, { id: "c" }], page: { all: true, pages: 3, rows: 3, truncated: false } });

  const endless = await collectAllPages(async (offset) => ({ tasks: [{ id: String(offset) }], page: { next_offset: (offset ?? 0) + 1 } }), 3);
  assert.deepEqual((endless as { page: unknown }).page, { all: true, pages: 3, rows: 3, truncated: true });

  const stuck = await collectAllPages(async () => ({ tasks: [{ id: "same" }], page: { next_offset: 0 } }));
  assert.deepEqual((stuck as { page: { pages: number } }).page.pages, 2, "a non-advancing offset stops instead of looping");
});
