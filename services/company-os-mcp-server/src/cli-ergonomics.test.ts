import assert from "node:assert/strict";
import test from "node:test";

import { parseCliArgs } from "./cli.js";
import { COMMAND_SURFACE, zshCompletionScript } from "./cli-completions.js";
import { extractOutputMode, renderQuiet, renderTable } from "./cli-render.js";

const TASKS_PAYLOAD = {
  tasks: [
    { id: "task-1", title: "Ship receipts", state: "open", owner_persona: "operator", meta: { nested: true } },
    { id: "task-2", title: "A very long title that should be truncated somewhere sensible for terminals", state: "in_progress" },
  ],
  page: { next_offset: 2 },
};

test("--table and --quiet are stripped before parsing and are mutually exclusive", () => {
  assert.deepEqual(extractOutputMode(["task", "list", "--table", "--limit", "5"]), {
    argv: ["task", "list", "--limit", "5"],
    mode: "table",
  });
  assert.deepEqual(extractOutputMode(["ps", "--quiet"]), { argv: ["ps"], mode: "quiet" });
  assert.deepEqual(extractOutputMode(["ps"]), { argv: ["ps"], mode: "json" });
  assert.throws(() => extractOutputMode(["ps", "--table", "--quiet"]), /mutually exclusive/);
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
});

test("renderQuiet prints primary identifiers one per line", () => {
  assert.equal(renderQuiet(TASKS_PAYLOAD), "task-1\ntask-2");
  assert.equal(renderQuiet({ run_id: "run-9", status: "completed" }), "run-9");
  assert.equal(renderQuiet({ approvals: [{ id: "approval-1" }] }), "approval-1");
  assert.equal(renderQuiet({ status: "ok" }), "");
});

test("completions zsh parses as a command and the script covers the surface", () => {
  assert.deepEqual(parseCliArgs(["completions", "zsh"]), { kind: "completions", shell: "zsh" });
  assert.throws(() => parseCliArgs(["completions", "fish"]), /zsh/);
  const script = zshCompletionScript();
  assert.match(script, /#compdef company-os companyos/);
  for (const entry of COMMAND_SURFACE) {
    assert.ok(script.includes(entry.command), `completion script must mention ${entry.command}`);
  }
  assert.match(script, /task/);
  assert.match(script, /--idempotency-key/);
  assert.match(script, /--dry-run/);
});

test("every command-surface sample parses against the real parser", () => {
  for (const entry of COMMAND_SURFACE) {
    assert.doesNotThrow(
      () => parseCliArgs(entry.sample),
      `sample for ${entry.command} must parse: ${entry.sample.join(" ")}`,
    );
  }
});
